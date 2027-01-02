//! `NotesApp` methods: paint.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

/// The outline's folds for a note that has none yet.
static EMPTY_FOLDS: std::sync::LazyLock<HashSet<usize>> = std::sync::LazyLock::new(HashSet::new);

thread_local! {
    /// Explorer paint sets (shared titles, folder-note folders),
    /// cached by the tree fingerprint. Building them is O(notes)
    /// with a lowercase allocation per note, and `files_tree`
    /// paints on every frame the window draws — hover, scroll and
    /// keystroke included. The fingerprint (titles, folder
    /// assignment, folder/attachment names; no allocation) is the
    /// same key `tree_rows` already trusts for its row cache.
    /// One entry: a second window on another vault simply rebuilds.
    static EXPLORER_SETS: std::cell::RefCell<
        Option<(
            u64,
            std::rc::Rc<HashSet<String>>,
            std::rc::Rc<HashSet<usize>>,
        )>,
    > = const { std::cell::RefCell::new(None) };
}

/// The floating copy of an explorer row being dragged into the editor:
/// Bezel's `ui::drag` ghost label, as the entity gpui's `on_drag`
/// wants back.
struct ExplorerGhost(SharedString);

impl Render for ExplorerGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        ui::drag::ghost_label("explorer-drag-ghost", self.0.clone())
    }
}

/// Family palette + custom overrides + fonts + the user-theme /
/// snippet token layer: the one builder both the immediate install
/// and the registered palette closure use, so an appearance switch
/// rebuilds exactly what was installed.
fn build_layered(
    def: &crate::themes::ThemeDef,
    opacity: u8,
    custom: &crate::themes::CustomTheme,
    fonts: &crate::fonts::FontSettings,
    layer: &crate::user_themes::StyleLayer,
) -> Theme {
    let mut theme = crate::themes::build_custom(def, opacity, custom);
    fonts.apply_to_theme(&mut theme);
    crate::themes::apply_token_overrides(&mut theme, &layer.tokens, def.appearance);
    if let Some(family) = &layer.font_sans {
        theme.font_sans = family.clone().into();
    }
    if let Some(family) = &layer.font_body {
        theme.font_body = family.clone().into();
    }
    if let Some(family) = &layer.font_mono {
        theme.font_mono = family.clone().into();
    }
    theme
}

/// Minimum stacked-tab column width. Columns grow past it to fill
/// the pane (one open tab = one full-width column, not a 440px
/// strip hugging the left edge with dead space beside it — MD's
/// 2026-12-22 screenshot); they only scroll sideways once
/// `count * min` exceeds the viewport. `viewport <= 0` is the
/// first frame, before the scroll handle has bounds.
fn stacked_column_width(viewport: f32, count: usize) -> f32 {
    const MIN: f32 = 440.0;
    if viewport <= 0.0 || count == 0 {
        return MIN;
    }
    (viewport / count as f32).max(MIN)
}

/// How a document column sits in its pane (MD 2026-12-23).
/// Reading faces (block/live-preview/reading) honour readable
/// line length: a capped column left-anchored by default,
/// centred only when the user chooses Centered in Settings ->
/// Editor. Source mode never does — it behaves like a code
/// editor: gutter pinned to the pane's left edge with normal
/// editor padding, text the full pane width, whatever the
/// readable-length and alignment settings say. The `FullWidth`
/// payload is the column's horizontal padding.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DocumentColumn {
    LeftReadable,
    CenteredReadable,
    FullWidth(f32),
}

/// The readable-column layout for the reading faces: alignment
/// applies only while readable line length caps the column;
/// readable-off is full width (24px padding) from the left.
fn editor_column_layout(
    readable: bool,
    alignment: crate::settings::EditorAlignment,
) -> DocumentColumn {
    use crate::settings::EditorAlignment;
    match (readable, alignment) {
        (false, _) => DocumentColumn::FullWidth(24.0),
        (true, EditorAlignment::Left) => DocumentColumn::LeftReadable,
        (true, EditorAlignment::Centered) => DocumentColumn::CenteredReadable,
    }
}

/// Vertical padding around a document: `(top, bottom)`.
/// The top is always the normal 16px — typewriter/focus mode
/// must not pad it, or line 1 sits mid-pane under a huge empty
/// gap (MD 2026-12-23). Centring needs no top pad: the reveal
/// clamps at offset 0 near the start and centres the caret
/// once enough lines sit above it. The bottom pad is the one
/// focus mode needs, so the last line can reach the centre.
fn document_pads(focus_mode: bool, reading: bool) -> (f32, f32) {
    if focus_mode && !reading {
        (16.0, 420.0)
    } else {
        (16.0, 120.0)
    }
}

fn document_column(
    readable_line_length: bool,
    alignment: crate::settings::EditorAlignment,
    mode: crate::reading::ViewMode,
) -> DocumentColumn {
    match mode {
        // Outer 12px + the source renderer's own 12px row padding
        // puts the gutter 24px from the pane edge, like Zed/VS Code.
        crate::reading::ViewMode::Source => DocumentColumn::FullWidth(12.0),
        crate::reading::ViewMode::Blocks
        | crate::reading::ViewMode::LivePreview
        | crate::reading::ViewMode::Reading => {
            editor_column_layout(readable_line_length, alignment)
        }
    }
}

impl NotesApp {
    // ---- paint -----------------------------------------------------------

    pub(super) fn install_theme(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        self.install_theme_inner(name, cx, true)
    }

    /// Install family `name` with the live custom overrides:
    /// palette builder (survives appearance switches), mirrored
    /// Brand (corner radius), and base text size. `persist` is
    /// false during startup/restore, where writing state back
    /// would clobber fields not yet read.
    pub(super) fn install_theme_inner(
        &mut self,
        name: &str,
        cx: &mut Context<Self>,
        persist: bool,
    ) -> bool {
        let Some(def) = crate::themes::find_def(name) else {
            return false;
        };
        // User-theme tokens + enabled snippets layer over the
        // family/custom palette (see `user_themes.rs`); a snippet
        // glass/radius/font knob wins over the settings value for
        // as long as the snippet stays enabled.
        let layer = crate::user_themes::effective_layer(
            &self.style_catalog,
            self.active_user_theme.as_deref(),
            &self.enabled_snippets,
            def.appearance,
        );
        let opacity = layer.glass_opacity.unwrap_or(self.settings.glass_opacity);
        let mut custom = self.custom_theme.clone();
        // System accent (Settings → Appearance): the OS colour wins
        // over the custom accent while on, unless a user theme /
        // snippet token sets accent explicitly (layer check below
        // already guards Brand; token overrides paint after build).
        if self.settings.use_system_accent
            && !layer.has_token("accent")
            && let Some(accent) = crate::platform::system_accent()
        {
            custom.accent_color = Some(accent);
        }
        let fonts = self.fonts.clone();
        let built = build_layered(&def, opacity, &custom, &fonts, &layer);
        let mut brand = crate::themes::brand_for(&built, &def, &custom);
        if let Some(radius) = layer.radius {
            brand.radius = radius;
        }
        // An explicit accent token must not be repainted by the
        // Brand accent sliders on install.
        if layer.has_token("accent") || layer.has_token("accent_strong") {
            brand.accent = theme::Tint::NONE;
        }
        // Bezel ink: text/muted/faint are alphas over the text ink.
        // An explicit token contributes its exact alpha (no a11y
        // floor — the user/snippet asked for it); hue follows text.
        for (token, slot) in [
            ("text", &mut brand.ink.dark.text),
            ("text_muted", &mut brand.ink.dark.muted),
            ("text_faint", &mut brand.ink.dark.faint),
        ] {
            if let Some((_, color)) = layer.tokens.iter().rev().find(|(name, _)| name == token) {
                *slot = color.a;
            }
        }
        brand.ink.light = brand.ink.dark;
        let palette_layer = layer.clone();
        let palette_custom = custom;
        let palette_fonts = fonts;
        cx.set_palette(move |_| {
            build_layered(
                &def,
                opacity,
                &palette_custom,
                &palette_fonts,
                &palette_layer,
            )
        });
        // set_brand rebuilds from the palette builder and moves
        // every corner radius; the mirrored brand keeps glass and
        // ink exactly as built.
        cx.set_brand(brand);
        cx.set_base_text_size(layer.font_size.unwrap_or(self.custom_theme.font_size));
        cx.set_appearance_mode(match def.appearance {
            Appearance::Dark => theme::appearance::AppearanceMode::Dark,
            Appearance::Light => theme::appearance::AppearanceMode::Light,
        });
        self.theme_name = def.name;
        // Per-editor font half (mode family/size, code size, zoom
        // adjustment) follows the same install, so a theme or font
        // change never leaves an open document on stale faces.
        self.apply_fonts(cx);
        if persist {
            self.persist_state(cx);
        }
        cx.notify();
        true
    }

    /// Reinstall the current family with the current overrides and
    /// write through to the global state file. Every theme-editor
    /// change funnels here: live preview, persisted immediately.
    pub(super) fn refresh_custom_theme(&mut self, cx: &mut Context<Self>) {
        let name = self.theme_name;
        self.install_theme_inner(name, cx, false);
        self.persist_state(cx);
        cx.notify();
    }

    /// One slider/stepper edit from Settings → Appearance.
    pub(crate) fn update_custom_theme(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut crate::themes::CustomTheme),
    ) {
        edit(&mut self.custom_theme);
        self.custom_theme.sanitize();
        // The overrides no longer match the saved/file theme they
        // came from (if any) until saved/enabled again.
        self.active_custom_theme = None;
        self.active_user_theme = None;
        self.theme_message = None;
        self.refresh_custom_theme(cx);
    }

    /// Exact-colour override from a picker (or `None` to clear it
    /// back to the sliders/family).
    pub(crate) fn set_custom_color(
        &mut self,
        slot: crate::themes::ColorSlot,
        hex: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.custom_theme.color(slot).map(str::to_string) == hex {
            return;
        }
        self.custom_theme.set_color(slot, hex);
        self.active_custom_theme = None;
        self.active_user_theme = None;
        self.theme_message = None;
        self.refresh_custom_theme(cx);
        self.sync_theme_pickers(cx);
    }

    pub(crate) fn toggle_color_picker(
        &mut self,
        slot: crate::themes::ColorSlot,
        cx: &mut Context<Self>,
    ) {
        self.theme_open_slot = if self.theme_open_slot == Some(slot) {
            None
        } else {
            Some(slot)
        };
        if self.theme_open_slot.is_some() {
            self.sync_theme_pickers(cx);
        }
        cx.notify();
    }

    /// Point each picker at the colour currently in effect (the
    /// override, else the installed theme token) without emitting.
    pub(super) fn sync_theme_pickers(&mut self, cx: &mut Context<Self>) {
        let theme = Theme::of(cx).clone();
        for slot in crate::themes::ColorSlot::ALL {
            let color = self
                .custom_theme
                .color(slot)
                .and_then(crate::themes::parse_hex)
                .unwrap_or(match slot {
                    crate::themes::ColorSlot::Accent => theme.accent,
                    crate::themes::ColorSlot::Background => theme.bg,
                    crate::themes::ColorSlot::Text => theme.text,
                });
            self.theme_pickers[slot as usize].update(cx, |picker, cx| picker.set_color(color, cx));
        }
    }

    /// Back to the family default: no tint, no overrides, default
    /// radius/font/line width. Saved themes are kept.
    pub(crate) fn reset_custom_theme(&mut self, cx: &mut Context<Self>) {
        self.custom_theme = crate::themes::CustomTheme::default();
        self.active_custom_theme = None;
        self.active_user_theme = None;
        self.theme_message = Some(format!("Reset to {} default.", self.theme_name));
        self.refresh_custom_theme(cx);
        self.sync_theme_pickers(cx);
    }

    pub(super) fn theme_snapshot(&self, cx: &App) -> crate::themes::CustomTheme {
        let mut snapshot = self.custom_theme.clone();
        let typed = self.theme_name_field.read(cx).content().trim().to_string();
        snapshot.name = if typed.is_empty() {
            self.active_custom_theme.clone().unwrap_or_default()
        } else {
            typed
        };
        snapshot.base_theme = self.theme_name.to_string();
        snapshot.glass_opacity = self.settings.glass_opacity;
        snapshot.sanitize();
        snapshot
    }

    /// Save the live overrides under the typed name (replacing a
    /// same-named theme), and mark it active.
    pub(crate) fn save_custom_theme(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.theme_snapshot(cx);
        if snapshot.name.is_empty() {
            self.theme_message = Some("Type a name first, then save.".into());
            cx.notify();
            return;
        }
        let name = snapshot.name.clone();
        match self
            .saved_themes
            .iter_mut()
            .find(|saved| saved.name.eq_ignore_ascii_case(&name))
        {
            Some(existing) => *existing = snapshot,
            None => self.saved_themes.push(snapshot),
        }
        self.custom_theme.name = name.clone();
        self.active_custom_theme = Some(name.clone());
        self.theme_message = Some(format!("Saved theme \u{201c}{name}\u{201d}."));
        self.persist_state(cx);
        cx.notify();
    }

    /// Load a saved theme: its family, glass, and every override.
    pub(crate) fn load_saved_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(saved) = self
            .saved_themes
            .iter()
            .find(|saved| saved.name == name)
            .cloned()
        else {
            return;
        };
        self.settings.glass_opacity = saved.glass_opacity.min(100);
        self.custom_theme = saved.clone();
        self.active_user_theme = None;
        self.active_custom_theme = Some(saved.name.clone());
        self.theme_name_field
            .update(cx, |field, cx| field.set_content(saved.name.clone(), cx));
        self.theme_message = Some(format!("Loaded theme \u{201c}{}\u{201d}.", saved.name));
        let base = if crate::themes::find_def(&saved.base_theme).is_some() {
            saved.base_theme.clone()
        } else {
            self.theme_name.to_string()
        };
        self.install_theme_inner(&base, cx, false);
        self.persist_state(cx);
        self.sync_theme_pickers(cx);
        cx.notify();
    }

    pub(crate) fn delete_saved_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        self.saved_themes.retain(|saved| saved.name != name);
        if self.active_custom_theme.as_deref() == Some(name) {
            self.active_custom_theme = None;
        }
        self.theme_message = Some(format!("Deleted theme \u{201c}{name}\u{201d}."));
        self.persist_state(cx);
        cx.notify();
    }

    /// Export the live overrides as theme JSON via a save prompt.
    pub(crate) fn export_custom_theme(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.theme_snapshot(cx);
        let json = match snapshot.to_json() {
            Ok(json) => json,
            Err(error) => {
                self.theme_message = Some(format!("Export failed: {error}"));
                cx.notify();
                return;
            }
        };
        let slug: String = snapshot
            .name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect();
        let slug = slug.trim_matches('-');
        let suggested = if slug.is_empty() {
            "custom-theme.mindvault-theme.json".to_string()
        } else {
            format!("{slug}.mindvault-theme.json")
        };
        let dir = self
            .vault_path
            .clone()
            .or_else(crate::platform::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        self.open_save_prompt(
            "Export theme",
            dir,
            suggested,
            "json",
            super::file_ops::SaveAction::ThemeJson { json },
            cx,
        );
    }

    /// Import a theme JSON file: saved under its name and applied.
    pub(crate) fn import_custom_theme(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import theme".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let loaded = std::fs::read_to_string(&path)
                .map_err(|error| error.to_string())
                .and_then(|text| crate::themes::CustomTheme::from_json(&text));
            this.update(cx, |this, cx| {
                match loaded {
                    Ok(mut theme) => {
                        if theme.name.is_empty() {
                            theme.name = path
                                .file_stem()
                                .and_then(|stem| stem.to_str())
                                .unwrap_or("Imported theme")
                                .trim_end_matches(".mindvault-theme")
                                .to_string();
                        }
                        let name = theme.name.clone();
                        match this
                            .saved_themes
                            .iter_mut()
                            .find(|saved| saved.name.eq_ignore_ascii_case(&name))
                        {
                            Some(existing) => *existing = theme,
                            None => this.saved_themes.push(theme),
                        }
                        this.load_saved_theme(&name, cx);
                        this.theme_message =
                            Some(format!("Imported theme \u{201c}{name}\u{201d}."));
                    }
                    Err(error) => {
                        this.theme_message = Some(format!("Import failed: {error}"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- user themes + snippets (Wave 12, see `user_themes.rs`) ----

    /// Effective readable line width: an enabled snippet's
    /// `--file-line-width` wins over the custom-theme slider.
    pub(super) fn effective_line_width(&self) -> f32 {
        let appearance = crate::themes::find_def(self.theme_name)
            .map(|def| def.appearance)
            .unwrap_or(Appearance::Dark);
        crate::user_themes::effective_layer(
            &self.style_catalog,
            self.active_user_theme.as_deref(),
            &self.enabled_snippets,
            appearance,
        )
        .line_width
        .unwrap_or(self.custom_theme.line_width)
    }

    /// Rescan the theme/snippet folders. When the active file theme
    /// changed on disk (or this is restore), its overrides re-apply
    /// from the file. `reinstall` repaints + persists (watcher /
    /// manual reload); restore installs right after, so it passes
    /// false. Returns whether anything changed.
    pub(super) fn reload_style_catalog(&mut self, cx: &mut Context<Self>, reinstall: bool) -> bool {
        let catalog = crate::user_themes::scan(self.vault_path.as_deref());
        if catalog.fingerprint == self.style_catalog.fingerprint
            && self.style_catalog.fingerprint != 0
        {
            return false;
        }
        self.style_catalog = catalog;
        if let Some(id) = &self.active_user_theme
            && self.style_catalog.theme(id).is_none()
        {
            // Enabled in another vault (or deleted): copied overrides
            // stay, the token layer is gone until the file returns.
            self.theme_message = Some(format!(
                "Active theme file {id} not found here; keeping its copied overrides."
            ));
        }
        if let Some(active) = self
            .active_user_theme
            .clone()
            .and_then(|id| self.style_catalog.theme(&id).cloned())
            && self.custom_theme != active.custom
        {
            // File edited (or first restore): the file wins. Manual
            // slider edits clear `active_user_theme`, so they are
            // never overwritten by an unrelated snippet reload.
            self.settings.glass_opacity = active.custom.glass_opacity.min(100);
            self.custom_theme = active.custom.clone();
            self.active_custom_theme = Some(active.name);
        }
        if reinstall {
            let name = self.theme_name;
            // The active theme may pin a different base than the
            // one currently installed (its file was just edited).
            let base = self
                .active_user_theme
                .clone()
                .and_then(|id| self.style_catalog.theme(&id).cloned())
                .map(|theme| theme.custom.base_theme)
                .filter(|base| crate::themes::find_def(base).is_some())
                .unwrap_or_else(|| name.to_string());
            self.install_theme_inner(&base, cx, false);
            self.persist_state(cx);
            self.sync_theme_pickers(cx);
        }
        cx.notify();
        true
    }

    /// Watch the style folders and live-reload on change. Replaced
    /// on every vault switch/restore; a generation counter stops
    /// stale drain loops (same shape as the vault watcher).
    pub(super) fn start_style_watcher(&mut self, cx: &mut Context<Self>) {
        self.style_watcher_generation += 1;
        let generation = self.style_watcher_generation;
        self.style_watcher = None;
        match crate::user_themes::StyleWatcher::start(self.vault_path.as_deref()) {
            Ok(watcher) => {
                self.style_watcher = Some(watcher);
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(400))
                            .await;
                        let keep = this
                            .update(cx, |this, cx| {
                                if this.style_watcher_generation != generation {
                                    return false;
                                }
                                if this
                                    .style_watcher
                                    .as_ref()
                                    .is_some_and(|watcher| watcher.poll_changed())
                                    && this.reload_style_catalog(cx, true)
                                {
                                    this.theme_message =
                                        Some("Reloaded themes/snippets from disk.".into());
                                    // A themes/snippets folder may
                                    // have just been created: re-watch
                                    // so later edits inside it land.
                                    this.start_style_watcher(cx);
                                    cx.notify();
                                }
                                true
                            })
                            .unwrap_or(false);
                        if !keep {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(_) => {
                // No folder exists yet: the browser's folder buttons
                // create them, and manual Reload rescans. Watching
                // starts on the next vault open/restore.
                self.style_watcher = None;
            }
        }
    }

    /// Enable a user-theme file: its overrides, base family and
    /// glass apply now and persist write-through; its tokens layer
    /// over the palette until disabled or edited away.
    pub(crate) fn enable_user_theme(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(theme) = self.style_catalog.theme(id).cloned() else {
            self.theme_message = Some("That theme file is no longer available.".into());
            cx.notify();
            return;
        };
        self.settings.glass_opacity = theme.custom.glass_opacity.min(100);
        self.custom_theme = theme.custom.clone();
        self.active_custom_theme = Some(theme.name.clone());
        self.active_user_theme = Some(theme.id.clone());
        self.theme_name_field
            .update(cx, |field, cx| field.set_content(theme.name.clone(), cx));
        let base = if crate::themes::find_def(&theme.custom.base_theme).is_some() {
            theme.custom.base_theme.clone()
        } else {
            self.theme_name.to_string()
        };
        self.theme_message = Some(format!(
            "Enabled theme \u{201c}{}\u{201d} ({}).",
            theme.name,
            theme.scope.label().to_lowercase()
        ));
        self.install_theme_inner(&base, cx, false);
        self.persist_state(cx);
        self.sync_theme_pickers(cx);
        cx.notify();
    }

    /// Disable the active file theme, keeping its overrides as
    /// ordinary custom-theme values (tokens drop with the file).
    pub(crate) fn disable_user_theme(&mut self, cx: &mut Context<Self>) {
        self.active_user_theme = None;
        self.theme_message =
            Some("File theme disabled; its overrides stay as custom values.".into());
        self.refresh_custom_theme(cx);
        cx.notify();
    }

    /// Enable/disable one snippet; write-through persisted and
    /// repainted immediately.
    pub(crate) fn toggle_snippet(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(at) = self
            .enabled_snippets
            .iter()
            .position(|enabled| enabled == id)
        {
            self.enabled_snippets.remove(at);
        } else if self.style_catalog.snippet(id).is_some() {
            self.enabled_snippets.push(id.to_string());
        } else {
            return;
        }
        let name = self.theme_name;
        self.install_theme_inner(name, cx, false);
        self.persist_state(cx);
        cx.notify();
    }

    /// Manual rescan (the watcher covers the common case; this is
    /// for folders created after launch).
    pub(crate) fn reload_styles_now(&mut self, cx: &mut Context<Self>) {
        self.start_style_watcher(cx);
        if self.reload_style_catalog(cx, true) {
            self.theme_message = Some("Reloaded themes/snippets from disk.".into());
        } else {
            self.theme_message = Some("Themes/snippets already up to date.".into());
        }
        cx.notify();
    }

    /// Install a theme JSON file from a prompt: validated, copied
    /// into the vault themes folder (global when no vault), then
    /// enabled.
    pub(crate) fn install_user_theme_from_file(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Install theme".into()),
        });
        let vault = self.vault_path.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let dest_dir = match &vault {
                Some(vault) => crate::user_themes::vault_style_dir(vault, "themes"),
                None => match crate::user_themes::global_style_dir("themes") {
                    Some(dir) => dir,
                    None => return,
                },
            };
            let installed = crate::user_themes::install_theme_file(&path, &dest_dir);
            this.update(cx, |this, cx| {
                match installed {
                    Ok(dest) => {
                        this.reload_style_catalog(cx, false);
                        let id = this
                            .style_catalog
                            .themes
                            .iter()
                            .find(|theme| theme.path == dest && !theme.shadowed)
                            .map(|theme| theme.id.clone());
                        match id {
                            Some(id) => this.enable_user_theme(&id, cx),
                            None => {
                                this.theme_message = Some(format!(
                                    "Installed {} but it is shadowed by a vault theme of the same name.",
                                    dest.display()
                                ));
                                cx.notify();
                            }
                        }
                    }
                    Err(error) => {
                        this.theme_message = Some(format!("Install failed: {error}"));
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Open (creating first) a style folder in the file manager:
    /// `kind` is "themes" or "snippets", vault scope when a vault
    /// is open, global otherwise.
    pub(crate) fn open_style_folder(&mut self, kind: &str, cx: &mut Context<Self>) {
        let dir = match &self.vault_path {
            Some(vault) => crate::user_themes::vault_style_dir(vault, kind),
            None => match crate::user_themes::global_style_dir(kind) {
                Some(dir) => dir,
                None => return,
            },
        };
        match std::fs::create_dir_all(&dir) {
            Ok(()) => {
                cx.reveal_path(&dir);
                // The folder may be new: start watching it now.
                self.start_style_watcher(cx);
                self.theme_message = Some(format!("{} folder: {}", kind, dir.display()));
            }
            Err(error) => {
                self.theme_message = Some(format!("Could not create {}: {error}", dir.display()));
            }
        }
        cx.notify();
    }

    /// Reveal one theme/snippet file in the file manager.
    pub(crate) fn reveal_style_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        cx.reveal_path(path);
        cx.notify();
    }

    /// SHOT_USER_THEMES seed: an in-memory catalog (vault + global
    /// themes, enabled/warning snippets) over Settings ->
    /// Appearance, so the browser photographs without seeding a
    /// real vault. Nothing persists (temp HOME/vault for the shot).
    pub(super) fn seed_user_themes_shot(&mut self, cx: &mut Context<Self>) {
        use crate::user_themes::{Catalog, Scope, parse_snippet, parse_user_theme};
        let theme = |json: &str, name: &str, scope: Scope| {
            parse_user_theme(
                json,
                name,
                scope,
                PathBuf::from(format!("/seed/{name}.json")),
            )
        };
        let mut catalog = Catalog::default();
        if let Ok(midnight) = theme(
            r##"{"name":"Midnight Violet","author":"MD","version":"1.2",
                 "description":"Violet accent on a slate-tinted dark base.",
                 "base_theme":"MindVault Default Dark","glass_opacity":65,"radius":12,
                 "accent_color":"#a78bfa","background_color":"#17141f",
                 "text_color":"#ece7f5",
                 "tokens":{"surface":"#1e1a2b","border":"#3b3355",
                           "syntax.keyword":"#c4b5fd"}}"##,
            "midnight-violet",
            Scope::Vault,
        ) {
            catalog.themes.push(midnight);
        }
        if let Ok(paper) = theme(
            r##"{"name":"Solar Paper","author":"community","version":"0.9",
                 "description":"Warm paper light theme with a brass accent.",
                 "base_theme":"MindVault Default Light","radius":6,
                 "accent_color":"#b45309","background_color":"#faf6ee",
                 "tokens":{"surface":"#f3ecdd"}}"##,
            "solar-paper",
            Scope::Global,
        ) {
            catalog.themes.push(paper);
        }
        if let Ok(forest) = theme(
            r##"{"name":"Forest Glass","author":"MD",
                 "description":"Green-tinted glass for bright rooms.",
                 "base_theme":"MindVault Default Dark Glass","glass_opacity":55,
                 "accent_color":"#4ade80",
                 "tokens":{"bg":"#0d1a12","surface":"#14261a"}}"##,
            "forest-glass",
            Scope::Global,
        ) {
            catalog.themes.push(forest);
        }
        catalog.snippets.push(parse_snippet(
            ":root { --color-accent: #f472b6; --radius: 10px; }",
            "pink-accent",
            Scope::Vault,
            PathBuf::from("/seed/pink-accent.css"),
        ));
        catalog.snippets.push(parse_snippet(
            ".theme-dark { --background-secondary: #1a1626; } \
             .editor { max-width: 820px; }",
            "wide-editor",
            Scope::Vault,
            PathBuf::from("/seed/wide-editor.css"),
        ));
        catalog.snippets.push(parse_snippet(
            ".cm-line:hover { color: red; } body { transform: none; }",
            "legacy-obsidian",
            Scope::Global,
            PathBuf::from("/seed/legacy-obsidian.css"),
        ));
        self.style_catalog = catalog;
        self.enabled_snippets = vec!["vault:pink-accent".into(), "vault:wide-editor".into()];
        self.settings.open = true;
        self.settings.tab = crate::settings::SettingsTab::Appearance;
        self.enable_user_theme("vault:midnight violet", cx);
        self.theme_message =
            Some("Enabled theme \u{201c}Midnight Violet\u{201d} (this vault).".into());
    }

    /// SHOT_THEMES seed: a custom-coloured UI + open editor,
    /// in-memory only (see the hook in `new`).
    pub(super) fn seed_theme_editor_shot(&mut self, cx: &mut Context<Self>) {
        let violet = crate::themes::CustomTheme {
            name: "Midnight Violet".into(),
            base_theme: "MindVault Default Dark".into(),
            tint_hue: 257.417,
            tint_chroma: 0.046,
            accent_hue: 276.935,
            accent_chroma: 0.182,
            radius: 12.0,
            font_size: 14.0,
            line_width: 820.0,
            glass_opacity: 65,
            accent_color: Some("#a78bfa".into()),
            background_color: Some("#17141f".into()),
            text_color: Some("#ece7f5".into()),
        };
        let paper = crate::themes::CustomTheme {
            name: "Solar Paper".into(),
            base_theme: "MindVault Default Light".into(),
            tint_hue: 58.071,
            tint_chroma: 0.013,
            accent_hue: 45.0,
            accent_chroma: 0.15,
            radius: 6.0,
            ..crate::themes::CustomTheme::default()
        };
        self.saved_themes = vec![violet.clone(), paper];
        self.custom_theme = violet;
        self.active_custom_theme = Some("Midnight Violet".into());
        self.theme_name_field
            .update(cx, |field, cx| field.set_content("Midnight Violet", cx));
        self.readable_line_length = true;
        self.settings.open = true;
        self.settings.tab = crate::settings::SettingsTab::Appearance;
        self.theme_open_slot = Some(crate::themes::ColorSlot::Accent);
        self.theme_message = Some("Loaded theme \u{201c}Midnight Violet\u{201d}.".into());
        self.install_theme_inner("MindVault Default Dark", cx, false);
        self.sync_theme_pickers(cx);
    }

    /// SHOT_FONTS=1 seed: Settings → Appearance → Fonts with large
    /// sizes, bundled families and zoom up, so the font controls
    /// photograph without a compositor. In-memory only: nothing
    /// here persists (run the shot against a temp HOME/vault).
    pub(super) fn seed_fonts_shot(&mut self, cx: &mut Context<Self>) {
        self.fonts = crate::fonts::FontSettings {
            editor_family: Some("Geist Mono".into()),
            editor_size: 18.0,
            reading_family: Some("Geist".into()),
            reading_size: 20.0,
            mono_family: Some("Geist Mono".into()),
            mono_size: 16.0,
            zoom: 4.0,
            icon_scale: 1.25,
            line_height: 1.9,
            paragraph_spacing: 1.0,
            list_spacing: 0.35,
            heading_spacing: 1.0,
            layout_density: 1.0,
        };
        self.settings.open = true;
        self.settings.tab = crate::settings::SettingsTab::Appearance;
        let name = self.theme_name;
        self.install_theme_inner(name, cx, false);
    }

    /// Settings family-card pick: leaves any file theme (which pins
    /// its own base family); snippets stay enabled. Internal
    /// applies (glass slider, appearance switch) use `apply_theme`
    /// and keep the file theme.
    pub(crate) fn apply_family_theme(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_user_theme.is_some() && crate::themes::find_def(name).is_some() {
            self.active_user_theme = None;
            self.active_custom_theme = None;
        }
        self.apply_theme(name, window, cx);
    }

    pub(crate) fn apply_theme(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.install_theme(name, cx) {
            self.sync_theme_pickers(cx);
            let theme = Theme::of(cx);
            // Client-decorated windows must stay transparent so the frame's
            // rounded corners and shadow band don't get painted over.
            let appearance = match (
                theme.window_background_appearance(),
                window.window_decorations(),
            ) {
                (gpui::WindowBackgroundAppearance::Opaque, gpui::Decorations::Client { .. }) => {
                    gpui::WindowBackgroundAppearance::Transparent
                }
                (appearance, _) => appearance,
            };
            window.set_background_appearance(appearance);
            window.set_background_blur(theme.window_blur.into());
        }
    }

    /// Settings → Appearance Dark/Light: switch to the same family's
    /// theme in the other appearance (keeping glass), through
    /// `apply_theme`, so the choice persists like any theme pick.
    /// Families with no counterpart just flip the appearance mode.
    pub(crate) fn apply_appearance(
        &mut self,
        appearance: Appearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match crate::themes::counterpart(self.theme_name, appearance) {
            Some(name) => self.apply_theme(name, window, cx),
            None => {
                cx.set_appearance_mode(match appearance {
                    Appearance::Dark => theme::appearance::AppearanceMode::Dark,
                    Appearance::Light => theme::appearance::AppearanceMode::Light,
                });
                cx.notify();
            }
        }
    }

    pub(crate) fn set_glass_opacity(
        &mut self,
        opacity: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.glass_opacity = opacity.min(100);
        let name = self.theme_name;
        self.apply_theme(name, window, cx);
    }

    /// Settings → Appearance: follow the OS accent colour.
    pub(crate) fn toggle_system_accent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.use_system_accent = !self.settings.use_system_accent;
        if self.settings.use_system_accent && crate::platform::system_accent().is_none() {
            self.show_notice(
                "No system accent found on this desktop; keeping the theme accent",
                cx,
            );
        }
        let name = self.theme_name;
        self.apply_theme(name, window, cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Settings → Appearance: pick a custom app icon image. Linux
    /// writes a user desktop entry; other platforms get the honest
    /// bundle-icon explanation (see `platform::apply_custom_icon`).
    pub(crate) fn pick_custom_icon(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose app icon".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                let icon = path.display().to_string();
                match crate::platform::apply_custom_icon(Some(&icon)) {
                    Ok(()) => {
                        this.settings.custom_icon = icon;
                        this.show_notice(
                            "Custom icon saved; it applies to the launcher/taskbar (restart may be needed)",
                            cx,
                        );
                    }
                    Err(message) => this.show_notice(message, cx),
                }
                this.persist_state(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn clear_custom_icon(&mut self, cx: &mut Context<Self>) {
        match crate::platform::apply_custom_icon(None) {
            Ok(()) => {
                self.settings.custom_icon.clear();
                self.show_notice("Custom icon removed; packaged icon restored", cx);
            }
            Err(message) => self.show_notice(message, cx),
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// Sync the sidebar slide animations with `left_open` /
    /// `right_open` and lease frames while either is mid-flight.
    /// Runs once per render, so every toggle entry point (titlebar
    /// button, shortcut, palette, ribbon, focus mode) animates
    /// through here. The first render snaps to the restored layout
    /// instead of animating from the constructor defaults, and
    /// applies the SHOT_SIDEBAR_ANIM=<left|right|both>:<0..1> seed
    /// that freezes a mid-animation frame for screenshots.
    pub(super) fn sync_sidebar_anims(&mut self, cx: &mut Context<Self>) {
        if !self.sidebar_anim_ready {
            self.sidebar_anim_ready = true;
            self.left_anim.borrow_mut().snap(self.left_open);
            self.right_anim.borrow_mut().snap(self.right_open);
            if let Ok(seed) = std::env::var("SHOT_SIDEBAR_ANIM")
                && let Some((side, fraction)) = seed.split_once(':')
                && let Ok(fraction) = fraction.parse::<f32>()
            {
                if side == "left" || side == "both" {
                    self.left_open = true;
                    self.left_anim.borrow_mut().hold(fraction, true);
                }
                if side == "right" || side == "both" {
                    self.right_open = true;
                    self.right_anim.borrow_mut().hold(fraction, true);
                }
            }
            return;
        }
        let now = std::time::Instant::now();
        let reduced = self.settings.reduce_motion;
        let left = self
            .left_anim
            .borrow_mut()
            .set_target(self.left_open, now, reduced);
        let right = self
            .right_anim
            .borrow_mut()
            .set_target(self.right_open, now, reduced);
        if left || right {
            // 60fps for the 220ms run; the lease lapses on its own
            // once settled, so idle costs nothing.
            self.painter
                .lease(60.0, std::time::Duration::from_millis(300), cx);
        }
    }

    /// Snap both sidebar animations to the current open state:
    /// layout/vault restore, where sliding would fight the state
    /// being applied.
    pub(super) fn snap_sidebar_anims(&self) {
        self.left_anim.borrow_mut().snap(self.left_open);
        self.right_anim.borrow_mut().snap(self.right_open);
    }

    fn editor_min_width(&self) -> f32 {
        match &self.split {
            Some(split) if split.axis == crate::layout::SplitAxis::Right => {
                2.0 * crate::layout::PANE_MIN_WIDTH + 12.0
            }
            _ => crate::layout::EDITOR_MIN_WIDTH,
        }
    }

    /// The sidebar widths to paint at this window size (see
    /// `layout::effective_sidebars`): stored widths shrink, then
    /// auto-hide right-then-left, before the editor is squeezed
    /// below its minimum. Paint-only — stored state is untouched,
    /// so widening restores the user's layout exactly. The stored
    /// width is scaled by the slide-animation fraction, so a
    /// closing panel stays painted (shrinking) until it lands and
    /// an opening one grows from the ribbon; the responsive
    /// auto-hide itself stays instant.
    pub(super) fn effective_sidebars(&self, window: &Window) -> (Option<f32>, Option<f32>) {
        let now = std::time::Instant::now();
        let left_fraction = self.left_anim.borrow().fraction(now);
        let right_fraction = self.right_anim.borrow().fraction(now);
        crate::layout::effective_sidebars(
            f32::from(window.bounds().size.width),
            RIBBON_WIDTH,
            (left_fraction > 0.001).then_some(self.left_width * left_fraction),
            (right_fraction > 0.001).then_some(self.right_width * right_fraction),
            self.editor_min_width(),
        )
    }

    /// The widths the sidebar *contents* lay out at: the settled
    /// effective widths, so during the slide the panel is clipped
    /// by its animated outer width instead of its text reflowing
    /// or squishing every frame.
    pub(super) fn sidebar_content_widths(&self, window: &Window) -> (Option<f32>, Option<f32>) {
        let now = std::time::Instant::now();
        let left_present = self.left_open || self.left_anim.borrow().fraction(now) > 0.001;
        let right_present = self.right_open || self.right_anim.borrow().fraction(now) > 0.001;
        crate::layout::effective_sidebars(
            f32::from(window.bounds().size.width),
            RIBBON_WIDTH,
            left_present.then_some(self.left_width),
            right_present.then_some(self.right_width),
            self.editor_min_width(),
        )
    }

    pub(super) fn title_bar(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The strip over the sidebar carries its switcher, exactly as wide as
        // the ribbon and the panel below it, so the tabs begin where the note
        // pane begins.
        let (effective_left, effective_right) = self.effective_sidebars(window);
        let left_width = RIBBON_WIDTH + effective_left.unwrap_or(0.0);
        let painter = self.painter;

        let view = |id: &'static str, icon: &'static [u8], active: bool| {
            shell::icon(theme, painter, id, icon, active).id(id)
        };

        // `true`: reserve the macOS traffic-light inset (78px there,
        // 0 elsewhere, and stood down in fullscreen). Passing false
        // painted the sidebar toggle underneath AppKit's lights.
        titlebar::titlebar("notes-titlebar", true, window)
            .flex_none()
            .bg(theme.sidebar_bg())
            .child(
                stack::row()
                    .flex_none()
                    .w(px(left_width))
                    .h_full()
                    .gap(px(theme::layout::space_4()))
                    .px(px(theme::layout::space_6()))
                    .child(
                        self.tab_press(
                            theme,
                            "toggle-left",
                            shell::icon(
                                theme,
                                painter,
                                "toggle-left",
                                glyph::PanelLeft,
                                effective_left.is_some(),
                            )
                            .id("toggle-left")
                            .tooltip(shell::command_tip(
                                "Toggle left sidebar",
                                "toggle-left-sidebar",
                                &self.hotkey_overrides,
                            )),
                            cx,
                            |this, _window, cx| {
                                this.left_open = !this.left_open;
                                this.persist_state(cx);
                                cx.notify();
                            },
                        ),
                    )
                    // The view switcher needs ~150px of sidebar
                    // beyond the toggle; below that the ribbon
                    // (always visible) does the switching.
                    .when(effective_left.is_some_and(|width| width >= 240.0), |row| {
                        row.child(
                            self.tab_press(
                                theme,
                                "view-files",
                                view(
                                    "view-files",
                                    glyph::Files,
                                    self.left_view == LeftView::Files,
                                )
                                .tooltip(shell::command_tip(
                                    "Files",
                                    "show-files",
                                    &self.hotkey_overrides,
                                ))
                                .ml(px(theme::layout::space_12())),
                                cx,
                                |this, _window, cx| this.show_in_left(LeftView::Files, cx),
                            ),
                        )
                        .child(
                            self.tab_press(
                                theme,
                                "view-search",
                                view(
                                    "view-search",
                                    glyph::Search,
                                    self.left_view == LeftView::Search,
                                )
                                .tooltip(shell::command_tip(
                                    "Search",
                                    "show-search",
                                    &self.hotkey_overrides,
                                )),
                                cx,
                                |this, window, cx| this.focus_search(window, cx),
                            ),
                        )
                        .child(
                            self.tab_press(
                                theme,
                                "view-bookmarks",
                                view(
                                    "view-bookmarks",
                                    glyph::Bookmark,
                                    self.left_view == LeftView::Bookmarks,
                                )
                                .tooltip(shell::command_tip(
                                    "Bookmarks",
                                    "show-bookmarks",
                                    &self.hotkey_overrides,
                                )),
                                cx,
                                |this, _window, cx| this.show_in_left(LeftView::Bookmarks, cx),
                            ),
                        )
                    }),
            )
            .child(
                stack::row()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(theme::layout::space_4()))
                    .px(px(theme::layout::space_6()))
                    .child(if self.split.is_some() {
                        // Each pane paints its own tab strip.
                        shell::spacer().into_any_element()
                    } else {
                        self.tab_strip(theme, window, cx, &self.tabs.clone(), true, false)
                    })
                    // No spacer beside the grip: spacer and grip are both
                    // flex_1, which left the tab strip a third of the bar
                    // however many tabs were open. The grip alone takes
                    // whatever the (content-sized, shrinkable) strip leaves.
                    .child(titlebar::grip("notes-grip", &self.drag, window)),
            )
            .child({
                let locale = self.settings.locale;
                let tabs_dropdown = ContextMenu::trigger(
                    self.tab_press(
                        theme,
                        "tab-list",
                        shell::icon(theme, painter, "tab-list", glyph::ChevronDown, false)
                            .id("tab-list")
                            .tooltip(move |window, cx| {
                                Tooltip::text(crate::i18n::t(locale, "common.tabs"), window, cx)
                            }),
                        cx,
                        |this, window, cx| {
                            ContextMenu::toggle(
                                this,
                                |this: &mut NotesApp| &mut this.tabs_menu,
                                (),
                                Place::BelowEnd,
                                |this, _, _cx| {
                                    (
                                        this.tabs_menu_items(),
                                        move |this: &mut NotesApp, path: &[usize], _window, cx| {
                                            this.handle_tabs_menu(path, cx);
                                        },
                                    )
                                },
                                window,
                                cx,
                            );
                        },
                    ),
                    |this: &mut NotesApp| &mut this.tabs_menu,
                    (),
                    cx,
                );
                let tabs_dropdown = gpui::div().relative().child(tabs_dropdown).children(
                    self.tabs_menu.render_for(
                        &(),
                        "tabs-menu",
                        |this: &mut NotesApp| &mut this.tabs_menu,
                        window,
                        cx,
                    ),
                );

                // Commander titlebar pins, left of the tab list.
                let mut titlebar_pins: Vec<AnyElement> = Vec::new();
                for pinned in &self.commander.titlebar {
                    if let Some(command) = crate::commands::command(pinned) {
                        let id = command.id;
                        titlebar_pins.push(
                            self.tab_press(
                                theme,
                                &format!("titlebar-pinned-{id}"),
                                shell::icon(
                                    theme,
                                    painter,
                                    SharedString::from(format!("titlebar-pinned-{id}")),
                                    command.icon,
                                    false,
                                )
                                .id(SharedString::from(format!("titlebar-pinned-{id}")))
                                .tooltip(shell::command_tip(
                                    command.title,
                                    id,
                                    &self.hotkey_overrides,
                                )),
                                cx,
                                move |this, window, cx| this.run_command(id, window, cx),
                            )
                            .into_any_element(),
                        );
                    }
                }
                let controls = window.window_controls();
                // macOS paints its own traffic lights (left); the
                // app-painted cluster would duplicate them top-right.
                // `window_controls` defaults to all-true there, so
                // gate on the OS, not the controls struct. Same for
                // the native frame style where the OS granted
                // server decorations (Wave 15).
                let app_captions = !cfg!(target_os = "macos")
                    && crate::settings_window::paint_app_captions(
                        self.settings.window_frame,
                        window.window_decorations(),
                    );
                let maximized = window.is_maximized();
                stack::row()
                    .flex_none()
                    .h_full()
                    .items_center()
                    .gap(px(theme::layout::space_4()))
                    .pr(px(theme::layout::space_4()))
                    // Link bucket: first button in the top-right
                    // cluster, before pins/tabs/window controls.
                    .when(
                        crate::builtin_plugins::enabled(
                            &self.settings.core_disabled,
                            "link-bucket",
                        ),
                        |row| {
                            row.child(
                                self.tab_press(
                                    theme,
                                    "save-link-top",
                                    shell::icon(
                                        theme,
                                        painter,
                                        "save-link-top",
                                        glyph::BookmarkPlus,
                                        false,
                                    )
                                    .id("save-link-top")
                                    .tooltip(
                                        shell::command_tip(
                                            "Save link to bucket",
                                            "save-link",
                                            &self.hotkey_overrides,
                                        ),
                                    ),
                                    cx,
                                    |this, window, cx| this.open_link_bucket(window, cx),
                                ),
                            )
                        },
                    )
                    .children(titlebar_pins)
                    .child(tabs_dropdown)
                    .child(
                        self.tab_press(
                            theme,
                            "toggle-right-top",
                            shell::icon(
                                theme,
                                painter,
                                "toggle-right-top",
                                glyph::PanelRight,
                                effective_right.is_some(),
                            )
                            .id("toggle-right-top")
                            .tooltip(shell::command_tip(
                                "Toggle right sidebar",
                                "toggle-right-sidebar",
                                &self.hotkey_overrides,
                            )),
                            cx,
                            |this, _window, cx| {
                                this.right_open = !this.right_open;
                                this.persist_state(cx);
                                cx.notify();
                            },
                        ),
                    )
                    .child(gpui::div().w(px(theme::layout::WIDTH_4)))
                    .when(app_captions && controls.minimize, |row| {
                        row.child(
                            self.tab_press(
                                theme,
                                "window-minimize",
                                shell::caption_button(
                                    theme,
                                    "window-minimize",
                                    glyph::Minus,
                                    false,
                                )
                                .tooltip(move |window, cx| {
                                    Tooltip::text(
                                        crate::i18n::t(locale, "common.minimize"),
                                        window,
                                        cx,
                                    )
                                }),
                                cx,
                                |_this, window, _cx| window.minimize_window(),
                            ),
                        )
                    })
                    .when(app_captions && controls.maximize, |row| {
                        row.child(
                            self.tab_press(
                                theme,
                                "window-maximize",
                                shell::caption_button(
                                    theme,
                                    "window-maximize",
                                    if maximized {
                                        glyph::Copy
                                    } else {
                                        glyph::Square
                                    },
                                    false,
                                )
                                .tooltip(move |window, cx| {
                                    Tooltip::text(
                                        if maximized { "Restore" } else { "Maximize" },
                                        window,
                                        cx,
                                    )
                                }),
                                cx,
                                |_this, window, _cx| window.zoom_window(),
                            ),
                        )
                    })
                    .when(app_captions, |row| {
                        row.child(self.tab_press(
                            theme,
                            "window-close",
                            shell::caption_button(theme, "window-close", glyph::X, true).tooltip(
                                move |window, cx| {
                                    Tooltip::text(
                                        crate::i18n::t(locale, "common.close"),
                                        window,
                                        cx,
                                    )
                                },
                            ),
                            cx,
                            |this, window, cx| this.request_window_close(window, cx),
                        ))
                    })
            })
            .into_any_element()
    }

    /// A tab group's swatch colour in this theme.
    pub(super) fn group_color(color: crate::tab_state::GroupColor) -> gpui::Hsla {
        crate::themes::parse_hex(color.hex()).unwrap_or(gpui::Hsla {
            h: 0.6,
            s: 0.5,
            l: 0.5,
            a: 1.0,
        })
    }

    /// One pane's tab strip. `focused_pane` is whether this strip
    /// belongs to the pane holding the keyboard; `visual_second`
    /// which side of a split it paints on (false when unsplit).
    /// Clicking a tab in the unfocused pane focuses that pane first.
    /// Pinned tabs show a pin and no close button; group members
    /// carry their group's colour, with a chip before each group.
    pub(super) fn tab_strip(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
        strip: &Strip<NoteId>,
        focused_pane: bool,
        visual_second: bool,
    ) -> AnyElement {
        let pane = usize::from(visual_second);
        let pane_state = self.tab_state_for(visual_second).clone();
        // Painted items: visible tabs with group chips interleaved
        // (collapsed members hide, the active tab never does).
        // This list is also the reorder bar's strip, so drag
        // indices translate back through `reorder_items`.
        let item_ids = pane_state.strip_items(strip.tabs(), strip.active().copied());
        let mut items = Vec::new();
        for id in &item_ids {
            let id = *id;
            // Group chip: name + colour + member count; click
            // collapses/expands, right-click edits the group.
            if let Some(group_id) = pane_state.chip_group(id).map(str::to_string) {
                let Some(group) = pane_state.group(&group_id).cloned() else {
                    continue;
                };
                let color = Self::group_color(group.color);
                let mut wash = color;
                wash.a = 0.18;
                let count = pane_state.members(strip.tabs(), &group_id).len();
                let dot = gpui::div()
                    .size(px(theme::layout::SIZE_9))
                    .rounded(px(theme::corner::radius(5.0)))
                    .bg(color)
                    .flex_none();
                let label = Label::new(group.name.clone())
                    .with_lead(dot)
                    .with_badge(count.to_string());
                let key = SharedString::from(format!("group-chip-{pane}-{group_id}"));
                let tip = if group.collapsed {
                    format!("{} group ({count} tabs) — click to expand", group.name)
                } else {
                    format!("{} group ({count} tabs) — click to collapse", group.name)
                };
                let toggle_id = group_id.clone();
                let edit_id = group_id;
                let chip = tabs::tab(theme, key, label, tabs::State::Resting)
                    .h(px(theme::layout::HEIGHT_32))
                    .bg(wash)
                    .border_color(color)
                    .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.focus_pane(visual_second, cx);
                        this.toggle_group_collapsed(&toggle_id, cx);
                    }))
                    .on_secondary_press(cx.listener(
                        move |this, _: &Point<gpui::Pixels>, _, cx| {
                            this.focus_pane(visual_second, cx);
                            this.open_tab_group_editor(&edit_id, cx);
                        },
                    ));
                items.push((id, chip));
                continue;
            }
            // A tab whose note is gone paints nothing; delete prunes
            // ids, so this is only a guard against stale state. The
            // statistics tab is the one note-less tab that paints.
            let note = self.note_index(id);
            let is_stats = self.is_stats_tab(id);
            let is_todo = self.is_todo_tab(id);
            let feat_kind = self.feat_tab_kind(id);
            if note.is_none() && !is_stats && !is_todo && feat_kind.is_none() {
                continue;
            }
            let key = SharedString::from(format!("note-{pane}-{id}"));
            let state = match (focused_pane, strip.active() == Some(&id)) {
                (true, true) => tabs::State::Focused,
                (false, true) => tabs::State::Front,
                _ => tabs::State::Resting,
            };
            let pinned = pane_state.is_pinned(id);
            let group = pane_state.group_of(id).cloned();
            let title = if is_stats {
                "Vault statistics".to_string()
            } else if let Some(kind) = feat_kind {
                kind.title().to_string()
            } else if is_todo {
                self.todo_tab_title(id)
            } else if let Some(note) = note
                && (self.conflicts.contains(&note) || self.missing.contains(&note))
            {
                format!("! {}", self.notes[note].title)
            } else {
                note.map(|note| self.notes[note].title.clone())
                    .unwrap_or_default()
            };
            let mut label = Label::new(title.clone());
            if is_stats {
                label = label.with_icon(glyph::ChartColumn);
            }
            if is_todo {
                label = label.with_icon(glyph::ListTodo);
            }
            if let Some(kind) = feat_kind {
                label = label.with_icon(match kind {
                    super::study_features::FeatTab::Flashcards => glyph::Layers,
                    super::study_features::FeatTab::Study => glyph::BookOpen,
                });
            }
            if pinned {
                // Pin indicator, and no close button: a pinned tab
                // can't be closed by a stray click (unpin via the
                // tab menu / command first).
                label = label.with_icon(glyph::Pin);
            }
            // Group members carry the colour as their border
            // (below), not a lead dot: at the 80px overflow floor
            // a dot would eat the whole label.
            if note.is_some_and(|note| self.dirty.contains(&note)) {
                label = label.mark(Icon::glyph(glyph::Circle).solid());
            }
            if !pinned {
                let close = tabs::close(
                    theme,
                    key.clone(),
                    match state {
                        tabs::State::Focused => Close::Always,
                        tabs::State::Resting | tabs::State::Front => Close::OnHover,
                    },
                )
                .tooltip(shell::command_tip(
                    "Close tab",
                    "close-tab",
                    &self.hotkey_overrides,
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.focus_pane(visual_second, cx);
                    if is_stats {
                        this.close_stats_tab(cx);
                    } else if let Some(kind) = feat_kind {
                        this.close_feat_tab(kind, cx);
                    } else if is_todo {
                        this.close_todo_tab(id, cx);
                    } else if let Some(note) = note {
                        this.close(note, cx);
                    }
                }));
                label = label.with_close(close);
            }
            let tip = match (&group, pinned) {
                (Some(group), true) => format!("{title} — pinned, in {} group", group.name),
                (Some(group), false) => format!("{title} — {} group", group.name),
                (None, true) => format!("{title} — pinned"),
                (None, false) => title,
            };
            let menu_key = TabMenuKey { visual_second, id };
            let mut tab = tabs::tab(theme, key, label, state)
                .h(px(theme::layout::HEIGHT_32))
                .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.focus_pane(visual_second, cx);
                    if is_stats {
                        this.open_stats_tab(cx);
                    } else if let Some(kind) = feat_kind {
                        this.open_feat_tab(kind, cx);
                    } else if is_todo {
                        this.open_todo_tab(id, cx);
                    } else if let Some(note) = note {
                        this.show(note, cx);
                    }
                }))
                .on_secondary_press(cx.listener(
                    move |this, position: &Point<gpui::Pixels>, window, cx| {
                        let items = this.tab_menu_items(menu_key);
                        this.tab_menu.open(
                            menu_key,
                            Place::At(*position),
                            items,
                            move |this, path, _window, cx| {
                                this.handle_tab_menu(menu_key, path, cx);
                            },
                            window,
                            cx,
                        );
                    },
                ));
            if let Some(group) = &group {
                tab = tab
                    .border_b_2()
                    .border_color(Self::group_color(group.color));
            }
            let tab = tab.children(self.tab_menu.render_for(
                &menu_key,
                SharedString::from(format!("tab-menu-{pane}-{id}")),
                |this: &mut NotesApp| &mut this.tab_menu,
                window,
                cx,
            ));
            items.push((id, tab));
        }

        // Reorder state is per visual pane; the strip it mutates is
        // whichever of tabs/other currently paints on that side.
        // The bar's strip is the painted items (chips + visible
        // tabs); moves translate back to tab order through
        // `PaneTabState::reorder_items`, so collapsed members and
        // group blocks move correctly.
        let painted: Vec<NoteId> = items.iter().map(|(id, _)| *id).collect();
        let mut bar_strip = Strip::from_iter(painted);
        if let Some(active) = strip.active().copied() {
            bar_strip.activate(&active);
        }
        let reorder = if visual_second {
            &self.reorder_other
        } else {
            &self.reorder
        };
        let mut bar = reorder
            .bar(
                SharedString::from(format!("bezel-note-tabs-{pane}")),
                &bar_strip,
                items,
            )
            .on_reorder(cx.listener(move |this, step: &tabs::Move, _, cx| {
                let is_other = this
                    .split
                    .as_ref()
                    .is_some_and(|split| split.focused_second != visual_second);
                let (order, active, state) = if is_other {
                    match &this.split {
                        Some(split) => (
                            split.other.tabs().to_vec(),
                            split.other.active().copied(),
                            split.other_state.clone(),
                        ),
                        None => return,
                    }
                } else {
                    (
                        this.tabs.tabs().to_vec(),
                        this.tabs.active().copied(),
                        this.tab_state.clone(),
                    )
                };
                let Some(next) = state.reorder_items(&order, active, step.from, step.to) else {
                    return;
                };
                let mut rebuilt = Strip::from_iter(next);
                if let Some(active) = active {
                    rebuilt.activate(&active);
                }
                if is_other {
                    if let Some(split) = &mut this.split {
                        split.other = rebuilt;
                    }
                } else {
                    this.tabs = rebuilt;
                }
                this.persist_state(cx);
                cx.notify();
            }));

        if focused_pane && let Some(state) = &self.version_history {
            let title = format!("History: {}", state.title);
            let key = SharedString::from("version-history-tab");
            let close = tabs::close(theme, key.clone(), Close::Always)
                .tooltip(|window, cx| Tooltip::text("Close version history", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.close_version_history(cx)));
            let label = Label::new(title).with_close(close);
            let tab_state = if self.history_tab_active {
                tabs::State::Focused
            } else {
                tabs::State::Resting
            };
            let tab = tabs::tab(theme, key, label, tab_state)
                .h(px(theme::layout::HEIGHT_32))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.history_tab_active = true;
                    this.pending_focus = None;
                    cx.notify();
                }));
            bar = bar.trailing(tab);
        }

        let plus = self.tab_press(
            theme,
            &format!("tab-new-note-{pane}"),
            shell::icon(
                theme,
                self.painter,
                SharedString::from(format!("tab-new-note-{pane}")),
                glyph::Plus,
                false,
            )
            .id(SharedString::from(format!("tab-new-note-{pane}")))
            .tooltip(shell::command_tip(
                "New note",
                "new-note",
                &self.hotkey_overrides,
            )),
            cx,
            move |this, _window, cx| {
                this.focus_pane(visual_second, cx);
                this.add_note(cx);
            },
        );

        let stacked = self.tab_press(
            theme,
            &format!("tab-stacked-{pane}"),
            shell::icon(
                theme,
                self.painter,
                SharedString::from(format!("tab-stacked-{pane}")),
                glyph::Layers,
                pane_state.stacked,
            )
            .id(SharedString::from(format!("tab-stacked-{pane}")))
            .tooltip(shell::command_tip(
                "Stacked tabs",
                "toggle-stacked-tabs",
                &self.hotkey_overrides,
            )),
            cx,
            move |this, _window, cx| {
                this.focus_pane(visual_second, cx);
                this.toggle_stacked_tabs(cx);
            },
        );

        // Content-sized but shrinkable: with few tabs the + sits right
        // after the last one (Obsidian-style); with many, the strip
        // shrinks, tabs narrow to their 80px floor, then the bar
        // scrolls with the active tab kept visible — the + and the
        // stacked toggle never shrink or leave the row.
        stack::row()
            .flex_shrink_1()
            .min_w_0()
            .h_full()
            .items_center()
            .gap(px(theme::layout::space_2()))
            .child(bar)
            .child(plus.flex_none())
            .child(stacked.flex_none())
            .into_any_element()
    }

    pub(super) fn ribbon(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Active means *painted*: a sidebar the responsive layout
        // auto-hid at this width does not light its ribbon button.
        let (effective_left, effective_right) = self.effective_sidebars(window);
        let left_visible = effective_left.is_some();
        let right_visible = effective_right.is_some();
        // Short windows: ~23 items at 32px need ~820px. Items
        // compact as height shrinks, and the top cluster scrolls
        // (below) so nothing is ever clipped off the bottom.
        let window_height = f32::from(window.bounds().size.height);
        let item_h = if window_height >= 860.0 {
            32.0
        } else if window_height >= 640.0 {
            29.0
        } else {
            26.0
        };
        let gap = if window_height >= 860.0 { 3.0 } else { 2.0 };
        let files = left_visible && self.left_view == LeftView::Files;
        let search = left_visible && self.left_view == LeftView::Search;
        let bookmarks = left_visible && self.left_view == LeftView::Bookmarks;
        let tags = left_visible && self.left_view == LeftView::Tags;
        let calendar = left_visible && self.left_view == LeftView::Calendar;
        let outline = right_visible && self.right_tab == RightTab::Outline;
        let backlinks = right_visible && self.right_tab == RightTab::Backlinks;
        let links = right_visible && self.right_tab == RightTab::Links;
        let related = right_visible && self.right_tab == RightTab::Related;
        let painter = self.painter;

        // Every ribbon button names itself and, where its command is
        // bound, shows the effective chord (rebinding moves the hint).
        let locale = self.settings.locale;
        let overrides = &self.hotkey_overrides;
        let core_disabled = self.settings.core_disabled.clone();
        let plugin_settings = self.settings.plugin_settings.clone();
        let git_enabled = self.settings.git_integration_enabled;
        let page_preview_enabled = self.settings.page_preview_enabled;
        let item_disabled = core_disabled.clone();
        let item_settings = plugin_settings.clone();
        let item = move |id: &'static str,
                         icon: &'static [u8],
                         active: bool,
                         tip: String,
                         command: Option<&'static str>| {
            // Plugin off (or its ribbon row hidden): button goes away.
            let disabled =
                command.is_some_and(|command| {
                    crate::settings::core_plugin_for_command(command).is_some_and(|plugin| {
                        plugin.ribbon.as_ref().is_some_and(|ribbon| {
                            ribbon.element_id == id && ribbon.command == command
                        }) && (!plugin.essential
                            && (!crate::builtin_plugins::enabled(&item_disabled, plugin.id)
                                || (plugin.id == "git" && !git_enabled)
                                || (plugin.id == "page-preview" && !page_preview_enabled)
                                || !crate::builtin_plugins::ribbon_visible(
                                    &item_settings,
                                    plugin.id,
                                )))
                    })
                });
            if disabled {
                return gpui::div()
                    .id(id)
                    .w(px(theme::layout::WIDTH_0))
                    .h(px(theme::layout::HEIGHT_0))
                    .opacity(0.0);
            }
            let chord = command
                .and_then(crate::commands::command)
                .and_then(|command| crate::commands::effective_chord(command, overrides))
                .map(|chord| chord.display());
            shell::icon(theme, painter, id, icon, active)
                .w(px(theme::layout::WIDTH_34))
                .h(px(item_h))
                .tooltip(move |window, cx| match &chord {
                    Some(chord) => Tooltip::with_keystroke(tip.clone(), chord.clone(), window, cx),
                    None => Tooltip::text(tip.clone(), window, cx),
                })
        };

        // Movable plugins in the user's order; a plugin that is
        // off (or ribbon-hidden) is not constructed at all, so it
        // leaves no gap and no invisible tab stop. Turning it
        // back on reinserts it at its ordered place. Dragging an
        // icon reorders (insertion line, Esc cancels, click still
        // clicks — gpui's drag threshold); right-click offers
        // hide/move/settings. Essential plugins stay pinned in
        // the bottom cluster below the separator.
        let extra_hidden: std::collections::BTreeSet<String> = [
            (!git_enabled).then(|| "git".to_string()),
            (!page_preview_enabled).then(|| "page-preview".to_string()),
        ]
        .into_iter()
        .flatten()
        .collect();
        let visible = crate::builtin_plugins::visible_ribbon_ids(
            &self.settings.plugin_order,
            &core_disabled,
            &plugin_settings,
            &extra_hidden,
        );
        let order = crate::builtin_plugins::sanitize_order(&self.settings.plugin_order);
        let mut movable = shell::rail().w_full().gap(px(gap));
        for id in visible
            .iter()
            .copied()
            .filter(|id| order.iter().any(|kept| kept == id))
        {
            let button = match id {
                "file-explorer" => Some(self.tab_press(
                    theme,
                    "ribbon-files",
                    item(
                        "ribbon-files",
                        glyph::Files,
                        files,
                        crate::i18n::t(locale, "ribbon.files").to_string(),
                        Some("show-files"),
                    ),
                    cx,
                    |this, _window, cx| {
                        if this.left_open && this.left_view == LeftView::Files {
                            this.left_open = false;
                        } else {
                            this.left_open = true;
                            this.left_view = LeftView::Files;
                        }
                        this.persist_state(cx);
                        cx.notify();
                    },
                )),
                "search" => Some(self.tab_press(
                    theme,
                    "ribbon-search",
                    item(
                        "ribbon-search",
                        glyph::Search,
                        search,
                        crate::i18n::t(locale, "ribbon.search").to_string(),
                        Some("show-search"),
                    ),
                    cx,
                    |this, window, cx| this.focus_search(window, cx),
                )),
                "bookmarks" => Some(self.tab_press(
                    theme,
                    "ribbon-bookmarks",
                    item(
                        "ribbon-bookmarks",
                        glyph::Bookmark,
                        bookmarks,
                        crate::i18n::t(locale, "ribbon.bookmarks").to_string(),
                        Some("show-bookmarks"),
                    ),
                    cx,
                    |this, _window, cx| this.show_in_left(LeftView::Bookmarks, cx),
                )),
                "graph" => Some(self.tab_press(
                    theme,
                    "ribbon-graph",
                    item(
                        "ribbon-graph",
                        glyph::GitGraph,
                        self.graph.is_some(),
                        crate::i18n::t(locale, "ribbon.graph").to_string(),
                        Some("graph-global"),
                    ),
                    cx,
                    |this, _window, cx| this.open_graph(crate::graph_view::GraphMode::Global, cx),
                )),
                "canvas" => Some(self.tab_press(
                    theme,
                    "ribbon-canvas",
                    item(
                        "ribbon-canvas",
                        glyph::SquareDashed,
                        self.canvas_pane.is_some(),
                        crate::i18n::t(locale, "ribbon.canvas").to_string(),
                        Some("new-canvas"),
                    ),
                    cx,
                    |this, _window, cx| this.create_canvas(cx),
                )),
                "drawings" => Some(self.tab_press(
                    theme,
                    "ribbon-drawing",
                    item(
                        "ribbon-drawing",
                        glyph::Pencil,
                        self.drawing_pane.is_some(),
                        crate::i18n::t(locale, "ribbon.drawing").to_string(),
                        Some("new-drawing"),
                    ),
                    cx,
                    |this, _window, cx| this.create_drawing(cx),
                )),
                "daily-notes" => Some(self.tab_press(
                    theme,
                    "ribbon-daily",
                    item(
                        "ribbon-daily",
                        glyph::CalendarDays,
                        false,
                        crate::i18n::t(locale, "ribbon.daily").to_string(),
                        Some("daily-note"),
                    ),
                    cx,
                    |this, _window, cx| this.open_daily_note(cx),
                )),
                "quick-capture" => Some(self.tab_press(
                    theme,
                    "ribbon-quick-capture",
                    item(
                        "ribbon-quick-capture",
                        glyph::Zap,
                        self.capture.open,
                        crate::i18n::t(locale, "ribbon.quick_capture").to_string(),
                        Some("quick-capture"),
                    ),
                    cx,
                    |this, _window, cx| this.open_quick_capture(cx),
                )),
                "command-palette" => Some(self.tab_press(
                    theme,
                    "ribbon-command",
                    item(
                        "ribbon-command",
                        glyph::Command,
                        self.palette_open,
                        crate::i18n::t(locale, "ribbon.command_palette").to_string(),
                        Some("open-command-palette"),
                    ),
                    cx,
                    |this, window, cx| this.toggle_palette(window, cx),
                )),
                "calendar" => Some(self.tab_press(
                    theme,
                    "ribbon-calendar",
                    item(
                        "ribbon-calendar",
                        glyph::CalendarRange,
                        calendar,
                        crate::i18n::t(locale, "ribbon.calendar").to_string(),
                        Some("show-calendar"),
                    ),
                    cx,
                    |this, _window, cx| {
                        if this.left_open && this.left_view == LeftView::Calendar {
                            this.left_open = false;
                        } else {
                            this.show_in_left(LeftView::Calendar, cx);
                        }
                        this.persist_state(cx);
                        cx.notify();
                    },
                )),
                "templates" => Some(self.tab_press(
                    theme,
                    "ribbon-templates",
                    item(
                        "ribbon-templates",
                        glyph::CopyPlus,
                        false,
                        crate::i18n::t(locale, "ribbon.templates").to_string(),
                        Some("insert-template"),
                    ),
                    cx,
                    |this, _window, cx| this.open_template_picker(cx),
                )),
                "outline" => Some(self.tab_press(
                    theme,
                    "ribbon-outline",
                    item(
                        "ribbon-outline",
                        glyph::ListTree,
                        outline,
                        crate::i18n::t(locale, "ribbon.outline").to_string(),
                        Some("show-outline"),
                    ),
                    cx,
                    |this, _window, cx| {
                        if this.right_open && this.right_tab == RightTab::Outline {
                            this.right_open = false;
                        } else {
                            this.show_in_right(RightTab::Outline, cx);
                        }
                        this.persist_state(cx);
                        cx.notify();
                    },
                )),
                "backlinks" => Some(self.tab_press(
                    theme,
                    "ribbon-backlinks",
                    item(
                        "ribbon-backlinks",
                        glyph::Link2,
                        backlinks,
                        crate::i18n::t(locale, "ribbon.backlinks").to_string(),
                        Some("show-backlinks"),
                    ),
                    cx,
                    |this, _window, cx| {
                        if this.right_open && this.right_tab == RightTab::Backlinks {
                            this.right_open = false;
                        } else {
                            this.show_in_right(RightTab::Backlinks, cx);
                        }
                        this.persist_state(cx);
                        cx.notify();
                    },
                )),
                "links" => Some(self.tab_press(
                    theme,
                    "ribbon-links",
                    item(
                        "ribbon-links",
                        glyph::ArrowRight,
                        links,
                        crate::i18n::t(locale, "ribbon.links").to_string(),
                        Some("show-links"),
                    ),
                    cx,
                    |this, _window, cx| {
                        if this.right_open && this.right_tab == RightTab::Links {
                            this.right_open = false;
                        } else {
                            this.show_in_right(RightTab::Links, cx);
                        }
                        this.persist_state(cx);
                        cx.notify();
                    },
                )),
                "related-notes" => Some(self.tab_press(
                    theme,
                    "ribbon-related",
                    item(
                        "ribbon-related",
                        glyph::Sparkles,
                        related,
                        crate::i18n::t(locale, "ribbon.related").to_string(),
                        Some("show-related-notes"),
                    ),
                    cx,
                    |this, _window, cx| {
                        if this.right_open && this.right_tab == RightTab::Related {
                            this.right_open = false;
                        } else {
                            this.show_in_right(RightTab::Related, cx);
                        }
                        this.persist_state(cx);
                        cx.notify();
                    },
                )),
                "tags" => Some(self.tab_press(
                    theme,
                    "ribbon-tags",
                    item(
                        "ribbon-tags",
                        glyph::Tag,
                        tags,
                        "Tags".to_string(),
                        Some("show-tags"),
                    ),
                    cx,
                    |this, _window, cx| {
                        if this.left_open && this.left_view == LeftView::Tags {
                            this.left_open = false;
                        } else {
                            this.show_in_left(LeftView::Tags, cx);
                        }
                        this.persist_state(cx);
                        cx.notify();
                    },
                )),
                "git" => Some(self.tab_press(
                    theme,
                    "ribbon-git",
                    item(
                        "ribbon-git",
                        glyph::Merge,
                        left_visible && self.left_view == LeftView::Git,
                        crate::i18n::t(locale, "ribbon.git").to_string(),
                        Some("show-git-panel"),
                    ),
                    cx,
                    |this, _window, cx| this.toggle_git_panel(cx),
                )),
                "random-note" => Some(self.tab_press(
                    theme,
                    "ribbon-random",
                    item(
                        "ribbon-random",
                        glyph::Shuffle,
                        false,
                        crate::i18n::t(locale, "ribbon.random").to_string(),
                        Some("random-note"),
                    ),
                    cx,
                    |this, _window, cx| this.open_random_note(cx),
                )),
                "reports" => Some(self.tab_press(
                    theme,
                    "ribbon-reports",
                    item(
                        "ribbon-reports",
                        glyph::ClipboardList,
                        left_visible && self.left_view == LeftView::Reports,
                        crate::i18n::t(locale, "ribbon.reports").to_string(),
                        Some("show-reports"),
                    ),
                    cx,
                    |this, _window, cx| {
                        if this.left_open && this.left_view == LeftView::Reports {
                            this.left_open = false;
                        } else {
                            this.show_in_left(LeftView::Reports, cx);
                        }
                        this.persist_state(cx);
                        cx.notify();
                    },
                )),
                "ai" => Some(self.tab_press(
                    theme,
                    "ribbon-ai",
                    item(
                        "ribbon-ai",
                        glyph::Sparkles,
                        left_visible && self.left_view == LeftView::Ai,
                        crate::i18n::t(locale, "ribbon.ai").to_string(),
                        Some("show-ai-panel"),
                    ),
                    cx,
                    |this, _window, cx| {
                        if this.left_open && this.left_view == LeftView::Ai {
                            this.left_open = false;
                        } else {
                            this.show_in_left(LeftView::Ai, cx);
                        }
                        this.persist_state(cx);
                        cx.notify();
                    },
                )),
                "vault-statistics" => Some(self.tab_press(
                    theme,
                    "ribbon-vault-stats",
                    item(
                        "ribbon-vault-stats",
                        glyph::ChartColumn,
                        self.stats_tab_active()
                            || self.split.as_ref().is_some_and(|split| {
                                split.other.active() == Some(&self.stats_tab_id)
                            }),
                        "Vault statistics".to_string(),
                        Some("show-vault-statistics"),
                    ),
                    cx,
                    |this, _window, cx| this.open_stats_tab(cx),
                )),
                "flashcards" => Some(self.tab_press(
                    theme,
                    "ribbon-flashcards",
                    item(
                        "ribbon-flashcards",
                        glyph::Layers,
                        self.feat_tab_active(super::study_features::FeatTab::Flashcards),
                        "Flashcards".to_string(),
                        Some("open-flashcards"),
                    ),
                    cx,
                    |this, _window, cx| {
                        this.open_feat_tab(super::study_features::FeatTab::Flashcards, cx)
                    },
                )),
                "study-mode" => Some(self.tab_press(
                    theme,
                    "ribbon-study",
                    item(
                        "ribbon-study",
                        glyph::BookOpen,
                        self.feat_tab_active(super::study_features::FeatTab::Study),
                        "Study mode".to_string(),
                        Some("open-study-mode"),
                    ),
                    cx,
                    |this, _window, cx| {
                        this.open_feat_tab(super::study_features::FeatTab::Study, cx)
                    },
                )),
                "workspaces" => Some(self.tab_press(
                    theme,
                    "ribbon-workspaces",
                    item(
                        "ribbon-workspaces",
                        glyph::LayoutGrid,
                        self.workspace_switcher_open,
                        crate::i18n::t(locale, "ribbon.workspaces").to_string(),
                        Some("manage-workspaces"),
                    ),
                    cx,
                    |this, _window, cx| this.open_workspace_switcher(cx),
                )),
                _ => None,
            };
            let Some(button) = button else { continue };
            let at = order.iter().position(|kept| kept == id).unwrap_or(0);
            let order_len = order.len();
            let button = button
                .on_secondary_press(cx.listener(
                    move |this, position: &Point<gpui::Pixels>, window, cx| {
                        let items = vec![
                            menu::Item::action("Hide plugin (turn off)"),
                            menu::Item::Separator,
                            menu::Item::action("Move up").disabled(at == 0),
                            menu::Item::action("Move down").disabled(at + 1 >= order_len),
                            menu::Item::Separator,
                            menu::Item::action("Plugin settings\u{2026}"),
                        ];
                        this.ribbon_menu.open(
                            id,
                            Place::At(*position),
                            items,
                            move |this, path, _window, cx| match path {
                                [0] => this.toggle_core_plugin(id, cx),
                                [2] => this.move_core_plugin(id, -1, cx),
                                [3] => this.move_core_plugin(id, 1, cx),
                                [5] => {
                                    this.settings.open = true;
                                    this.open_core_plugin_page(id, cx);
                                }
                                _ => {}
                            },
                            window,
                            cx,
                        );
                    },
                ))
                .children(self.ribbon_menu.render_for(
                    &id,
                    SharedString::from(format!("ribbon-menu-{id}")),
                    |this: &mut NotesApp| &mut this.ribbon_menu,
                    window,
                    cx,
                ));
            movable = movable.child(self.ribbon_plugin_drag.handle(id, button));
        }
        let drop_handle = cx.entity().downgrade();
        let region = self
            .ribbon_plugin_drag
            .region("ribbon-plugin-region", (), gpui::Axis::Vertical, movable)
            .feedback(ui::drag::Feedback::Indicator)
            .axis_locked()
            .track_scroll(self.ribbon_scroll.clone())
            .w_full()
            .on_drop(
                move |drop: &ui::drag::Drop<(), &'static str>, _window, cx| {
                    let drop = drop.clone();
                    drop_handle
                        .update(cx, |this, cx| this.drop_core_plugin(&drop, cx))
                        .ok();
                },
            );
        let mut rail = shell::rail()
            .w_full()
            .gap(px(gap))
            .pt(px(theme::layout::space_8()))
            .pb(px(theme::layout::space_4()))
            .child(region);

        // Commander: commands pinned to the ribbon in
        // Settings → Hotkeys, set off by a hairline so pinned
        // commands never read as built-in ribbon buttons.
        if !self.commander.ribbon.is_empty() {
            rail = rail.child(
                gpui::div()
                    .flex_none()
                    .w(px(theme::layout::WIDTH_18))
                    .h(px(theme::layout::HEIGHT_1))
                    .my(px(theme::layout::space_3()))
                    .bg(theme.border_faint),
            );
        }
        for pinned in &self.commander.ribbon {
            if self.disabled_core_plugin_for(pinned).is_some() {
                continue;
            }
            if let Some(command) = crate::commands::command(pinned) {
                let id = command.id;
                rail = rail.child(
                    self.tab_press(
                        theme,
                        &format!("ribbon-pinned-{id}"),
                        shell::icon(
                            theme,
                            painter,
                            SharedString::from(format!("ribbon-pinned-{id}")),
                            command.icon,
                            false,
                        )
                        .id(SharedString::from(format!("ribbon-pinned-{id}")))
                        .w(px(theme::layout::WIDTH_34))
                        .h(px(item_h))
                        .tooltip({
                            let chord =
                                crate::commands::effective_chord(command, &self.hotkey_overrides)
                                    .map(|chord| chord.display());
                            move |window, cx| match &chord {
                                Some(chord) => Tooltip::with_keystroke(
                                    command.title,
                                    chord.clone(),
                                    window,
                                    cx,
                                ),
                                None => Tooltip::text(command.title, window, cx),
                            }
                        }),
                        cx,
                        move |this, window, cx| this.run_command(id, window, cx),
                    ),
                );
            }
        }
        // Plugin ribbon items (host-rendered; click runs the
        // plugin's command through the same dispatch as the palette).
        for ribbon_item in self.plugins.ribbon_items() {
            let full_id = format!("plugin:{}:{}", ribbon_item.plugin_id, ribbon_item.command);
            let element_id = SharedString::from(format!(
                "ribbon-plugin-{}-{}",
                ribbon_item.plugin_id, ribbon_item.id
            ));
            let title = SharedString::from(ribbon_item.title.clone());
            let plugin_key = element_id.clone();
            rail = rail.child(
                self.tab_press(
                    theme,
                    &plugin_key,
                    shell::icon(
                        theme,
                        painter,
                        element_id.clone(),
                        plugin_icon(&ribbon_item.icon),
                        false,
                    )
                    .id(element_id)
                    .w(px(theme::layout::WIDTH_34))
                    .h(px(item_h))
                    .tooltip(move |window, cx| Tooltip::text(title.clone(), window, cx)),
                    cx,
                    move |this, window, cx| this.run_command(&full_id, window, cx),
                ),
            );
        }
        // The essential cluster (vaults / settings / help) stays
        // pinned below the separator, always on and not
        // draggable; everything above it scrolls when the window
        // is too short for the whole ribbon.
        let bottom = shell::rail()
            .w_full()
            .flex_none()
            .gap(px(gap))
            .pt(px(theme::layout::space_4()))
            .pb(px(theme::layout::space_8()))
            .border_t_1()
            .border_color(theme.border_faint)
            .child(self.tab_press(
                theme,
                "ribbon-vaults",
                item(
                    "ribbon-vaults",
                    glyph::Vault,
                    false,
                    crate::i18n::t(locale, "ribbon.vaults").to_string(),
                    Some("switch-vault"),
                ),
                cx,
                |this, _window, cx| this.open_vault_switcher(cx),
            ))
            .child(self.tab_press(
                theme,
                "ribbon-settings",
                item(
                    "ribbon-settings",
                    glyph::Settings,
                    false,
                    crate::i18n::t(locale, "ribbon.settings").to_string(),
                    Some("open-settings"),
                ),
                cx,
                |this, _window, cx| this.open_settings(cx),
            ))
            .child(self.tab_press(
                theme,
                "ribbon-help",
                item(
                    "ribbon-help",
                    glyph::CircleQuestionMark,
                    false,
                    crate::i18n::t(locale, "ribbon.help").to_string(),
                    Some("open-help"),
                ),
                cx,
                |this, _window, cx| this.open_help(cx),
            ));
        shell::rail()
            .w(px(RIBBON_WIDTH))
            .flex_none()
            .h_full()
            .bg(theme.sidebar_bg())
            .child(
                scroll::pane("ribbon-scroll", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .track_scroll(&self.ribbon_scroll)
                    .child(rail),
            )
            .child(bottom)
            .into_any_element()
    }

    pub(super) fn workspace(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (effective_left, effective_right) = self.effective_sidebars(window);
        let (content_left, content_right) = self.sidebar_content_widths(window);
        // Keep the docking ghost's title map fresh (see `dock`).
        {
            let mut titles = self.tab_titles.borrow_mut();
            titles.clear();
            for note in self.all_tab_notes() {
                if let (Some(id), Some(note)) = (self.note_id(note), self.notes.get(note)) {
                    titles.insert(id, note.title.clone());
                }
            }
            titles.insert(self.stats_tab_id, "Vault statistics".to_string());
            titles.insert(self.feat.flashcards_tab_id, "Flashcards".to_string());
            titles.insert(self.feat.study_tab_id, "Study mode".to_string());
            for (id, _) in &self.todo_tabs {
                titles.insert(*id, self.todo_tab_title(*id));
            }
        }
        // Drag-a-tab-between-panes: the editor area is a docking
        // surface; each pane inside it is a drop target (see
        // `editor_area` / `pane_area`). A drop the handler rejects
        // (same pane, single tab to an edge, a non-note pane in
        // front) returns the tab home.
        let editor = self
            .dock
            .surface(
                "editor-dock",
                gpui::div()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .child(self.editor_area(theme, window, cx)),
            )
            .on_drop({
                let handle = cx.entity().downgrade();
                move |drop, _window, cx| {
                    handle
                        .update(cx, |this, cx| this.drop_tab(drop, cx))
                        .ok()
                        .flatten()
                }
            });
        stack::row()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(theme::layout::space_0()))
            .on_drag_move::<LeftDrag>(cx.listener(
                |this, event: &DragMoveEvent<LeftDrag>, _, cx| {
                    let pointer = f32::from(event.event.position.x - event.bounds.origin.x);
                    this.left_width = pointer.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                    // Dragging wins over any slide still in flight.
                    this.left_anim.borrow_mut().snap(true);
                    this.persist_state(cx);
                    cx.notify();
                },
            ))
            .on_drag_move::<RightDrag>(cx.listener(
                |this, event: &DragMoveEvent<RightDrag>, _, cx| {
                    let right = event.bounds.origin.x + event.bounds.size.width;
                    let pointer = f32::from(right - event.event.position.x);
                    this.right_width = pointer.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                    this.right_anim.borrow_mut().snap(true);
                    this.persist_state(cx);
                    cx.notify();
                },
            ))
            .when_some(effective_left, |row, width| {
                // Animated outer width clips the settled-width
                // content: the panel slides, its text never reflows.
                let content = content_left.unwrap_or(width).max(width);
                row.child(
                    gpui::div()
                        .flex_none()
                        .w(px(width))
                        .h_full()
                        .overflow_hidden()
                        .child(self.file_explorer(theme, window, cx, content)),
                )
                .child(
                    theme
                        .split_handle(gpui::Axis::Horizontal, SplitStyle::Line { dragging: false })
                        .id("left-divider")
                        .on_drag(LeftDrag, |_, _, _, cx| cx.new(|_| gpui::Empty)),
                )
            })
            .child(
                gpui::div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .child(editor),
            )
            .when_some(effective_right, |row, width| {
                row.child(
                    theme
                        .split_handle(gpui::Axis::Horizontal, SplitStyle::Line { dragging: false })
                        .id("right-divider")
                        .on_drag(RightDrag, |_, _, _, cx| cx.new(|_| gpui::Empty)),
                )
                .child({
                    // Right-anchored clip: content stays put against
                    // the window edge while the panel edge slides.
                    let content = content_right.unwrap_or(width).max(width);
                    gpui::div()
                        .flex_none()
                        .w(px(width))
                        .h_full()
                        .overflow_hidden()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .child(self.inspector(theme, cx, content))
                })
            })
            .into_any_element()
    }

    pub(super) fn file_explorer(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
        width: f32,
    ) -> AnyElement {
        let painter = self.painter;
        // Header squeeze: seven 32px controls need ~250px. As the
        // sidebar narrows, the least essential (open vault, new
        // canvas, then sort — all in the palette/ribbon) step aside
        // instead of clipping the close button off the pane.
        let roomy = width >= 262.0;
        let mut header = shell::bar()
            .overflow_hidden()
            .h(px(theme::layout::HEIGHT_38))
            .gap(px(theme::layout::space_2()))
            .px(px(theme::layout::space_10()));
        if roomy {
            header = header.child(
                self.tab_press(
                    theme,
                    "sidebar-open-vault",
                    shell::icon(
                        theme,
                        painter,
                        "sidebar-open-vault",
                        glyph::FolderOpen,
                        false,
                    )
                    .id("sidebar-open-vault")
                    .tooltip(shell::command_tip(
                        "Open vault",
                        "open-vault",
                        &self.hotkey_overrides,
                    )),
                    cx,
                    |this, window, cx| this.open_vault_picker(window, cx),
                ),
            );
        }
        header = header.child(
            self.tab_press(
                theme,
                "sidebar-new-note",
                shell::icon(theme, painter, "sidebar-new-note", glyph::SquarePen, false)
                    .id("sidebar-new-note")
                    .tooltip(shell::command_tip(
                        "New note",
                        "new-note",
                        &self.hotkey_overrides,
                    )),
                cx,
                |this, _window, cx| this.add_note(cx),
            ),
        );
        if roomy {
            header = header.child(
                self.tab_press(
                    theme,
                    "sidebar-new-canvas",
                    shell::icon(
                        theme,
                        painter,
                        "sidebar-new-canvas",
                        glyph::SquareDashed,
                        false,
                    )
                    .id("sidebar-new-canvas")
                    .tooltip(shell::command_tip(
                        "New canvas",
                        "new-canvas",
                        &self.hotkey_overrides,
                    )),
                    cx,
                    |this, _window, cx| this.create_canvas(cx),
                ),
            );
        }
        header = header
            .child(
                self.tab_press(
                    theme,
                    "sidebar-new-folder",
                    shell::icon(
                        theme,
                        painter,
                        "sidebar-new-folder",
                        glyph::FolderPlus,
                        false,
                    )
                    .id("sidebar-new-folder")
                    .tooltip(shell::command_tip(
                        "New folder",
                        "new-folder",
                        &self.hotkey_overrides,
                    )),
                    cx,
                    |this, _window, cx| this.add_folder(cx),
                ),
            )
            .child(
                self.tab_press(
                    theme,
                    "sidebar-sort",
                    shell::icon(
                        theme,
                        painter,
                        "sidebar-sort",
                        glyph::ArrowUpNarrowWide,
                        self.explorer_sort != crate::explorer_ops::SortMode::NameAsc,
                    )
                    .id("sidebar-sort")
                    .tooltip({
                        let label = self.explorer_sort.label();
                        move |window, cx| Tooltip::text(label, window, cx)
                    }),
                    cx,
                    |this, _window, cx| this.cycle_explorer_sort(cx),
                ),
            )
            .child(
                self.tab_press(
                    theme,
                    "sidebar-collapse",
                    shell::icon(
                        theme,
                        painter,
                        "sidebar-collapse",
                        glyph::ChevronsDownUp,
                        false,
                    )
                    .id("sidebar-collapse")
                    .tooltip(|window, cx| Tooltip::text("Collapse all folders", window, cx)),
                    cx,
                    |this, _window, cx| {
                        this.expanded.clear();
                        this.persist_state(cx);
                        cx.notify();
                    },
                ),
            )
            .child(shell::spacer())
            .child(
                self.tab_press(
                    theme,
                    "sidebar-close",
                    shell::icon(theme, painter, "sidebar-close", glyph::X, false)
                        .id("sidebar-close")
                        .flex_none()
                        .tooltip(shell::command_tip(
                            "Close sidebar",
                            "toggle-left-sidebar",
                            &self.hotkey_overrides,
                        )),
                    cx,
                    |this, _window, cx| {
                        this.left_open = false;
                        this.persist_state(cx);
                        cx.notify();
                    },
                ),
            );

        let body = match self.left_view {
            LeftView::Files => match self.explorer_mode {
                crate::explorer_ops::ExplorerMode::Tree => self.files_tree(theme, window, cx),
                crate::explorer_ops::ExplorerMode::Navigator => self.navigator_panel(theme, cx),
            },
            LeftView::Search => self.search_panel(theme, cx),
            LeftView::Bookmarks => self.bookmarks_panel(theme, window, cx),
            LeftView::Tags => self.tags_panel(theme, cx),
            LeftView::Calendar => crate::calendar_view::render(self, theme, cx),
            LeftView::Git => self.render_git_panel(theme, cx),
            LeftView::Reports => self.reports_panel(theme, cx),
            LeftView::Ai => self.ai_panel(theme, cx),
        };

        shell::side_pane(theme)
            .w(px(width))
            .flex_none()
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// The explorer's empty states, distinguished: no vault open,
    /// an empty vault, and (in `files_tree`) everything hidden by
    /// settings. Each says what happened and offers the next step,
    /// instead of one hint for all three.
    pub(super) fn explorer_empty_state(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.vault_path.is_none() {
            return Some(
                stack::column()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .child(theme.empty_state(
                        glyph::FolderOpen,
                        "No vault open",
                        "Open a folder to browse your Markdown files.",
                    ))
                    .child(
                        theme
                            .button("Open vault", ButtonStyle::Prominent, None)
                            .id("explorer-empty-open-vault")
                            .tooltip(shell::command_tip(
                                "Open vault",
                                "open-vault",
                                &self.hotkey_overrides,
                            ))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_vault_picker(window, cx)
                            })),
                    )
                    .into_any_element(),
            );
        }
        if self.notes.is_empty() && self.attachments.is_empty() && self.folders.is_empty() {
            return Some(
                stack::column()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .child(theme.empty_state(
                        glyph::FileText,
                        "This vault is empty",
                        "Create your first note to get started.",
                    ))
                    .child(
                        theme
                            .button("New note", ButtonStyle::Prominent, None)
                            .id("explorer-empty-new-note")
                            .tooltip(shell::command_tip(
                                "New note",
                                "new-note",
                                &self.hotkey_overrides,
                            ))
                            .on_click(cx.listener(|this, _, _, cx| this.add_note(cx))),
                    )
                    .into_any_element(),
            );
        }
        None
    }

    /// Navigator explorer mode: folder tree above, the selected
    /// folder's notes with previews below (Notebook Navigator
    /// parity). Folder expansion shares the tree's `expanded` set;
    /// selection is view state, the mode persists per vault.
    pub(super) fn navigator_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if let Some(empty) = self.explorer_empty_state(theme, cx) {
            return empty;
        }
        // A selection from a previous vault (or a deleted folder)
        // falls back to the root rather than painting nothing.
        let selected = self
            .navigator_folder
            .filter(|folder| *folder < self.folders.len());
        // Direct-note counts per folder (root keyed by None).
        let mut counts: HashMap<Option<usize>, usize> = HashMap::new();
        for note in &self.notes {
            *counts.entry(note.folder).or_default() += 1;
        }
        // Flatten visible folders (respecting expansion), name order.
        fn flatten(
            folders: &[Folder],
            expanded: &HashSet<usize>,
            parent: Option<usize>,
            depth: usize,
            out: &mut Vec<(usize, usize, bool)>,
        ) {
            let mut children: Vec<usize> = folders
                .iter()
                .enumerate()
                .filter(|(_, folder)| folder.parent == parent)
                .map(|(index, _)| index)
                .collect();
            children.sort_by(|a, b| {
                folders[*a]
                    .name
                    .to_lowercase()
                    .cmp(&folders[*b].name.to_lowercase())
            });
            for child in children {
                let has_children = folders.iter().any(|folder| folder.parent == Some(child));
                out.push((child, depth, has_children));
                if has_children && expanded.contains(&child) {
                    flatten(folders, expanded, Some(child), depth + 1, out);
                }
            }
        }
        let mut folder_rows: Vec<(usize, usize, bool)> = Vec::new();
        flatten(&self.folders, &self.expanded, None, 0, &mut folder_rows);

        let folder_row = |id: String,
                          label: String,
                          count: usize,
                          depth: usize,
                          is_selected: bool,
                          chevron: Option<bool>,
                          folder: Option<usize>,
                          cx: &mut Context<Self>| {
            let tip = label.clone();
            stack::row()
                .id(SharedString::from(id))
                .items_center()
                .gap(px(theme::layout::space_4()))
                .h(px(shell::TREE_ROW))
                .pl(px(6.0 + depth.min(6) as f32 * 12.0))
                .pr(px(theme::layout::space_8()))
                .rounded(px(theme::corner::radius(6.0)))
                .cursor_pointer()
                .when(is_selected, |row| row.bg(theme.element_hover))
                .hover(|style| style.bg(theme.element_hover))
                .tooltip(move |window, cx| {
                    Tooltip::text(format!("{tip} — {count} notes"), window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.navigator_folder = folder;
                    cx.notify();
                }))
                .child(match chevron {
                    Some(expanded) => gpui::div()
                        .id(SharedString::from(format!(
                            "navigator-chevron-{}",
                            folder.unwrap_or(usize::MAX)
                        )))
                        .flex_none()
                        .w(px(theme::layout::WIDTH_16))
                        .flex()
                        .items_center()
                        .justify_center()
                        .tooltip(move |window, cx| {
                            Tooltip::text(
                                if expanded {
                                    "Collapse folder"
                                } else {
                                    "Expand folder"
                                },
                                window,
                                cx,
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(folder) = folder {
                                if !this.expanded.remove(&folder) {
                                    this.expanded.insert(folder);
                                }
                                this.persist_state(cx);
                                cx.notify();
                            }
                        }))
                        .child(
                            theme
                                .icon(if expanded {
                                    glyph::ChevronDown
                                } else {
                                    glyph::ChevronRight
                                })
                                .size(crate::ui_tokens::icon_12())
                                .text_color(theme.text_muted),
                        )
                        .into_any_element(),
                    None => gpui::div()
                        .flex_none()
                        .w(px(theme::layout::WIDTH_16))
                        .into_any_element(),
                })
                .child(
                    theme
                        .icon(if folder.is_none() {
                            glyph::Vault
                        } else if chevron == Some(true) {
                            glyph::FolderOpen
                        } else {
                            glyph::FolderClosed
                        })
                        .size(crate::ui_tokens::icon_14())
                        .text_color(if is_selected {
                            theme.accent
                        } else {
                            theme.text_muted
                        }),
                )
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(if is_selected {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .child(label),
                )
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    count.to_string(),
                ))
        };

        let mut folders_column = stack::column()
            .gap(px(theme::layout::space_1()))
            .p(px(theme::layout::space_6()))
            .child(folder_row(
                "navigator-root".to_string(),
                self.vault_name.clone(),
                counts.get(&None).copied().unwrap_or(0),
                0,
                selected.is_none(),
                None,
                None,
                cx,
            ));
        for (folder, depth, has_children) in folder_rows.into_iter().take(500) {
            folders_column = folders_column.child(folder_row(
                format!("navigator-folder-{folder}"),
                self.folders[folder].name.clone(),
                counts.get(&Some(folder)).copied().unwrap_or(0),
                depth + 1,
                selected == Some(folder),
                has_children.then(|| self.expanded.contains(&folder)),
                Some(folder),
                cx,
            ));
        }

        // The selected folder's notes, with previews. Preview text
        // comes from the live buffer or the vault index — never a
        // disk read in paint.
        let mut note_ids: Vec<usize> = self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| note.folder == selected)
            .map(|(index, _)| index)
            .collect();
        note_ids.sort_by(|a, b| {
            let order = self.notes[*a]
                .title
                .to_lowercase()
                .cmp(&self.notes[*b].title.to_lowercase());
            match self.explorer_sort {
                crate::explorer_ops::SortMode::NameDesc => order.reverse(),
                crate::explorer_ops::SortMode::NameAsc | crate::explorer_ops::SortMode::Manual => {
                    order
                }
            }
        });
        let total_notes = note_ids.len();
        let active = self.active_note();
        let mut notes_column = stack::column()
            .gap(px(theme::layout::space_2()))
            .p(px(theme::layout::space_6()));
        if note_ids.is_empty() {
            notes_column = notes_column.child(theme.empty_state(
                glyph::FileText,
                "No notes here",
                "This folder has no notes directly in it. Pick another folder, or create a note.",
            ));
        }
        for note in note_ids.into_iter().take(200) {
            let title = self.notes[note].title.clone();
            let body: &str = if !self.notes[note].source.is_empty() {
                &self.notes[note].source
            } else if let Some(entry) = self.notes[note]
                .path
                .as_deref()
                .and_then(|path| self.index.get(path))
            {
                &entry.body
            } else {
                ""
            };
            let preview = crate::explorer_ops::note_preview(body);
            let is_active = active == Some(note);
            notes_column = notes_column.child(
                stack::column()
                    .id(("navigator-note", note))
                    .gap(px(theme::layout::space_2()))
                    .px(px(theme::layout::space_8()))
                    .py(px(theme::layout::space_6()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .cursor_pointer()
                    .when(is_active, |row| row.bg(theme.element_hover))
                    .hover(|style| style.bg(theme.element_hover))
                    .tooltip({
                        let tip = title.clone();
                        move |window, cx| Tooltip::text(tip.clone(), window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.show(note, cx)))
                    .child(
                        gpui::div()
                            .truncate()
                            .text_color(if is_active { theme.accent } else { theme.text })
                            .when(is_active, |label| {
                                label.font_weight(gpui::FontWeight::SEMIBOLD)
                            })
                            .child(title),
                    )
                    .when(!preview.is_empty(), |row| {
                        row.child(
                            gpui::div()
                                .truncate()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text_muted)
                                .child(preview),
                        )
                    }),
            );
        }
        if total_notes > 200 {
            notes_column = notes_column.child(shell::hint(
                theme,
                format!("Showing 200 of {total_notes} notes in this folder."),
            ));
        }

        stack::column()
            .flex_1()
            .min_h_0()
            .child(
                scroll::pane("bezel-navigator-folders", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(folders_column),
            )
            .child(
                gpui::div()
                    .flex_none()
                    .h(px(theme::layout::HEIGHT_1))
                    .bg(theme.border_faint),
            )
            .child(
                scroll::pane("bezel-navigator-notes", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(notes_column),
            )
            .into_any_element()
    }

    pub(super) fn files_tree(
        &self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(empty) = self.explorer_empty_state(theme, cx) {
            return empty;
        }
        let rows = self.tree_rows();
        // Titles more than one note answers to (a dragged link to
        // one of those carries its folder, like the `[[` menu's
        // insert) and folders that have a folder note. Cached by
        // tree fingerprint — see EXPLORER_SETS.
        let fingerprint = self.tree_fingerprint();
        let cached = EXPLORER_SETS.with(|cache| {
            cache
                .borrow()
                .as_ref()
                .filter(|(key, _, _)| *key == fingerprint)
                .map(|(_, shared, folders)| (shared.clone(), folders.clone()))
        });
        let (shared_titles, folder_note_folders) = match cached {
            Some(sets) => sets,
            None => {
                let mut seen: HashSet<String> = HashSet::new();
                let mut shared: HashSet<String> = HashSet::new();
                let mut folder_notes: HashSet<usize> = HashSet::new();
                for note in &self.notes {
                    let title = note.title.to_lowercase();
                    if !seen.insert(title.clone()) {
                        shared.insert(title.clone());
                    }
                    if let Some(folder) = note.folder
                        && let Some(entry) = self.folders.get(folder)
                        && (title == entry.name.to_lowercase()
                            || title == "index"
                            || title == "_index")
                    {
                        folder_notes.insert(folder);
                    }
                }
                let sets = (std::rc::Rc::new(shared), std::rc::Rc::new(folder_notes));
                EXPLORER_SETS.with(|cache| {
                    *cache.borrow_mut() = Some((fingerprint, sets.0.clone(), sets.1.clone()));
                });
                sets
            }
        };
        // Drag sources for a multi-selection drag, resolved once per
        // paint instead of stat-ing every selected path per row.
        let selection_sources: std::rc::Rc<Vec<PathBuf>> =
            std::rc::Rc::new(if self.explorer_selected.len() > 1 {
                self.selected_paths()
            } else {
                Vec::new()
            });
        // Markdown a multi-selection drag inserts into the editor,
        // built once per paint for the same reason.
        let selection_markdown: std::rc::Rc<String> = std::rc::Rc::new({
            let mut parts: Vec<String> = Vec::new();
            if selection_sources.len() > 1 {
                for note in &self.notes {
                    if note
                        .path
                        .as_ref()
                        .is_some_and(|path| selection_sources.contains(path))
                    {
                        parts.push(crate::explorer_drag::note_markdown(
                            &note.title,
                            None,
                            self.settings.use_wikilinks,
                        ));
                    }
                }
                for attachment in &self.attachments {
                    if selection_sources.contains(&attachment.path) {
                        parts.push(crate::explorer_drag::attachment_markdown(
                            &attachment.name,
                            attachment.kind,
                            self.settings.use_wikilinks,
                        ));
                    }
                }
            }
            parts.join("\n")
        });
        let view = cx.entity().downgrade();
        let row_height = px(shell::TREE_ROW);
        let list = ui::list::virtual_list(
            "bezel-file-tree",
            rows.len(),
            row_height,
            &self.file_list_scroll,
            {
                move |range, window, cx| {
                    let Some(view) = view.upgrade() else {
                        return Vec::new();
                    };
                    view.update(cx, |this, cx| {
                        let rows = this.tree_rows();
                        let focused = this.tree_focus.is_focused(window);
                        let active = this.active_note();
                        let theme = Theme::of(cx).clone();
                        range
                            .filter_map(|index| {
                                let entry = rows.get(index)?.clone();
                                let entry_key = this.entry_key(entry.kind);
                                let multi_selected = this.explorer_selected.contains(&entry_key);
                                let has_folder_note = match entry.kind {
                                    TreeKind::Folder(folder) => {
                                        folder_note_folders.contains(&folder)
                                    }
                                    TreeKind::Note(_) | TreeKind::Attachment(_) => false,
                                };
                                let selected = multi_selected
                                    || match entry.kind {
                                        TreeKind::Note(note) => {
                                            active == Some(note)
                                                && this.attachment_preview.is_none()
                                        }
                                        TreeKind::Attachment(index) => {
                                            this.attachments.get(index).is_some_and(|a| {
                                                this.attachment_preview.as_ref() == Some(&a.path)
                                                    || this
                                                        .canvas_pane
                                                        .as_ref()
                                                        .is_some_and(|pane| pane.path == a.path)
                                                    || this
                                                        .base_pane
                                                        .as_ref()
                                                        .is_some_and(|pane| pane.path == a.path)
                                                    || this
                                                        .todo_pane
                                                        .as_ref()
                                                        .is_some_and(|pane| pane.path == a.path)
                                            })
                                        }
                                        TreeKind::Folder(_) => false,
                                    };
                                let dirty = match entry.kind {
                                    TreeKind::Note(note) => this.dirty.contains(&note),
                                    TreeKind::Attachment(index) => {
                                        this.attachments.get(index).is_some_and(|a| {
                                            this.canvas_pane.as_ref().is_some_and(|pane| {
                                                pane.path == a.path && pane.dirty
                                            })
                                        })
                                    }
                                    TreeKind::Folder(_) => false,
                                };
                                let flagged = match entry.kind {
                                    TreeKind::Note(note) => {
                                        this.conflicts.contains(&note)
                                            || this.missing.contains(&note)
                                    }
                                    TreeKind::Folder(_) | TreeKind::Attachment(_) => false,
                                };
                                let bookmarked = match entry.kind {
                                    TreeKind::Note(note) => this
                                        .note_id(note)
                                        .is_some_and(|id| this.bookmarked.contains(&id)),
                                    TreeKind::Folder(folder) => this
                                        .folders
                                        .get(folder)
                                        .and_then(|f| f.path.as_ref())
                                        .is_some_and(|path| {
                                            this.bookmarks
                                                .contains_folder(&this.bookmark_rel_path(path))
                                        }),
                                    TreeKind::Attachment(index) => {
                                        this.attachments.get(index).is_some_and(|a| {
                                            this.bookmarks
                                                .contains_file(&this.bookmark_rel_path(&a.path))
                                        })
                                    }
                                };
                                let id = match entry.kind {
                                    TreeKind::Folder(folder) => ("folder", folder),
                                    TreeKind::Note(note) => ("note", note),
                                    TreeKind::Attachment(index) => ("attachment", index),
                                };
                                let default_icon = match entry.kind {
                                    TreeKind::Folder(folder) => {
                                        if this.expanded.contains(&folder) {
                                            glyph::FolderOpen
                                        } else {
                                            glyph::FolderClosed
                                        }
                                    }
                                    TreeKind::Note(note) => {
                                        if this
                                            .notes
                                            .get(note)
                                            .and_then(|n| n.path.as_deref())
                                            .is_some_and(crate::excalidraw::is_drawing_path)
                                        {
                                            glyph::Pencil
                                        } else {
                                            glyph::FileText
                                        }
                                    }
                                    TreeKind::Attachment(index) => {
                                        use crate::attachments::Kind;
                                        match this.attachments.get(index).map(|a| a.kind) {
                                            Some(Kind::Canvas) => glyph::SquareDashed,
                                            Some(Kind::Base) => glyph::Table,
                                            Some(Kind::Todo) => glyph::ListTodo,
                                            Some(Kind::Image) => glyph::FileImage,
                                            Some(Kind::Pdf) => glyph::FileType,
                                            Some(Kind::Audio) => glyph::FileMusic,
                                            Some(Kind::Video) => glyph::FileVideoCamera,
                                            Some(Kind::Archive) => glyph::FileArchive,
                                            _ => glyph::File,
                                        }
                                    }
                                };
                                // Iconize: a custom Lucide glyph and/or
                                // colour for this path (own or inherited
                                // from a folder) replaces the default.
                                let entry_path: Option<PathBuf> = match entry.kind {
                                    TreeKind::Folder(folder) => {
                                        this.folders.get(folder).and_then(|f| f.path.clone())
                                    }
                                    TreeKind::Note(note) => {
                                        this.notes.get(note).and_then(|n| n.path.clone())
                                    }
                                    TreeKind::Attachment(index) => {
                                        this.attachments.get(index).map(|a| a.path.clone())
                                    }
                                };
                                let custom = this.resolved_icon(entry_path.as_deref());
                                let icon: Icon = match custom.icon.as_deref() {
                                    Some(name) => {
                                        let mut cache = this.icon_cache.borrow_mut();
                                        // Bounded: icon names come from
                                        // vault config, so a hostile or
                                        // huge iconize map must not grow
                                        // this for the process lifetime.
                                        // Clear-all costs one re-resolve.
                                        if cache.len() >= 512 && !cache.contains_key(name) {
                                            cache.clear();
                                        }
                                        cache
                                            .entry(name.to_string())
                                            .or_insert_with(|| Icon::named(name))
                                            .clone()
                                            .unwrap_or_else(|| Icon::glyph(default_icon))
                                    }
                                    None => Icon::glyph(default_icon),
                                };
                                let custom_color =
                                    custom.color.as_deref().and_then(crate::themes::parse_hex);
                                let menu_key = match entry.kind {
                                    TreeKind::Folder(folder) => ExplorerMenu::Folder(folder),
                                    TreeKind::Note(note) => ExplorerMenu::Note(note),
                                    TreeKind::Attachment(index) => ExplorerMenu::Attachment(index),
                                };
                                let git_status = match entry.kind {
                                    TreeKind::Note(note) => this.git_status_for_note(note),
                                    TreeKind::Folder(folder) => this.git_status_for_folder(folder),
                                    TreeKind::Attachment(index) => {
                                        this.git_status_for_attachment(index)
                                    }
                                };
                                let git_color = git_status
                                    .map(|(status, _)| this.git_status_color(&theme, status));
                                let label_color = if let Some(color) = custom_color {
                                    color
                                } else if selected {
                                    theme.text
                                } else if let Some(color) = git_color {
                                    color
                                } else {
                                    theme.text_muted
                                };
                                let icon_color = if let Some(color) = custom_color {
                                    color
                                } else if selected {
                                    theme.text
                                } else if let Some(color) = git_color {
                                    color
                                } else {
                                    theme.text_muted
                                };
                                // Dragging into the editor writes the
                                // link/embed (see `explorer_drag`);
                                // dragging onto a folder moves the
                                // files there, so the payload also
                                // carries the source paths. A row in
                                // the multi-selection drags the whole
                                // selection; folders have no markdown.
                                let in_multi = multi_selected && this.explorer_selected.len() > 1;
                                let drag_sources: Vec<PathBuf> = if in_multi {
                                    selection_sources.as_ref().clone()
                                } else {
                                    entry_path.into_iter().collect()
                                };
                                let drag_markdown: String = if in_multi {
                                    selection_markdown.as_ref().clone()
                                } else {
                                    match entry.kind {
                                        TreeKind::Folder(_) => String::new(),
                                        TreeKind::Note(note) => this
                                            .notes
                                            .get(note)
                                            .map(|note| {
                                                let relative = shared_titles
                                                    .contains(&note.title.to_lowercase())
                                                    .then(|| {
                                                        let vault = this.vault_path.as_deref()?;
                                                        let relative = note
                                                            .path
                                                            .as_deref()?
                                                            .strip_prefix(vault)
                                                            .ok()?
                                                            .with_extension("");
                                                        Some(
                                                            relative
                                                                .components()
                                                                .filter_map(|component| {
                                                                    component.as_os_str().to_str()
                                                                })
                                                                .collect::<Vec<_>>()
                                                                .join("/"),
                                                        )
                                                    })
                                                    .flatten();
                                                crate::explorer_drag::note_markdown(
                                                    &note.title,
                                                    relative.as_deref(),
                                                    this.settings.use_wikilinks,
                                                )
                                            })
                                            .unwrap_or_default(),
                                        TreeKind::Attachment(index) => this
                                            .attachments
                                            .get(index)
                                            .map(|attachment| {
                                                crate::explorer_drag::attachment_markdown(
                                                    &attachment.name,
                                                    attachment.kind,
                                                    this.settings.use_wikilinks,
                                                )
                                            })
                                            .unwrap_or_default(),
                                    }
                                };
                                let drag_label = if in_multi {
                                    format!("{} items", this.explorer_selected.len())
                                } else {
                                    entry.label.clone()
                                };
                                let entry_kind = entry.kind;
                                let drop_hover = theme.element_hover;
                                // Deep or long-named rows truncate; the
                                // tooltip carries the full vault-relative
                                // path so the row stays identifiable.
                                let row_tip: Option<String> = if entry.row.depth >= 4
                                    || entry.label.chars().count() > 28
                                {
                                    match (
                                        this.vault_path.as_deref(),
                                        match entry.kind {
                                            TreeKind::Folder(folder) => this
                                                .folders
                                                .get(folder)
                                                .and_then(|f| f.path.as_deref()),
                                            TreeKind::Note(note) => {
                                                this.notes.get(note).and_then(|n| n.path.as_deref())
                                            }
                                            TreeKind::Attachment(index) => this
                                                .attachments
                                                .get(index)
                                                .map(|a| a.path.as_path()),
                                        },
                                    ) {
                                        (Some(vault), Some(path)) => path
                                            .strip_prefix(vault)
                                            .ok()
                                            .map(|rel| rel.display().to_string()),
                                        _ => Some(entry.label.clone()),
                                    }
                                } else {
                                    None
                                };
                                let row = tree::tree_row(
                                    &theme,
                                    &entry.row,
                                    RowSelection::new(selected, focused),
                                    index == this.tree_cursor,
                                )
                                .id(id)
                                .role(gpui::Role::TreeItem)
                                .aria_label(entry.label.clone())
                                .aria_level(entry.row.depth + 1)
                                .aria_selected(selected || index == this.tree_cursor)
                                .when_some(entry.row.expanded, |row, expanded| {
                                    row.aria_expanded(expanded)
                                })
                                .h(px(shell::TREE_ROW))
                                .gap(px(theme::layout::space_8()))
                                .when_some(row_tip, |row, tip| {
                                    row.tooltip(move |window, cx| {
                                        Tooltip::text(tip.clone(), window, cx)
                                    })
                                })
                                .on_secondary_press(cx.listener(
                                    move |this, position: &Point<gpui::Pixels>, window, cx| {
                                        let items = this.explorer_menu_items(menu_key);
                                        this.explorer_menu.open(
                                            menu_key,
                                            Place::At(*position),
                                            items,
                                            move |this, path, window, cx| {
                                                this.handle_explorer_menu(
                                                    menu_key, path, window, cx,
                                                );
                                            },
                                            window,
                                            cx,
                                        );
                                    },
                                ))
                                .on_click(cx.listener(
                                    move |this, event: &gpui::ClickEvent, window, cx| {
                                        this.tree_click(index, event.modifiers(), window, cx)
                                    },
                                ))
                                .on_drag(
                                    editor::FileDrop::new(drag_markdown).with_sources(drag_sources),
                                    move |_, _, _, cx| {
                                        cx.new(|_| ExplorerGhost(drag_label.clone().into()))
                                    },
                                )
                                .drag_over::<editor::FileDrop>(move |style, _, _, _| {
                                    style.bg(drop_hover)
                                })
                                .on_drop(cx.listener(
                                    move |this, drop: &editor::FileDrop, _, cx| {
                                        cx.stop_propagation();
                                        this.explorer_drop(entry_kind, drop.sources.clone(), cx);
                                    },
                                ))
                                .drag_over::<gpui::ExternalPaths>(move |style, _, _, _| {
                                    style.bg(drop_hover)
                                })
                                .on_drop(cx.listener(
                                    move |this, paths: &gpui::ExternalPaths, _, cx| {
                                        cx.stop_propagation();
                                        this.explorer_drop_external(
                                            entry_kind,
                                            paths.paths().to_vec(),
                                            cx,
                                        );
                                    },
                                ))
                                .child(
                                    theme
                                        .icon(icon)
                                        .size(crate::ui_tokens::icon_14())
                                        .text_color(icon_color),
                                )
                                .child(
                                    match this.file_rename.as_ref().filter(|rename| {
                                        matches!(
                                            (rename.kind, entry.kind),
                                            (
                                                super::file_ops::FileRenameKind::Note(n),
                                                TreeKind::Note(m)
                                            ) if n == m
                                        ) || matches!(
                                            (rename.kind, entry.kind),
                                            (
                                                super::file_ops::FileRenameKind::Folder(f),
                                                TreeKind::Folder(g)
                                            ) if f == g
                                        )
                                    }) {
                                        Some(rename) => gpui::div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(rename.field.clone())
                                            .into_any_element(),
                                        None => gpui::div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_color(label_color)
                                            .child(entry.label.clone())
                                            .into_any_element(),
                                    },
                                )
                                .when(has_folder_note, |row| {
                                    row.child(
                                        theme
                                            .icon(glyph::FileText)
                                            .size(crate::ui_tokens::icon_12())
                                            .text_color(theme.text_faint),
                                    )
                                })
                                .when_some(git_status, |row, (status, staged)| {
                                    // ● staged / ○ worktree-only is
                                    // unexplained glyphs without this.
                                    let explain = Self::git_status_explain(status, staged);
                                    row.child(
                                        gpui::div()
                                            .id(SharedString::from(format!("git-badge-{index}")))
                                            .text_size(crate::ui_tokens::TEXT_CAPTION)
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(git_color.unwrap_or(theme.text_faint))
                                            .tooltip(move |window, cx| {
                                                Tooltip::text(explain.clone(), window, cx)
                                            })
                                            .child(Self::git_status_label(status, staged)),
                                    )
                                })
                                .when(bookmarked, |row| {
                                    row.child(
                                        theme
                                            .icon(glyph::Bookmark)
                                            .size(crate::ui_tokens::icon_12())
                                            .text_color(theme.text_faint),
                                    )
                                })
                                .when(flagged, |row| {
                                    row.child(
                                        gpui::div()
                                            .text_size(crate::ui_tokens::TEXT_LABEL)
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme.warning)
                                            .child("!"),
                                    )
                                })
                                .when(dirty, |row| {
                                    row.child(
                                        theme
                                            .icon(glyph::Circle)
                                            .size(crate::ui_tokens::icon_6())
                                            .text_color(theme.text_faint),
                                    )
                                });
                                let row = row.children(this.explorer_menu.render_for(
                                    &menu_key,
                                    SharedString::from(format!("explorer-menu-{index}")),
                                    |this| &mut this.explorer_menu,
                                    window,
                                    cx,
                                ));
                                Some(row.into_any_element())
                            })
                            .collect::<Vec<_>>()
                    })
                }
            },
        );

        let selected_count = self.explorer_selected.len();
        let vault_root = self.vault_path.clone();
        let vault_root_external = vault_root.clone();
        let mut column =
            stack::column()
                .flex_1()
                .min_h_0()
                .key_context(tree::KEY_CONTEXT)
                .track_focus(&self.tree_focus)
                .on_action(cx.listener(|this, _: &tree::SelectPrevious, _, cx| {
                    this.tree_step(Direction::Up, cx)
                }))
                .on_action(cx.listener(|this, _: &tree::SelectNext, _, cx| {
                    this.tree_step(Direction::Down, cx)
                }))
                .on_action(cx.listener(|this, _: &tree::Collapse, _, cx| {
                    this.tree_step(Direction::Left, cx)
                }))
                .on_action(cx.listener(|this, _: &tree::Expand, _, cx| {
                    this.tree_step(Direction::Right, cx)
                }));
        if selected_count > 1 {
            column = column.child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_8()))
                    .px(px(theme::layout::space_12()))
                    .py(px(theme::layout::space_6()))
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(format!(
                                "{selected_count} selected \u{2014} drag to a folder, right-click for actions"
                            )),
                    )
                    .child(
                        gpui::div()
                            .id("explorer-clear-selection")
                            .px(px(theme::layout::space_8()))
                            .py(px(theme::layout::space_3()))
                            .rounded(px(theme::corner::radius(6.0)))
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.element_hover))
                            .tooltip(|window, cx| {
                                Tooltip::text("Clear selection", window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.explorer_selected.clear();
                                this.explorer_anchor = None;
                                cx.notify();
                            }))
                            .child("Clear"),
                    ),
            );
        }
        if rows.is_empty() {
            // Not an empty vault (that state returned above): every
            // file is hidden by settings. Say so, with the way out.
            column = column
                .child(theme.empty_state(
                    glyph::Search,
                    "Everything is hidden",
                    "Files are hidden by the excluded-files patterns or the unsupported-files setting.",
                ))
                .child(
                    stack::row().justify_center().child(
                        theme
                            .button("Open settings", ButtonStyle::Secondary, None)
                            .id("explorer-hidden-settings")
                            .tooltip(shell::command_tip(
                                "Settings",
                                "open-settings",
                                &self.hotkey_overrides,
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.open = true;
                                this.settings.tab = crate::settings::SettingsTab::General;
                                cx.notify();
                            })),
                    ),
                );
        }
        column
            .child(
                gpui::div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .p(px(theme::layout::space_6()))
                    // Dropping on empty explorer space moves to the
                    // vault root; row drops stop propagation first.
                    .on_drop(cx.listener(move |this, drop: &editor::FileDrop, _, cx| {
                        if let Some(root) = vault_root.clone() {
                            this.move_paths_to_dir(drop.sources.clone(), root, cx);
                        }
                    }))
                    // Files from outside copy into the vault root.
                    .on_drop(
                        cx.listener(move |this, paths: &gpui::ExternalPaths, _, cx| {
                            if let Some(root) = vault_root_external.clone() {
                                this.copy_external_to_dir(paths.paths().to_vec(), root, cx);
                            }
                        }),
                    )
                    .child(list),
            )
            .into_any_element()
    }

    /// Ranked search panel (Ctrl+Shift+F): BM25 results with
    /// highlighted snippets, keyboard cursor (↑/↓, Enter opens),
    /// context/sort toggles persisted in the global state. Query
    /// syntax is Obsidian's — see `search.rs`.
    pub(super) fn search_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let field = stack::row()
            .flex_none()
            .items_center()
            .gap(px(theme::layout::space_4()))
            .px(px(theme::layout::space_10()))
            .pt(px(theme::layout::space_8()))
            .pb(px(theme::layout::space_6()))
            .child(
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .child(self.search.clone()),
            )
            .child(
                shell::icon(theme, self.painter, "search-random", glyph::Shuffle, false)
                    .id("search-random")
                    .tooltip(shell::command_tip(
                        "Open random note from search results",
                        "random-note-from-search",
                        &self.hotkey_overrides,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.open_random_from_search(cx))),
            );

        if self.filter.trim().is_empty() {
            return stack::column()
                .flex_1()
                .min_h_0()
                .child(field)
                .child(shell::hint(
                    theme,
                    "Search titles and text across the vault, PDFs included. \
                     Operators: path: file: tag: line: section: task: task-todo: \
                     task-done: /regex/ -exclude OR \"exact phrase\" [property:value].",
                ))
                .into_any_element();
        }

        let results = self.search_results();
        let (count_label, body): (String, AnyElement) = match results {
            Err(error) => (
                "Invalid query".to_string(),
                shell::hint(theme, error).into_any_element(),
            ),
            Ok(results) if results.is_empty() => (
                "0 results".to_string(),
                theme
                    .empty_state(glyph::Search, "No matches", "Try a different word.")
                    .into_any_element(),
            ),
            Ok(results) => {
                let count = results.len();
                let cursor = self.search_cursor.min(count - 1);
                let show_context = self.settings.search_show_context;
                // Virtualised variable-height list (`ui::list`):
                // rows carry 0-3 snippet lines, so uniform rows
                // would clip or pad. Only on-screen rows paint;
                // the engine's 200-hit cap stays, and is said out
                // loud under the list instead of implying these
                // are all the matches there are.
                let results = std::rc::Rc::new(results);
                self.search_list.sync(
                    results
                        .iter()
                        .map(|(hit, _)| hit.rel_path.clone())
                        .collect(),
                );
                // Keep the keyboard cursor on screen: re-scroll
                // only when the query or cursor actually moved, so
                // a wheel scroll is not yanked back every frame.
                let scroll_key = (self.filter.clone(), cursor);
                if self.search_list_scrolled.borrow().as_ref() != Some(&scroll_key) {
                    self.search_list.scroll_to(cursor);
                    *self.search_list_scrolled.borrow_mut() = Some(scroll_key);
                }
                let view = cx.entity().downgrade();
                let list = self.search_list.render(
                    move |row, _window, cx| {
                        let Some((hit, target)) = results.get(row) else {
                            return gpui::div().into_any_element();
                        };
                        let (hit, target) = (hit.clone(), target.clone());
                        let Some(view) = view.upgrade() else {
                            return gpui::div().into_any_element();
                        };
                        view.update(cx, |this, cx| {
                            let theme = Theme::of(cx).clone();
                            this.search_row(
                                &theme,
                                row,
                                &hit,
                                target,
                                row == cursor,
                                show_context,
                                cx,
                            )
                        })
                    },
                    |_, _, _| {},
                );
                let body = stack::column()
                    .flex_1()
                    .min_h_0()
                    .child(gpui::div().flex_1().min_h_0().child(list))
                    .when(count >= 200, |col| {
                        col.child(shell::hint(
                            theme,
                            "Showing the top 200 matches — refine the search if yours is missing.",
                        ))
                    });
                (
                    format!("{count} result{}", if count == 1 { "" } else { "s" }),
                    body.into_any_element(),
                )
            }
        };

        let header = stack::row()
            .flex_none()
            .items_center()
            .px(px(theme::layout::space_10()))
            .pb(px(theme::layout::space_4()))
            .child(shell::text(
                TextStyle::Caption2,
                theme.text_faint,
                count_label,
            ))
            .child(shell::spacer())
            .child(
                shell::icon(
                    theme,
                    self.painter,
                    "search-bookmark",
                    glyph::Bookmark,
                    false,
                )
                .id("search-bookmark")
                .tooltip(shell::command_tip(
                    "Bookmark this search",
                    "bookmark-search",
                    &self.hotkey_overrides,
                ))
                .on_click(cx.listener(|this, _, _, cx| this.bookmark_current_search(cx))),
            )
            .child(
                shell::icon(
                    theme,
                    self.painter,
                    "search-context-toggle",
                    glyph::FileText,
                    self.settings.search_show_context,
                )
                .id("search-context-toggle")
                .tooltip(|window, cx| Tooltip::text("Show context", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_search_context(cx))),
            )
            .child(
                shell::icon(
                    theme,
                    self.painter,
                    "search-sort-toggle",
                    glyph::ArrowUpNarrowWide,
                    self.settings.search_sort_title,
                )
                .id("search-sort-toggle")
                .tooltip(|window, cx| Tooltip::text("Sort by title (off: relevance)", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_search_sort(cx))),
            );

        stack::column()
            .flex_1()
            .min_h_0()
            .child(field)
            .child(header)
            .child(
                gpui::div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .px(px(theme::layout::space_6()))
                    .pb(px(theme::layout::space_6()))
                    .child(body)
                    .children(self.ocr_search_section(theme, cx)),
            )
            .into_any_element()
    }

    /// One search result row (variable-list item): title, folder /
    /// match-count meta, and snippet lines when context is on.
    #[allow(clippy::too_many_arguments)]
    fn search_row(
        &self,
        theme: &Theme,
        row: usize,
        hit: &crate::search::Hit,
        target: SearchTarget,
        cursor: bool,
        show_context: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let folder = hit
            .rel_path
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_string())
            .unwrap_or_else(|| "Vault root".into());
        let meta = match hit.match_count {
            0 => folder,
            1 => format!("{folder} · 1 match"),
            count => format!("{folder} · {count} matches"),
        };
        let mut item = shell::item(theme, ("result", row))
            .flex_col()
            .items_start()
            .gap(px(theme::layout::space_2()))
            .px(px(theme::layout::space_8()))
            .py(px(theme::layout::space_6()))
            .mb(px(theme::layout::space_1()))
            .when(cursor, |item| item.bg(theme.element_hover))
            .child(
                stack::row()
                    .gap(px(theme::layout::space_6()))
                    .items_center()
                    .min_w_0()
                    .child(
                        theme
                            .icon(match hit.kind {
                                crate::search::DocKind::Pdf => glyph::FileText,
                                crate::search::DocKind::Note => glyph::File,
                            })
                            .size(crate::ui_tokens::icon_13())
                            .flex_none()
                            .text_color(theme.text_faint),
                    )
                    .child(highlighted_text(
                        theme,
                        &hit.title,
                        &hit.title_ranges,
                        TextStyle::Callout,
                        theme.text,
                    )),
            )
            .child(shell::text(TextStyle::Caption2, theme.text_faint, meta));
        if show_context {
            for snippet in &hit.snippets {
                item = item.child(
                    gpui::div()
                        .w_full()
                        .pl(px(theme::layout::space_19()))
                        .child(highlighted_text(
                            theme,
                            &snippet.text,
                            &snippet.ranges,
                            TextStyle::Caption,
                            theme.text_muted,
                        )),
                );
            }
        }
        item.on_click(
            cx.listener(move |this, _, _, cx| this.open_search_target(target.clone(), cx)),
        )
        .into_any_element()
    }

    /// An image attachment previewed in the editor area: the picture at
    /// its natural size (capped to the pane), its name and path, and the
    /// way out — back to the note, or into the default application.
    pub(super) fn render_attachment_preview(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(path) = self.attachment_preview.clone() else {
            return gpui::div().into_any_element();
        };
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("attachment")
            .to_string();
        let kind = crate::attachments::classify(&path);
        if kind == crate::attachments::Kind::Pdf
            && self
                .pdf_viewer_state()
                .is_some_and(|state| state.path == path)
        {
            return crate::pdf_viewer::render(self, theme, cx);
        }
        let exists = path.is_file();
        let open_path = path.clone();
        let body: AnyElement = if exists
            && matches!(
                kind,
                crate::attachments::Kind::Image
                    | crate::attachments::Kind::Audio
                    | crate::attachments::Kind::Video
            )
            && self
                .media_pane
                .as_ref()
                .is_some_and(|pane| pane.path == path)
        {
            self.render_media_body(theme, window, cx)
        } else if exists && kind == crate::attachments::Kind::Pdf {
            // PDFs preview as their extracted text (the same text
            // search indexes); the button above opens the real file.
            let rel = crate::search::rel_path(self.vault_path.as_deref(), &path);
            let text = self
                .search_engine
                .borrow()
                .cached_pdf_text(&rel)
                .filter(|text| !text.trim().is_empty())
                .or_else(|| crate::pdf_text::extract(&path));
            match text {
                Some(text) => scroll::pane("attachment-preview-scroll", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(
                        gpui::div()
                            .max_w(px(theme::layout::WIDTH_760))
                            .mx_auto()
                            .p(px(theme::layout::space_24()))
                            .text_color(theme.text)
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .child(text),
                    )
                    .into_any_element(),
                None => stack::column()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(theme.empty_state(
                        glyph::FileText,
                        "No extractable text",
                        "This PDF may be scanned images or encrypted. Open it in the default app to read it.",
                    ))
                    .into_any_element(),
            }
        } else if exists {
            scroll::pane("attachment-preview-scroll", Axes::Both)
                .flex_1()
                .min_h_0()
                .child(
                    gpui::div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(theme::layout::space_24()))
                        .child(
                            gpui::img(path.clone())
                                .max_w(px(theme::layout::WIDTH_1100))
                                .object_fit(gpui::ObjectFit::Contain),
                        ),
                )
                .into_any_element()
        } else {
            stack::column()
                .flex_1()
                .items_center()
                .justify_center()
                .child(theme.empty_state(
                    glyph::FileImage,
                    "File not found",
                    "This attachment is no longer on disk.",
                ))
                .into_any_element()
        };
        shell::page(theme)
            .child(
                shell::bar()
                    .h(px(theme::layout::HEIGHT_36))
                    .gap(px(theme::layout::space_8()))
                    .px(px(theme::layout::space_8()))
                    .child(
                        shell::icon(
                            theme,
                            self.painter,
                            "attachment-preview-back",
                            glyph::ChevronLeft,
                            false,
                        )
                        .id("attachment-preview-back")
                        .tooltip(|window, cx| Tooltip::text("Back to note", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| this.close_attachment_preview(cx))),
                    )
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .child(
                                gpui::div()
                                    .text_color(theme.text)
                                    .text_size(crate::ui_tokens::TEXT_BODY)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(name),
                            )
                            .child(
                                gpui::div()
                                    .text_color(theme.text_muted)
                                    .text_size(crate::ui_tokens::TEXT_LABEL)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(format!("{} — {}", kind.label(), path.display())),
                            ),
                    )
                    .child(
                        theme
                            .button("Open in default app", ButtonStyle::Secondary, None)
                            .id("attachment-preview-open")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_path_in_default_app(&open_path, cx)
                            })),
                    ),
            )
            .child(body)
            .into_any_element()
    }

    pub(super) fn editor_area(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Non-note surfaces keep the same breadcrumb header
        // (graph/canvas/base/… name themselves there), so
        // back/forward + path never vanish between tab types.
        let surface: Option<AnyElement> = if self.web_pane.is_some() {
            Some(self.render_web_pane(theme, cx))
        } else if self.canvas_pane.is_some() {
            Some(crate::canvas_pane::render(self, theme, window, cx))
        } else if self.drawing_pane.is_some() {
            Some(crate::excalidraw::render(self, theme, window, cx))
        } else if self.kanban_showing() {
            Some(crate::kanban::render(self, theme, window, cx))
        } else if self.base_pane.is_some() {
            Some(crate::bases::render(self, theme, window, cx))
        } else if self.split.is_none()
            && self.tabs.active().is_some_and(|id| self.is_todo_tab(*id))
            && self.todo_pane.is_some()
        {
            Some(crate::todo_board::render(self, theme, window, cx))
        } else if self.graph.is_some() {
            Some(crate::graph_view::render(self, theme, window, cx))
        } else if self.mindmap.is_some() {
            Some(crate::mindmap_view::render(self, theme, window, cx))
        } else if self.git_panel.diff.is_some() {
            Some(self.render_git_diff(theme, cx))
        } else if self.history_tab_active && self.version_history.is_some() {
            Some(self.render_version_history(theme, window, cx))
        } else if self.attachment_preview.is_some() {
            Some(self.render_attachment_preview(theme, window, cx))
        } else {
            None
        };
        if let Some(surface) = surface {
            return shell::page(theme)
                .when(self.settings.show_tab_title_bar, |page| {
                    page.child(self.editor_nav(theme, window, cx))
                })
                .child(surface)
                .into_any_element();
        }
        let find_bar = (self.find.open && self.find.note == self.active_note())
            .then(|| crate::find_replace::render_bar(self, theme, cx));
        let Some(split) = &self.split else {
            let stats_active = self.stats_tab_active() && !self.tab_state.stacked;
            let feat_active = self
                .tabs
                .active()
                .and_then(|id| self.feat_tab_kind(*id))
                .filter(|_| !self.tab_state.stacked);
            let banner = if stats_active || feat_active.is_some() {
                None
            } else {
                self.active_note()
                    .and_then(|note| self.conflict_banner(theme, note, cx))
            };
            let body = if self.tab_state.stacked {
                self.stacked_area(theme, window, cx, &self.tabs.clone(), true, false)
            } else if stats_active {
                self.stats_tab_panel(theme, cx)
            } else if let Some(kind) = feat_active {
                match kind {
                    super::study_features::FeatTab::Flashcards => self.flashcards_panel(theme, cx),
                    super::study_features::FeatTab::Study => self.study_panel(theme, cx),
                }
            } else {
                self.document(theme, window, self.active_note(), false, cx)
            };
            // Dock target for drag-a-tab-to-an-edge: dropping on
            // the left/right/top/bottom quarter splits there.
            return self
                .dock
                .pane(
                    false,
                    px(theme::layout::LENGTH_40),
                    shell::page(theme)
                        .when(self.settings.show_tab_title_bar, |page| {
                            page.child(self.editor_nav(theme, window, cx))
                        })
                        .when_some(
                            if stats_active || feat_active.is_some() {
                                None
                            } else {
                                self.formatting_bar(theme, cx)
                            },
                            |page, bar| page.child(bar),
                        )
                        .when_some(banner, |page, banner| page.child(banner))
                        .when_some(find_bar, |page, bar| page.child(bar))
                        .child(body),
                )
                .into_any_element();
        };
        // Bezel's Split: draggable divider, host owns + persists the
        // ratio (write-through on every drag step). In a compact
        // window it collapses to the focused pane by itself.
        let (first, second) = self.visual_strips();
        let second = second.unwrap_or_default();
        let axis = split.axis;
        let ratio = split.ratio;
        let focused_second = split.focused_second;
        let handle = cx.entity().downgrade();
        let split = match axis {
            crate::layout::SplitAxis::Right => ui::split::Split::horizontal(
                "editor-split",
                self.pane_area(theme, window, cx, &first, false),
                self.pane_area(theme, window, cx, &second, true),
            ),
            crate::layout::SplitAxis::Down => ui::split::Split::vertical(
                "editor-split",
                self.pane_area(theme, window, cx, &first, false),
                self.pane_area(theme, window, cx, &second, true),
            ),
        }
        .ratio(ratio)
        .min(px(crate::layout::PANE_MIN_WIDTH))
        .compact(if focused_second {
            ui::split::Pane::Second
        } else {
            ui::split::Pane::First
        })
        .on_resize(move |ratio, _window, cx| {
            let ratio = crate::layout::clamp_ratio(*ratio);
            handle
                .update(cx, |this, cx| {
                    if let Some(split) = &mut this.split
                        && (split.ratio - ratio).abs() > 0.0005
                    {
                        split.ratio = ratio;
                        this.persist_state(cx);
                        cx.notify();
                    }
                })
                .ok();
        });
        gpui::div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .when_some(find_bar, |page, bar| page.child(bar))
            .child(split)
            .into_any_element()
    }

    /// One split pane: its own tab strip + close-pane button, the
    /// editor nav when focused, and its active note's document.
    /// Clicking anywhere in the unfocused pane focuses it.
    pub(super) fn pane_area(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
        strip: &Strip<NoteId>,
        visual_second: bool,
    ) -> AnyElement {
        let focused = self
            .split
            .as_ref()
            .is_some_and(|split| split.focused_second == visual_second);
        let pane = usize::from(visual_second);
        let header = stack::row()
            .flex_none()
            .w_full()
            .h(px(theme::layout::HEIGHT_40))
            .items_center()
            .gap(px(theme::layout::space_2()))
            .px(px(theme::layout::space_6()))
            .bg(theme.sidebar_bg())
            .child(self.tab_strip(theme, window, cx, strip, focused, visual_second))
            .child(shell::spacer())
            .child(
                shell::icon(
                    theme,
                    self.painter,
                    SharedString::from(format!("close-pane-{pane}")),
                    glyph::X,
                    false,
                )
                .flex_none()
                .id(SharedString::from(format!("close-pane-{pane}")))
                .tooltip(|window, cx| Tooltip::text("Close pane", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.close_pane_at(visual_second, cx))),
            );
        let note = strip.active().copied().and_then(|id| self.note_index(id));
        let stats_active = strip.active() == Some(&self.stats_tab_id)
            && !self.tab_state_for(visual_second).stacked;
        let todo_active = strip.active().is_some_and(|id| self.is_todo_tab(*id))
            && self.todo_pane.is_some()
            && !self.tab_state_for(visual_second).stacked;
        let feat_active = strip
            .active()
            .and_then(|id| self.feat_tab_kind(*id))
            .filter(|_| !self.tab_state_for(visual_second).stacked);
        let banner = if focused && !stats_active {
            note.and_then(|note| self.conflict_banner(theme, note, cx))
        } else {
            None
        };
        let body = gpui::div()
            .id(SharedString::from(format!("pane-body-{pane}")))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .when(!focused, |body| {
                body.on_click(cx.listener(move |this, _, _, cx| this.focus_pane(visual_second, cx)))
            })
            .when(self.settings.show_tab_title_bar, |body| {
                body.child(self.editor_nav_pane(
                    theme,
                    window,
                    cx,
                    note,
                    visual_second,
                    focused,
                    stats_active,
                ))
                .when_some(
                    if focused && !stats_active {
                        self.formatting_bar(theme, cx)
                    } else {
                        None
                    },
                    |body, bar| body.child(bar),
                )
            })
            .when_some(banner, |body, banner| body.child(banner))
            .child(if self.tab_state_for(visual_second).stacked {
                self.stacked_area(theme, window, cx, strip, focused, visual_second)
            } else if stats_active {
                self.stats_tab_panel(theme, cx)
            } else if let Some(kind) = feat_active {
                match kind {
                    super::study_features::FeatTab::Flashcards => self.flashcards_panel(theme, cx),
                    super::study_features::FeatTab::Study => self.study_panel(theme, cx),
                }
            } else if todo_active {
                crate::todo_board::render(self, theme, window, cx)
            } else {
                self.document(theme, window, note, !focused, cx)
            });
        // Dock target: centre/bar joins this pane's strip, an edge
        // re-axes the split with the tab on that side.
        self.dock
            .pane(
                visual_second,
                px(theme::layout::LENGTH_40),
                gpui::div()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .bg(theme.content_bg())
                    .child(header)
                    .child(body),
            )
            .into_any_element()
    }

    /// A note's document. `alt_editor` paints the duplicate editor
    /// (same note in front of both panes; see `ensure_split_editor`).
    pub(super) fn document(
        &self,
        theme: &Theme,
        window: &mut Window,
        note: Option<usize>,
        alt_editor: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.document_keyed(
            theme,
            window,
            note,
            alt_editor,
            SharedString::from(if alt_editor {
                "bezel-note-body-alt"
            } else {
                "bezel-note-body-main"
            }),
            cx,
        )
    }

    /// Inline title + properties in document (Settings -> Editor):
    /// the file name as a clickable title (rename), and the
    /// frontmatter as a property list or raw YAML, above the body.
    /// Source mode keeps the page pure source, as with backlinks.
    pub(super) fn inline_document_header(
        &self,
        note: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let entry = self.notes.get(note)?;
        let mode = self
            .open
            .get(&note)
            .map(|open| open.view.mode)
            .unwrap_or_default();
        if mode == crate::reading::ViewMode::Source {
            return None;
        }
        let body_px = self.fonts.reading_size + self.fonts.zoom;
        let mut col = stack::column()
            .gap(px(body_px * 0.625))
            .pb(px(body_px * 0.875));
        let mut any = false;
        if self.settings.inline_title {
            any = true;
            let title = entry.title.clone();
            if let Some(rename) = self
                .file_rename
                .as_ref()
                .filter(|rename| rename.kind == super::file_ops::FileRenameKind::Title(note))
            {
                // Editing the title renames the file (title = file
                // name). Enter/blur commits, Esc cancels; a
                // collision keeps the field open with the reason.
                col = col.child(
                    stack::column()
                        .gap(px(theme::layout::space_4()))
                        .child(
                            gpui::div()
                                .id(SharedString::from(format!("inline-title-edit-{note}")))
                                .text_size(px(body_px * 1.802))
                                .line_height(px(body_px * 1.802 * 1.2))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(rename.field.clone()),
                        )
                        .when_some(rename.error.clone(), |col, error| {
                            col.child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_SMALL)
                                    .text_color(theme.danger)
                                    .child(error),
                            )
                        }),
                );
            } else {
                col = col.child(
                    gpui::div()
                        .id(SharedString::from(format!("inline-title-{note}")))
                        .text_size(px(body_px * 1.802))
                        .line_height(px(body_px * 1.802 * 1.2))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .cursor_text()
                        .border_b_1()
                        .border_color(gpui::transparent_black())
                        .hover(|s| s.border_color(theme.border_faint))
                        .tooltip(|window, cx| {
                            ui::tooltip::Tooltip::text(
                                "Rename — the title is the file name",
                                window,
                                cx,
                            )
                        })
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.start_rename_title(note, cx);
                        }))
                        .child(title),
                );
            }
        }
        match self.settings.properties_in_document {
            crate::settings::PropertiesDisplay::Hidden => {}
            crate::settings::PropertiesDisplay::Source => {
                if let Some(block) = &entry.frontmatter {
                    any = true;
                    col = col.child(
                        gpui::div()
                            .px(px(theme::layout::space_12()))
                            .py(px(theme::layout::space_8()))
                            .rounded(px(theme::corner::radius(8.0)))
                            .bg(theme.surface_card)
                            .border_1()
                            .border_color(theme.border_faint)
                            .font_family(theme.font_mono.clone())
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(block.trim().to_string()),
                    );
                }
            }
            crate::settings::PropertiesDisplay::Visible => {
                let properties = crate::properties::parse(entry.frontmatter.as_deref());
                any = true;
                let mut card = stack::column()
                    .gap(px(theme::layout::space_4()))
                    .px(px(theme::layout::space_12()))
                    .py(px(theme::layout::space_10()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .bg(theme.surface_card)
                    .border_1()
                    .border_color(theme.border_faint)
                    .child(
                        stack::row()
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_LABEL)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_faint)
                                    .child("NOTE DETAILS"),
                            )
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_SMALL)
                                    .text_color(theme.text_faint)
                                    .child("properties \u{00b7} click a row to edit"),
                            ),
                    );
                if properties.is_empty() {
                    card = card.child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(
                                "No details yet \u{2014} e.g. course: CSE 301, exam_date: 2026-12-25, tags: exam.",
                            ),
                    );
                }
                for (index, property) in properties.into_iter().enumerate() {
                    let kind = property.value.kind();
                    let value_el: AnyElement = match &property.value {
                        crate::properties::PropValue::Bool(value) => gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text)
                            .child(if *value { "Yes" } else { "No" })
                            .into_any_element(),
                        crate::properties::PropValue::List(items)
                        | crate::properties::PropValue::Tags(items) => {
                            let mut chips =
                                stack::row().flex_wrap().gap(px(theme::layout::space_4()));
                            if items.is_empty() {
                                chips = chips.child(
                                    gpui::div()
                                        .text_size(crate::ui_tokens::TEXT_SMALL)
                                        .text_color(theme.text_faint)
                                        .child("Click to add"),
                                );
                            }
                            for item in items {
                                let label = if matches!(
                                    property.value,
                                    crate::properties::PropValue::Tags(_)
                                ) {
                                    format!("#{item}")
                                } else {
                                    item.clone()
                                };
                                chips = chips.child(
                                    gpui::div()
                                        .px(px(theme::layout::space_7()))
                                        .py(px(theme::layout::space_2()))
                                        .rounded(px(theme::layout::RADIUS_PILL))
                                        .bg(theme.surface)
                                        .border_1()
                                        .border_color(theme.border_faint)
                                        .text_size(crate::ui_tokens::TEXT_SMALL)
                                        .text_color(theme.text)
                                        .child(label),
                                );
                            }
                            chips.into_any_element()
                        }
                        crate::properties::PropValue::Empty => gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_faint)
                            .child("Click to add a value")
                            .into_any_element(),
                        crate::properties::PropValue::Raw(_) => gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child("Advanced value \u{2014} edit in Source mode")
                            .into_any_element(),
                        value @ (crate::properties::PropValue::Text(_)
                        | crate::properties::PropValue::Number(_)
                        | crate::properties::PropValue::Date(_)) => gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text)
                            .child(value.display())
                            .into_any_element(),
                    };
                    card = card.child(
                        gpui::div()
                            .id(SharedString::from(format!(
                                "inline-property-{note}-{index}"
                            )))
                            .cursor_pointer()
                            .tooltip(|window, cx| {
                                ui::tooltip::Tooltip::text(
                                    "Edit in the Properties pane",
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.show_in_right(RightTab::Properties, cx);
                                if kind != Some(crate::properties::PropKind::Checkbox) {
                                    this.start_edit_property(note, index, cx);
                                }
                            }))
                            .child(
                                stack::row()
                                    .items_center()
                                    .gap(px(theme::layout::space_8()))
                                    .py(px(theme::layout::space_2()))
                                    .child(
                                        theme
                                            .icon(kind.map_or(glyph::Code, Self::prop_kind_glyph))
                                            .size(crate::ui_tokens::icon_14())
                                            .text_color(theme.text_muted),
                                    )
                                    .child(
                                        gpui::div()
                                            .w(px(theme::layout::WIDTH_150))
                                            .flex_none()
                                            .truncate()
                                            .text_size(crate::ui_tokens::TEXT_SMALL)
                                            .text_color(theme.text_muted)
                                            .child(property.key),
                                    )
                                    .child(Self::prop_type_chip(theme, kind))
                                    .child(stack::column().flex_1().min_w_0().child(value_el)),
                            ),
                    );
                }
                card = card.child(
                    gpui::div()
                        .id(SharedString::from(format!("inline-add-property-{note}")))
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_muted)
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme.text))
                        .tooltip(|window, cx| {
                            ui::tooltip::Tooltip::text("Add a detail to this note", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_in_right(RightTab::Properties, cx);
                            this.start_add_property(cx);
                        }))
                        .child("+ Add property\u{2026}"),
                );
                col = col.child(card);
            }
        }
        any.then(|| col.into_any_element())
    }

    /// [`Self::document`] with a caller-chosen scroll-pane id, so
    /// stacked columns (many documents at once) each keep their
    /// own scroll state.
    pub(super) fn document_keyed(
        &self,
        theme: &Theme,
        window: &mut Window,
        note: Option<usize>,
        alt_editor: bool,
        scroll_id: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(note) = note else {
            return self.empty_state(theme, cx);
        };
        let open = if alt_editor
            && let Some((cached, open)) = &self.split_editor
            && self.note_id(note) == Some(*cached)
        {
            Some(open)
        } else {
            self.open.get(&note)
        };
        let Some(open) = open else {
            return self.empty_state(theme, cx);
        };
        let reading = open.view.mode.is_reading();
        let (pad_top, pad_bottom) = document_pads(self.settings.focus_mode, reading);
        // Backlinks in document (Wave 9): the embedded section at
        // the note's end, inside the same scroll pane so it reads
        // as part of the page. Source mode keeps the page pure
        // source, as Obsidian does.
        let backlinks_section = if self.settings.backlinks_in_document
            && self.core_plugin_enabled("backlinks")
            && open.view.mode != crate::reading::ViewMode::Source
        {
            Some(self.backlinks_in_document_section(note, alt_editor, theme, cx))
        } else {
            None
        };
        // Reading view paints the read-only render instead of
        // the editor: no caret, no gutter handle, no input.
        let body: AnyElement = if reading {
            self.reading_document(note, open, alt_editor, window, cx)
        } else {
            open.editor.clone().into_any_element()
        };
        let header = self.inline_document_header(note, theme, cx);
        let content = stack::column()
            .w_full()
            .pt(px(pad_top))
            .pb(px(pad_bottom))
            .children(header)
            .child(body)
            .children(backlinks_section);
        // Readable line length caps the column width; alignment
        // (Settings -> Editor, MD 2026-12-23) decides where the
        // capped column sits: Left is the default — it starts at
        // the left padding, title / widgets / tables sharing that
        // edge (they ride inside `content`); Centered centres it
        // with a justify-center wrapper (`mx_auto` on the capped
        // column does not centre it in this GPUI, it hugged the
        // left edge — MD 2026-12-22). Readable off: full pane
        // width, plain padding, starting from the left. Source
        // mode ignores the cap and the alignment entirely and
        // starts at the pane's left edge like a code editor
        // (MD 2026-12-23); this one hook serves single, split and
        // stacked panes, so source fills its column in all of
        // them. Long source lines wrap at the pane width (the
        // pane scrolls vertically only), now the full width
        // instead of the readable cap.
        let content: AnyElement = match document_column(
            self.readable_line_length,
            self.settings.editor_alignment,
            open.view.mode,
        ) {
            // Padding sits outside the readable width: Obsidian's
            // --file-line-width is the text column itself.
            DocumentColumn::LeftReadable => gpui::div()
                .flex()
                .justify_start()
                .w_full()
                .child(
                    content
                        .max_w(px(self.effective_line_width() + 68.0))
                        .px(px(theme::layout::space_34())),
                )
                .into_any_element(),
            DocumentColumn::CenteredReadable => gpui::div()
                .flex()
                .justify_center()
                .w_full()
                .child(
                    content
                        .max_w(px(self.effective_line_width() + 68.0))
                        .px(px(theme::layout::space_34())),
                )
                .into_any_element(),
            DocumentColumn::FullWidth(padding) => content.px(px(padding)).into_any_element(),
        };
        // Visible scrollbar when the note overflows (issue #9):
        // Bezel's overlay bar over the pane's right edge — drag the
        // thumb, wheel/touchpad scroll as before, nothing at all
        // when content fits, and overlay (not gutter) so it never
        // shifts the column. This one hook serves Block / Live /
        // Source / Reading, single, split and stacked panes.
        let bar_id = SharedString::from(format!("{scroll_id}-bar"));
        let pane = gpui::div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(
                scroll::pane(scroll_id, Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .track_scroll(&open.scroll)
                    .child(content),
            )
            .child(scroll::scrollbar(bar_id, &open.scroll, &open.scroll_bar));
        // Large-note mode banner (Wave 6.5): above the scroll pane so
        // it stays put, in both single and split panes via this one
        // hook. `None` for ordinary notes.
        match crate::large_note::banner(self, note, theme) {
            Some(banner) => gpui::div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(banner)
                .child(pane)
                .into_any_element(),
            None => pane.into_any_element(),
        }
    }

    /// The workspace switcher overlay: save the live layout under a
    /// name, load or delete a saved one. Same scrim pattern as the
    /// command palette / template picker.
    /// Stacked tabs (Obsidian's sliding panes): every visible tab
    /// is a column — spine, header, document — in a horizontally
    /// scrolling row. Clicking a spine/header activates that tab;
    /// the active column is revealed on activation. Collapsed
    /// group members stay hidden (their chip expands them), the
    /// active tab always shows.
    pub(super) fn stacked_area(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
        strip: &Strip<NoteId>,
        focused_pane: bool,
        visual_second: bool,
    ) -> AnyElement {
        let pane = usize::from(visual_second);
        let pane_state = self.tab_state_for(visual_second).clone();
        let visible = pane_state.visible_tabs(strip.tabs(), strip.active().copied());
        // Columns share the pane width (440px minimum each): a
        // single stacked tab fills the pane instead of leaving
        // the rest empty; many tabs keep the sliding-panes scroll.
        let viewport = f32::from(self.stacked_scroll[pane].bounds().size.width);
        let column_width = stacked_column_width(viewport, visible.len());
        // Reveal the active column when asked (activation, cycle,
        // turning stacked on): scroll just enough that it is
        // fully in view, using last frame's viewport width.
        if self.stacked_reveal.get() {
            let handle = &self.stacked_scroll[pane];
            if viewport > 0.0 {
                if let Some(at) = strip
                    .active()
                    .and_then(|active| visible.iter().position(|id| id == active))
                {
                    let left = at as f32 * column_width;
                    let view_left = -f32::from(handle.offset().x);
                    if left < view_left || left + column_width > view_left + viewport {
                        let content = column_width * visible.len() as f32;
                        let target = left.min((content - viewport).max(0.0));
                        handle.set_offset(gpui::point(px(-target), px(theme::layout::LENGTH_0)));
                    }
                }
                self.stacked_reveal.set(false);
            }
        }
        let mut columns = stack::row()
            .gap(px(theme::layout::space_0()))
            .flex_none()
            .w(px(column_width * visible.len().max(1) as f32))
            .h_full()
            .items_stretch();
        for id in &visible {
            let id = *id;
            let note = self.note_index(id);
            let is_stats = self.is_stats_tab(id);
            let is_todo = self.is_todo_tab(id);
            let feat_kind = self.feat_tab_kind(id);
            if note.is_none() && !is_stats && !is_todo && feat_kind.is_none() {
                continue;
            }
            let tab_title = if is_stats {
                "Vault statistics".to_string()
            } else if let Some(kind) = feat_kind {
                kind.title().to_string()
            } else if is_todo {
                self.todo_tab_title(id)
            } else {
                note.map(|note| self.notes[note].title.clone())
                    .unwrap_or_default()
            };
            let active = strip.active() == Some(&id);
            let pinned = pane_state.is_pinned(id);
            let group = pane_state.group_of(id).cloned();
            let accent = group
                .as_ref()
                .map(|group| Self::group_color(group.color))
                .unwrap_or(theme.border_faint);
            // Spine: group colour / pin, click to activate. (GPUI
            // has no rotated text, so the title lives in the
            // column header; the spine carries identity marks.)
            let spine_tip = format!("{tab_title}{}", if pinned { " — pinned" } else { "" });
            let mut spine = gpui::div()
                .id(SharedString::from(format!("stacked-spine-{pane}-{id}")))
                .flex_none()
                .w(px(theme::layout::WIDTH_30))
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(theme::layout::space_10()))
                .gap(px(theme::layout::space_8()))
                .bg(if active {
                    theme.element_hover
                } else {
                    theme.sidebar_bg()
                })
                .border_r_1()
                .border_color(accent)
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::text(spine_tip.clone(), window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.focus_pane(visual_second, cx);
                    if is_stats {
                        this.open_stats_tab(cx);
                    } else if let Some(kind) = feat_kind {
                        this.open_feat_tab(kind, cx);
                    } else if is_todo {
                        this.open_todo_tab(id, cx);
                    } else if let Some(note) = note {
                        this.show(note, cx);
                    }
                }));
            if let Some(group) = &group {
                spine = spine.child(
                    gpui::div()
                        .size(px(theme::layout::SIZE_10))
                        .rounded(px(theme::corner::radius(5.0)))
                        .bg(Self::group_color(group.color))
                        .flex_none(),
                );
            }
            if pinned {
                spine = spine.child(
                    ui::icons::icon(glyph::Pin)
                        .size(crate::ui_tokens::icon_13())
                        .text_color(theme.text),
                );
            }
            if note.is_some_and(|note| self.dirty.contains(&note)) {
                spine = spine.child(
                    ui::icons::icon(Icon::glyph(glyph::Circle).solid())
                        .size(crate::ui_tokens::icon_7())
                        .text_color(theme.text_muted),
                );
            }
            // Header: title (+ group name), pin toggle, close
            // (absent when pinned, as in the strip).
            let mut header = stack::row()
                .flex_none()
                .w_full()
                .h(px(theme::layout::HEIGHT_36))
                .items_center()
                .gap(px(theme::layout::space_4()))
                .px(px(theme::layout::space_10()))
                .bg(if active {
                    theme.element_hover
                } else {
                    theme.sidebar_bg()
                })
                .border_b_1()
                .border_color(accent)
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .font_weight(if active {
                            gpui::FontWeight::SEMIBOLD
                        } else {
                            gpui::FontWeight::NORMAL
                        })
                        .text_color(if active { theme.text } else { theme.text_muted })
                        .child(match &group {
                            Some(group) => format!("{tab_title} · {}", group.name),
                            None => tab_title,
                        }),
                )
                .child(
                    shell::icon(
                        theme,
                        self.painter,
                        SharedString::from(format!("stacked-pin-{pane}-{id}")),
                        if pinned { glyph::PinOff } else { glyph::Pin },
                        pinned,
                    )
                    .id(SharedString::from(format!("stacked-pin-{pane}-{id}")))
                    .tooltip(shell::command_tip(
                        if pinned { "Unpin tab" } else { "Pin tab" },
                        "toggle-pin-tab",
                        &self.hotkey_overrides,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.focus_pane(visual_second, cx);
                        this.toggle_pin_tab_id(id, cx);
                    })),
                );
            if !pinned {
                header = header.child(
                    shell::icon(
                        theme,
                        self.painter,
                        SharedString::from(format!("stacked-close-{pane}-{id}")),
                        glyph::X,
                        false,
                    )
                    .id(SharedString::from(format!("stacked-close-{pane}-{id}")))
                    .tooltip(shell::command_tip(
                        "Close tab",
                        "close-tab",
                        &self.hotkey_overrides,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.focus_pane(visual_second, cx);
                        if is_stats {
                            this.close_stats_tab(cx);
                        } else if let Some(kind) = feat_kind {
                            this.close_feat_tab(kind, cx);
                        } else if is_todo {
                            this.close_todo_tab(id, cx);
                        } else if let Some(note) = note {
                            this.close(note, cx);
                        }
                    })),
                );
            }
            let column = stack::row()
                .flex_none()
                .w(px(column_width))
                .h_full()
                .min_h_0()
                .border_r_1()
                .border_color(theme.border_faint)
                .child(spine)
                .child(
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .h_full()
                        .child(header)
                        .child(if is_stats {
                            self.stats_tab_panel(theme, cx)
                        } else if let Some(kind) = feat_kind {
                            match kind {
                                super::study_features::FeatTab::Flashcards => {
                                    self.flashcards_panel(theme, cx)
                                }
                                super::study_features::FeatTab::Study => {
                                    self.study_panel(theme, cx)
                                }
                            }
                        } else if is_todo
                            && self.todo_pane.as_ref().is_some_and(|pane| {
                                self.todo_tab_path(id).as_ref() == Some(&pane.path)
                            })
                        {
                            crate::todo_board::render(self, theme, window, cx)
                        } else if is_todo {
                            // One board's state is held at a time;
                            // other board columns load on click.
                            shell::hint(theme, "Click this column to load the board.")
                                .into_any_element()
                        } else {
                            self.document_keyed(
                                theme,
                                window,
                                note,
                                !focused_pane && active,
                                SharedString::from(format!("stacked-{pane}-{id}")),
                                cx,
                            )
                        }),
                );
            columns = columns.child(column);
        }
        if visible.is_empty() {
            columns = columns.child(self.empty_state(theme, cx));
        }
        scroll::pane(
            SharedString::from(format!("stacked-scroll-{pane}")),
            Axes::Horizontal,
        )
        .flex_1()
        .min_w_0()
        .min_h_0()
        .track_scroll(&self.stacked_scroll[pane])
        .child(columns)
        .into_any_element()
    }

    /// Tab-group editor overlay: rename, recolour (write-through
    /// on swatch click), delete. Same scrim pattern as the
    /// workspace switcher.
    pub(super) fn render_tab_group_editor(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(group) = self
            .tab_group_editing
            .as_deref()
            .and_then(|id| self.tab_state.group(id))
            .cloned()
        else {
            return gpui::div().into_any_element();
        };
        let members = self.tab_state.members(self.tabs.tabs(), &group.id).len();
        let mut swatches = stack::row()
            .gap(px(theme::layout::space_8()))
            .items_center();
        for color in crate::tab_state::GroupColor::ALL {
            let selected = group.color == color;
            swatches = swatches.child(
                gpui::div()
                    .id(SharedString::from(format!(
                        "tab-group-color-{}",
                        color.label()
                    )))
                    .size(px(theme::layout::SIZE_26))
                    .rounded(px(theme::corner::radius(13.0)))
                    .bg(Self::group_color(color))
                    .border_2()
                    .border_color(if selected {
                        theme.text
                    } else {
                        theme.border_faint
                    })
                    .cursor_pointer()
                    .tooltip(move |window, cx| {
                        Tooltip::text(format!("{} group colour", color.label()), window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_editing_group_color(color, cx);
                    })),
            );
        }
        gpui::div()
            .id("tab-group-editor-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(theme::layout::space_96()))
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_tab_group_editor(cx)),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                stack::column()
                    .w(px(theme::layout::WIDTH_420))
                    .max_w(px(theme::layout::WIDTH_480))
                    .gap(px(theme::layout::space_12()))
                    .p(px(theme::layout::space_16()))
                    .rounded(px(theme::corner::radius(12.0)))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border_faint)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        stack::row()
                            .w_full()
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .child(
                                gpui::div()
                                    .flex_1()
                                    .text_size(crate::ui_tokens::TEXT_HEADLINE)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child("Tab group"),
                            )
                            .child(
                                shell::icon(
                                    theme,
                                    self.painter,
                                    "tab-group-editor-close",
                                    glyph::X,
                                    false,
                                )
                                .id("tab-group-editor-close")
                                .tooltip(|window, cx| {
                                    Tooltip::text("Close group editor", window, cx)
                                })
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.close_tab_group_editor(cx)),
                                ),
                            ),
                    )
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(format!(
                                "{members} tab{} in this group. Colour applies immediately.",
                                if members == 1 { "" } else { "s" }
                            )),
                    )
                    .child(self.tab_group_name_field.clone())
                    .child(swatches)
                    .child(
                        stack::row()
                            .w_full()
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .child(
                                theme
                                    .button("Delete group", ButtonStyle::Secondary, None)
                                    .id("tab-group-delete")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.delete_editing_group(cx)),
                                    ),
                            )
                            .child(shell::spacer())
                            .child(
                                theme
                                    .button("Cancel", ButtonStyle::Secondary, None)
                                    .id("tab-group-cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_tab_group_editor(cx)
                                    })),
                            )
                            .child(
                                theme
                                    .button("Save", ButtonStyle::Prominent, None)
                                    .id("tab-group-save")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.save_tab_group_editor(cx)
                                        }),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Vault-switcher dropdown (MD 2026-12-26): anchored above
    /// the status-bar vault name, recent vaults (current checked),
    /// click switches, x removes from list (files untouched),
    /// Open/Add actions at the foot. Esc/outside click closes;
    /// up/down + Enter navigate.
    pub(super) fn render_vault_switcher(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cursor = self.vault_switcher_cursor();
        let mut rows: Vec<AnyElement> = Vec::new();
        // Current vault first if it is not in recents.
        let mut paths: Vec<PathBuf> = self.recent_vaults().to_vec();
        if let Some(current) = self.vault_path()
            && !paths.iter().any(|p| p == current)
        {
            paths.insert(0, current.to_path_buf());
        }
        if paths.is_empty() {
            rows.push(
                gpui::div()
                    .px(px(theme::layout::space_12()))
                    .py(px(theme::layout::space_10()))
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .child("No vaults yet. Open a folder to add one.")
                    .into_any_element(),
            );
        }
        for (index, path) in paths.iter().enumerate() {
            let is_current = self.vault_path() == Some(path.as_path());
            let exists = path.is_dir();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or("Vault")
                .to_string();
            let hover = theme.element_hover;
            let switch_path = path.clone();
            let remove_path = path.clone();
            rows.push(
                stack::row()
                    .id(SharedString::from(format!("vault-switcher-row-{index}")))
                    .w_full()
                    .items_center()
                    .gap(px(theme::layout::space_10()))
                    .px(px(theme::layout::space_12()))
                    .py(px(theme::layout::space_8()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .when(index == cursor, |row| row.bg(theme.selection))
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.switch_to_vault(switch_path.clone(), cx);
                    }))
                    .child(
                        ui::icons::icon(if is_current {
                            glyph::Check
                        } else {
                            glyph::Vault
                        })
                        .size(crate::ui_tokens::icon_14())
                        .text_color(if is_current {
                            theme.accent
                        } else {
                            theme.text_muted
                        }),
                    )
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(theme::layout::space_1()))
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_BODY)
                                    .text_color(if exists || is_current {
                                        theme.text
                                    } else {
                                        theme.text_faint
                                    })
                                    .child(name),
                            )
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_LABEL)
                                    .text_color(theme.text_faint)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(path.display().to_string()),
                            ),
                    )
                    .when(!is_current, |row| {
                        row.child(
                            gpui::div()
                                .id(SharedString::from(format!("vault-switcher-remove-{index}")))
                                .px(px(theme::layout::space_6()))
                                .py(px(theme::layout::space_5()))
                                .rounded(px(theme::corner::radius(8.0)))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover))
                                .tooltip(|window, cx| {
                                    ui::tooltip::Tooltip::text(
                                        "Remove from list (files stay)",
                                        window,
                                        cx,
                                    )
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.remove_recent_vault(&remove_path, cx);
                                }))
                                .child(
                                    ui::icons::icon(glyph::X)
                                        .size(crate::ui_tokens::icon_12())
                                        .text_color(theme.text_muted),
                                ),
                        )
                    })
                    .into_any_element(),
            );
        }
        let count = paths.len();
        // Keyboard Enter must index the rendered list (which may
        // prepend the current vault), not raw recents.
        let key_paths = paths.clone();
        let hover = theme.element_hover;
        let action =
            |id: &'static str, label: &'static str, cx: &mut Context<Self>| -> AnyElement {
                stack::row()
                    .id(id)
                    .w_full()
                    .items_center()
                    .gap(px(theme::layout::space_10()))
                    .px(px(theme::layout::space_12()))
                    .py(px(theme::layout::space_8()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_another_vault(window, cx);
                    }))
                    .child(
                        ui::icons::icon(glyph::FolderOpen)
                            .size(crate::ui_tokens::icon_14())
                            .text_color(theme.text_muted),
                    )
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text)
                            .child(label),
                    )
                    .into_any_element()
            };
        let handle = self.key_focus_handle("vault-switcher", cx);
        gpui::div()
            .id("vault-switcher-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_vault_switcher(cx)),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                stack::column()
                    .id("vault-switcher-card")
                    .track_focus(&handle)
                    .absolute()
                    .left(px(theme::layout::space_52()))
                    .bottom(px(theme::layout::space_38()))
                    .w(px(theme::layout::WIDTH_360))
                    .max_h(px(theme::layout::HEIGHT_480))
                    .gap(px(theme::layout::space_2()))
                    .p(px(theme::layout::space_8()))
                    .rounded(px(theme::corner::radius(12.0)))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border_faint)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                        match event.keystroke.key.as_str() {
                            "escape" => this.close_vault_switcher(cx),
                            "down" if count > 0 => {
                                let next = (this.vault_switcher_cursor() + 1) % count;
                                this.set_vault_switcher_cursor(next, cx);
                            }
                            "up" if count > 0 => {
                                let next = (this.vault_switcher_cursor() + count - 1) % count;
                                this.set_vault_switcher_cursor(next, cx);
                            }
                            "enter" => {
                                if let Some(path) = key_paths.get(this.vault_switcher_cursor()) {
                                    let path = path.clone();
                                    this.switch_to_vault(path, cx);
                                }
                            }
                            _ => {}
                        }
                    }))
                    .child(
                        gpui::div()
                            .px(px(theme::layout::space_12()))
                            .pt(px(theme::layout::space_6()))
                            .pb(px(theme::layout::space_4()))
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_faint)
                            .child("VAULTS"),
                    )
                    .child(
                        scroll::pane("vault-switcher-list", Axes::Vertical)
                            .max_h(px(theme::layout::HEIGHT_340))
                            .child(
                                stack::column()
                                    .gap(px(theme::layout::space_2()))
                                    .children(rows),
                            ),
                    )
                    .child(
                        gpui::div()
                            .h(px(theme::layout::HEIGHT_1))
                            .mx(px(theme::layout::space_8()))
                            .my(px(theme::layout::space_4()))
                            .bg(theme.border_faint),
                    )
                    .child(action("vault-switcher-open", "Open vault\u{2026}", cx))
                    .child(action("vault-switcher-add", "Add new vault\u{2026}", cx)),
            )
            .into_any_element()
    }

    pub(super) fn render_workspace_switcher(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut list = stack::column().gap(px(theme::layout::space_4()));
        if self.workspaces.is_empty() {
            list = list.child(
                gpui::div()
                    .py(px(theme::layout::space_12()))
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.text_muted)
                    .child("No saved workspaces yet. Name this layout and save it."),
            );
        }
        for workspace in &self.workspaces {
            let name = workspace.name.clone();
            let load_name = name.clone();
            let delete_name = name.clone();
            let layout = &workspace.layout;
            let summary = if layout.is_split() {
                format!(
                    "Split {} · {} + {} tabs",
                    layout.axis.as_str(),
                    layout.first.tabs.len(),
                    layout
                        .second
                        .as_ref()
                        .map(|pane| pane.tabs.len())
                        .unwrap_or(0)
                )
            } else {
                format!("{} tabs", layout.first.tabs.len())
            };
            let active = self.active_workspace.as_deref() == Some(name.as_str());
            let hover = theme.element_hover;
            list = list.child(
                stack::row()
                    .id(SharedString::from(format!("workspace-row-{name}")))
                    .w_full()
                    .items_center()
                    .gap(px(theme::layout::space_10()))
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_8()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .border_1()
                    .border_color(if active {
                        theme.accent
                    } else {
                        theme.border_faint
                    })
                    .hover(move |style| style.bg(hover))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.load_workspace(&load_name, cx)),
                    )
                    .child(
                        ui::icons::icon(glyph::LayoutGrid)
                            .size(crate::ui_tokens::icon_15())
                            .text_color(theme.text_muted),
                    )
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(theme::layout::space_1()))
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_BODY)
                                    .text_color(theme.text)
                                    .child(name),
                            )
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_LABEL)
                                    .text_color(theme.text_faint)
                                    .child(summary),
                            ),
                    )
                    .child(
                        shell::icon(
                            theme,
                            self.painter,
                            SharedString::from(format!("workspace-delete-{delete_name}")),
                            glyph::Trash,
                            false,
                        )
                        .id(SharedString::from(format!(
                            "workspace-delete-{delete_name}"
                        )))
                        .tooltip(|window, cx| Tooltip::text("Delete workspace", window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.delete_workspace(&delete_name, cx);
                        })),
                    ),
            );
        }
        gpui::div()
            .id("workspace-switcher-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(theme::layout::space_96()))
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_workspace_switcher(cx)),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                stack::column()
                    .w(px(theme::layout::WIDTH_480))
                    .max_w(px(theme::layout::WIDTH_560))
                    .gap(px(theme::layout::space_10()))
                    .p(px(theme::layout::space_16()))
                    .rounded(px(theme::corner::radius(12.0)))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border_faint)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        stack::row()
                            .w_full()
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .child(
                                gpui::div()
                                    .flex_1()
                                    .text_size(crate::ui_tokens::TEXT_HEADLINE)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child("Workspaces"),
                            )
                            .child(
                                shell::icon(
                                    theme,
                                    self.painter,
                                    "workspace-switcher-close",
                                    glyph::X,
                                    false,
                                )
                                .id("workspace-switcher-close")
                                .tooltip(|window, cx| {
                                    Tooltip::text("Close workspace switcher", window, cx)
                                })
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.close_workspace_switcher(cx)),
                                ),
                            ),
                    )
                    .child(list)
                    .child(
                        stack::row()
                            .w_full()
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .child(
                                gpui::div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.workspace_name_field.clone()),
                            )
                            .child(
                                theme
                                    .button("Save current layout", ButtonStyle::Prominent, None)
                                    .id("workspace-save")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.save_workspace(cx)),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn empty_state(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        // An open-but-empty vault is not "no vault open" (scenario audit).
        let (title, body) = if self.vault_path.is_none() {
            (
                "No vault open",
                "Open a folder to load your Markdown vault.",
            )
        } else if self.notes.is_empty() {
            (
                "This vault is empty",
                "Create your first note to get started.",
            )
        } else {
            (
                "No note open",
                "Pick a note from the explorer, or create a new one.",
            )
        };
        stack::column()
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(theme::layout::space_24()))
            .child(theme.empty_state(glyph::FolderOpen, title, body))
            .child(
                stack::row()
                    .gap(px(theme::layout::space_8()))
                    .pt(px(theme::layout::space_8()))
                    .child(
                        theme
                            .button("New note", ButtonStyle::Prominent, None)
                            .id("empty-new-note")
                            .on_click(cx.listener(|this, _, _, cx| this.add_note(cx))),
                    )
                    .child(
                        theme
                            .button("Open vault", ButtonStyle::Secondary, None)
                            .id("empty-open-vault")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_vault_picker(window, cx)
                            })),
                    )
                    .child(
                        theme
                            .button("Quick switcher", ButtonStyle::Secondary, None)
                            .id("empty-quick-switch")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_switcher(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn inspector(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
        width: f32,
    ) -> AnyElement {
        let note = self.active_note();
        let painter = self.painter;
        // Responsive tab bar: labelled tabs when they fit, icon-only
        // (with tooltips) at narrow widths such as the 250px default,
        // where four labels + close squeezed past the pane edge.
        let icon_only = inspector_icon_only(width);
        // At the responsive floor (~168px) six 32px tab icons plus
        // close overflow the pane; shrink the controls instead of
        // clipping the last tab.
        let control = if width < 210.0 { 22.0 } else { 32.0 };
        let tabs: [(
            RightTab,
            &'static str,
            &'static str,
            &'static [u8],
            Option<&'static str>,
        ); 6] = [
            (
                RightTab::Outline,
                "Outline",
                "inspector-outline",
                glyph::ListTree,
                Some("show-outline"),
            ),
            (
                RightTab::Backlinks,
                "Backlinks",
                "inspector-backlinks",
                glyph::Link2,
                Some("show-backlinks"),
            ),
            (
                RightTab::Links,
                "Links",
                "inspector-links",
                glyph::ArrowRight,
                None,
            ),
            (
                RightTab::Related,
                "Related",
                "inspector-related",
                glyph::Sparkles,
                Some("show-related-notes"),
            ),
            (
                RightTab::Properties,
                "Properties",
                "inspector-properties",
                glyph::Settings2,
                Some("show-properties"),
            ),
            (
                RightTab::Tasks,
                "Tasks",
                "inspector-tasks",
                glyph::ListTodo,
                Some("show-tasks"),
            ),
        ];
        let mut tab_bar = theme
            .tab_bar()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .border_b_0();
        for (tab, label, id, icon, command) in tabs {
            let active = self.right_tab == tab;
            tab_bar = if icon_only {
                tab_bar.child(
                    shell::icon(theme, painter, id, icon, active)
                        .id(id)
                        .w(px(control))
                        .h(px(control))
                        .flex_none()
                        .tooltip({
                            let chord = command
                                .and_then(crate::commands::command)
                                .and_then(|command| {
                                    crate::commands::effective_chord(
                                        command,
                                        &self.hotkey_overrides,
                                    )
                                })
                                .map(|chord| chord.display());
                            move |window, cx| match &chord {
                                Some(chord) => {
                                    Tooltip::with_keystroke(label, chord.clone(), window, cx)
                                }
                                None => Tooltip::text(label, window, cx),
                            }
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.right_tab = tab;
                            this.persist_state(cx);
                            cx.notify();
                        })),
                )
            } else {
                tab_bar.child(theme.tab(label, active).id(id).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.right_tab = tab;
                        this.persist_state(cx);
                        cx.notify();
                    },
                )))
            };
        }
        let tabs_row = shell::bar()
            .h(px(theme::layout::HEIGHT_38))
            .px(px(theme::layout::space_8()))
            .overflow_hidden()
            .child(tab_bar)
            .child(
                shell::icon(theme, painter, "inspector-close", glyph::X, false)
                    .id("inspector-close")
                    .w(px(control))
                    .h(px(control))
                    .flex_none()
                    .tooltip(shell::command_tip(
                        "Close right sidebar",
                        "toggle-right-sidebar",
                        &self.hotkey_overrides,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.right_open = false;
                        this.persist_state(cx);
                        cx.notify();
                    })),
            );
        let body = match note {
            None if self.right_tab == RightTab::Properties => {
                self.all_properties_section(theme, cx)
            }
            // Global tasks needs no active note.
            _ if self.right_tab == RightTab::Tasks => crate::tasks::render_global_panel(
                &cx.entity().downgrade(),
                theme,
                self.all_tasks(),
                crate::tasks::today(),
            ),
            None => shell::hint(
                theme,
                match self.right_tab {
                    RightTab::Outline => "Open a note to see its outline.",
                    RightTab::Backlinks => "Open a note to see its backlinks.",
                    RightTab::Links => "Open a note to see its links.",
                    RightTab::Related => "Open a note to see related notes.",
                    RightTab::Properties => "Open a note to see its properties.",
                    RightTab::Tasks => "No tasks in this vault yet.",
                },
            )
            .into_any_element(),
            Some(note) => match self.right_tab {
                RightTab::Outline => self.outline_panel(note, theme, cx),
                RightTab::Backlinks => self.backlinks_panel(note, theme, cx),
                RightTab::Links => self.links_panel(note, theme, cx),
                RightTab::Related => self.related_panel(note, theme, cx),
                RightTab::Properties => self.properties_panel(note, theme, cx),
                // Handled by the guard arm above; unreachable in practice.
                RightTab::Tasks => crate::tasks::render_global_panel(
                    &cx.entity().downgrade(),
                    theme,
                    self.all_tasks(),
                    crate::tasks::today(),
                ),
            },
        };

        shell::side_pane(theme)
            .w(px(width))
            .flex_none()
            .border_l_1()
            .border_color(theme.border_faint)
            .child(tabs_row)
            .child(
                scroll::pane("bezel-inspector-body", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .p(px(theme::layout::space_6()))
                    .child(body),
            )
            .into_any_element()
    }

    /// The heading the outline highlights: the last heading at or
    /// above the top of the visible page when the note is scrolled,
    /// else the heading the caret sits under. Scroll wins over the
    /// caret because the reader may have scrolled away from it;
    /// at the top of the note the caret is the reader's place.
    pub(super) fn outline_current(
        &self,
        note: usize,
        headings: &[crate::link_intel::Heading],
        cx: &App,
    ) -> Option<usize> {
        let open = self.open.get(&note)?;
        let editor = open.editor.read(cx);
        let scrolled = open.scroll.offset().y < px(-theme::layout::LENGTH_1);
        if scrolled {
            let top = open.scroll.bounds().top() + px(theme::layout::LENGTH_8);
            let by_scroll = headings
                .iter()
                .rev()
                .find(|heading| {
                    editor
                        .layouts()
                        .block_bounds(heading.block)
                        .is_some_and(|bounds| bounds.top() <= top)
                })
                .map(|heading| heading.block);
            if by_scroll.is_some() {
                return by_scroll;
            }
        }
        crate::link_intel::current_heading(headings, editor.selection().head.block)
    }

    /// Fold/unfold one heading in the outline (view state only;
    /// the document's own folds are the editor's).
    pub(super) fn toggle_outline_fold(
        &mut self,
        note: usize,
        block: usize,
        cx: &mut Context<Self>,
    ) {
        if self.outline_folded_note != Some(note) {
            self.outline_folded.clear();
            self.outline_folded_note = Some(note);
        }
        if !self.outline_folded.remove(&block) {
            self.outline_folded.insert(block);
        }
        cx.notify();
    }

    /// The outline's collapse-all: fold every heading that has
    /// children, or unfold all when they already are.
    pub(super) fn toggle_outline_fold_all(
        &mut self,
        note: usize,
        parents: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        let all_folded = self.outline_folded_note == Some(note)
            && parents
                .iter()
                .all(|block| self.outline_folded.contains(block));
        self.outline_folded_note = Some(note);
        self.outline_folded = if all_folded {
            HashSet::new()
        } else {
            parents.into_iter().collect()
        };
        cx.notify();
    }

    pub(super) fn outline_panel(
        &self,
        note: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let headings: Vec<crate::link_intel::Heading> = self
            .outline(note, cx)
            .into_iter()
            .map(|(block, level, text)| crate::link_intel::Heading { block, level, text })
            .collect();
        if headings.is_empty() {
            return theme
                .empty_state(
                    glyph::ListTree,
                    "No headings",
                    "Add a heading (# …) and it will appear here.",
                )
                .into_any_element();
        }
        let query = self.outline_filter.read(cx).content().to_string();
        let folded = if self.outline_folded_note == Some(note) {
            &self.outline_folded
        } else {
            &EMPTY_FOLDS
        };
        let current = self.outline_current(note, &headings, cx);
        let rows = crate::link_intel::outline_rows(&headings, &query, folded, current);
        // Headings a fold-all would fold: those with deeper
        // headings under them.
        let parents: Vec<usize> = headings
            .iter()
            .enumerate()
            .filter(|(at, heading)| {
                headings
                    .get(at + 1)
                    .is_some_and(|next| next.level > heading.level)
            })
            .map(|(_, heading)| heading.block)
            .collect();
        let all_folded = !parents.is_empty() && parents.iter().all(|block| folded.contains(block));
        let mut column = stack::column().gap(px(theme::layout::space_1())).child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_4()))
                .px(px(theme::layout::space_2()))
                .pb(px(theme::layout::space_6()))
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w_0()
                        .child(self.outline_filter.clone()),
                )
                .child(
                    shell::icon(
                        theme,
                        self.painter,
                        "outline-fold-all",
                        glyph::ChevronsDownUp,
                        all_folded,
                    )
                    .id("outline-fold-all")
                    .flex_none()
                    .tooltip(move |window, cx| {
                        Tooltip::text(
                            if all_folded {
                                "Expand all headings"
                            } else {
                                "Collapse all headings"
                            },
                            window,
                            cx,
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_outline_fold_all(note, parents.clone(), cx)
                    })),
                ),
        );
        if !query.trim().is_empty() {
            column = column.child(shell::hint(
                theme,
                format!("{} of {} headings", rows.len(), headings.len()),
            ));
        }
        if rows.is_empty() {
            column = column.child(shell::hint(
                theme,
                format!("No headings match \"{}\"", query.trim()),
            ));
        }
        for row in rows {
            let block = row.heading.block;
            let level = row.heading.level;
            let text = row.heading.text.clone();
            let tooltip = text.clone();
            let heading_text = text.clone();
            let (has_children, is_folded, is_current) = (row.has_children, row.folded, row.current);
            let chevron: AnyElement = if has_children {
                gpui::div()
                    .id(("outline-fold", block))
                    .flex_none()
                    .w(px(theme::layout::WIDTH_16))
                    .h(px(theme::layout::HEIGHT_16))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(theme::corner::radius(4.0)))
                    .cursor_pointer()
                    .hover(|el| el.bg(theme.element_hover))
                    .tooltip(move |window, cx| {
                        Tooltip::text(
                            if is_folded {
                                "Expand section"
                            } else {
                                "Collapse section"
                            },
                            window,
                            cx,
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_outline_fold(note, block, cx);
                    }))
                    .child(
                        theme
                            .icon(if is_folded {
                                glyph::ChevronRight
                            } else {
                                glyph::ChevronDown
                            })
                            .size(crate::ui_tokens::icon_12())
                            .text_color(theme.text_muted),
                    )
                    .into_any_element()
            } else {
                gpui::div()
                    .flex_none()
                    .w(px(theme::layout::WIDTH_16))
                    .into_any_element()
            };
            column = column.child(
                stack::row()
                    .id(("outline", block))
                    .items_center()
                    .gap(px(theme::layout::space_2()))
                    .h(px(theme::layout::HEIGHT_26))
                    .pl(px(theme::layout::space_4()))
                    .pr(px(theme::layout::space_8()))
                    .rounded(px(theme::corner::radius(6.0)))
                    .cursor_pointer()
                    .when(is_current, |row_el| row_el.bg(theme.element_hover))
                    .hover(|el| el.bg(theme.element_hover))
                    .tooltip(move |window, cx| Tooltip::text(tooltip.clone(), window, cx))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.jump_to(block, window, cx)),
                    )
                    // Indent guides, one segment per ancestor level,
                    // like the explorer tree.
                    .children((1..level).map(|_| {
                        gpui::div()
                            .flex_none()
                            .w(px(theme::layout::WIDTH_13))
                            .h(px(theme::layout::HEIGHT_18))
                            .border_l_1()
                            .border_color(theme.border_faint)
                    }))
                    .child(chevron)
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_style(match level {
                                1 => TextStyle::Subheadline,
                                _ => TextStyle::Callout,
                            })
                            .text_color(if is_current {
                                theme.accent
                            } else if text.trim().is_empty() {
                                theme.text_faint
                            } else if level <= 2 {
                                theme.text
                            } else {
                                theme.text_muted
                            })
                            .when(is_current, |label| {
                                label.font_weight(gpui::FontWeight::SEMIBOLD)
                            })
                            .child(if text.trim().is_empty() {
                                "(untitled heading)".to_string()
                            } else {
                                text
                            }),
                    )
                    // Bookmark affordance only on the current row:
                    // on every row it painted a grey icon column
                    // (the "skeleton bars" papercut).
                    .when(is_current, |row_el| {
                        row_el.child(
                            shell::icon(
                                theme,
                                self.painter,
                                format!("outline-bookmark-{block}"),
                                glyph::Bookmark,
                                false,
                            )
                            .id(("outline-bookmark", block))
                            .w(px(theme::layout::WIDTH_24))
                            .h(px(theme::layout::HEIGHT_24))
                            .flex_none()
                            .tooltip(shell::command_tip(
                                "Bookmark this heading",
                                "bookmark-heading",
                                &self.hotkey_overrides,
                            ))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.bookmark_heading(note, &heading_text, cx)
                                },
                            )),
                        )
                    }),
            );
        }
        column.into_any_element()
    }

    /// Linked mentions of `note`, grouped by the linking note:
    /// every line that wikilinks here, from live buffers where a
    /// note is open/dirty and the index otherwise — the same
    /// override rule the Links pane's unlinked mentions use.
    pub(super) fn linked_mentions(
        &self,
        note: usize,
    ) -> Vec<(usize, Vec<crate::link_intel::LinkedContext>)> {
        let Some(current) = self.notes.get(note) else {
            return Vec::new();
        };
        let mut names = vec![current.title.clone()];
        names.extend(self.note_aliases(note));
        let mut groups = Vec::new();
        for source in self.backlinks(note) {
            let Some(other) = self.notes.get(source) else {
                continue;
            };
            let live = self.open.contains_key(&source)
                || self.dirty.contains(&source)
                || other.path.is_none();
            let body: &str = if live {
                &other.source
            } else if let Some(entry) = other.path.as_deref().and_then(|path| self.index.get(path))
            {
                &entry.body
            } else {
                &other.source
            };
            let contexts = crate::link_intel::linked_contexts(body, &names);
            if !contexts.is_empty() {
                groups.push((source, contexts));
            }
        }
        groups
    }

    /// One collapsible sub-header of the backlinks section.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn backlinks_subheader(
        &self,
        id: String,
        label: String,
        collapsed: bool,
        collapsible: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
        toggle: fn(&mut Self, &mut Context<Self>),
    ) -> AnyElement {
        let row = stack::row()
            .id(gpui::ElementId::Name(id.into()))
            .items_center()
            .gap(px(theme::layout::space_4()))
            .px(px(theme::layout::space_6()))
            .pt(px(theme::layout::space_10()))
            .pb(px(theme::layout::space_4()))
            .child(
                theme
                    .icon(if collapsed && collapsible {
                        glyph::ChevronRight
                    } else {
                        glyph::ChevronDown
                    })
                    .size(crate::ui_tokens::icon_12())
                    .text_color(theme.text_muted),
            )
            .child(shell::text(TextStyle::Callout, theme.text, label));
        if collapsible {
            row.cursor_pointer()
                .hover(|el| el.bg(theme.element_hover))
                .tooltip(move |window, cx| {
                    Tooltip::text(if collapsed { "Expand" } else { "Collapse" }, window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| toggle(this, cx)))
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    /// Linked + unlinked mention rows for `note` — the body of the
    /// in-document section and of the Backlinks pane, so the two
    /// can never disagree. `suffix` keeps element ids apart when
    /// both panes show the same note. Rows are capped for paint;
    /// the headers always carry the true counts.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn backlink_rows(
        &self,
        note: usize,
        suffix: &str,
        collapsible: bool,
        linked: &[(usize, Vec<crate::link_intel::LinkedContext>)],
        data: &LinksData,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const MAX_ROWS: usize = 100;
        let linked_total: usize = linked.iter().map(|(_, rows)| rows.len()).sum();
        let mut column = stack::column().gap(px(theme::layout::space_1()));

        column = column.child(self.backlinks_subheader(
            format!("backlinks-linked-{suffix}"),
            format!("Linked mentions · {linked_total}"),
            self.backlinks_doc_linked_collapsed,
            collapsible,
            theme,
            cx,
            |this, cx| {
                this.backlinks_doc_linked_collapsed = !this.backlinks_doc_linked_collapsed;
                cx.notify();
            },
        ));
        if !(collapsible && self.backlinks_doc_linked_collapsed) {
            if linked.is_empty() {
                column = column.child(shell::hint(theme, "No notes link here yet."));
            }
            let mut shown = 0;
            for (source, contexts) in linked {
                if shown >= MAX_ROWS {
                    break;
                }
                let source = *source;
                column = column.child(
                    shell::item(
                        theme,
                        gpui::ElementId::Name(format!("backlink-source-{suffix}-{source}").into()),
                    )
                    .h(px(shell::TREE_ROW))
                    .gap(px(theme::layout::space_6()))
                    .px(px(theme::layout::space_6()))
                    .child(
                        theme
                            .icon(glyph::FileText)
                            .size(crate::ui_tokens::icon_14())
                            .text_color(theme.text_muted),
                    )
                    .child(shell::line(theme, self.notes[source].title.clone()))
                    .child(shell::text(
                        TextStyle::Caption,
                        theme.text_faint,
                        format!("{}", contexts.len()),
                    ))
                    .tooltip(|window, cx| Tooltip::text("Open note", window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.show(source, cx))),
                );
                for context in contexts {
                    if shown >= MAX_ROWS {
                        break;
                    }
                    shown += 1;
                    let source_title = self.notes[source].title.clone();
                    let line = context.line;
                    column = column.child(
                        shell::item(
                            theme,
                            gpui::ElementId::Name(
                                format!("backlink-context-{suffix}-{source}-{line}").into(),
                            ),
                        )
                        .h(px(shell::TREE_ROW))
                        .pl(px(theme::layout::space_26()))
                        .pr(px(theme::layout::space_6()))
                        .child(shell::line(theme, context.context.clone()))
                        .tooltip(move |window, cx| {
                            Tooltip::text(format!("Line {line} in {source_title}"), window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.show(source, cx))),
                    );
                }
            }
            if linked_total > shown {
                column = column.child(shell::hint(
                    theme,
                    format!("Showing the first {shown} of {linked_total} linked mentions."),
                ));
            }
        }

        column = column.child(self.backlinks_subheader(
            format!("backlinks-unlinked-{suffix}"),
            format!("Unlinked mentions · {}", data.mentions_total),
            self.backlinks_doc_unlinked_collapsed,
            collapsible,
            theme,
            cx,
            |this, cx| {
                this.backlinks_doc_unlinked_collapsed = !this.backlinks_doc_unlinked_collapsed;
                cx.notify();
            },
        ));
        if !(collapsible && self.backlinks_doc_unlinked_collapsed) {
            if data.mentions.is_empty() {
                column = column.child(shell::hint(theme, "No unlinked mentions of this note."));
            }
            let mut last_source: Option<usize> = None;
            for (row, mention_row) in data.mentions.iter().take(MAX_ROWS).enumerate() {
                let source = mention_row.source;
                if last_source != Some(source) {
                    last_source = Some(source);
                    let count = data
                        .mentions
                        .iter()
                        .filter(|other| other.source == source)
                        .count();
                    column = column.child(
                        shell::item(
                            theme,
                            gpui::ElementId::Name(
                                format!("backlink-mention-source-{suffix}-{source}").into(),
                            ),
                        )
                        .h(px(shell::TREE_ROW))
                        .gap(px(theme::layout::space_6()))
                        .px(px(theme::layout::space_6()))
                        .child(
                            theme
                                .icon(glyph::FileText)
                                .size(crate::ui_tokens::icon_14())
                                .text_color(theme.text_muted),
                        )
                        .child(shell::line(theme, self.notes[source].title.clone()))
                        .child(shell::text(
                            TextStyle::Caption,
                            theme.text_faint,
                            format!("{count}"),
                        ))
                        .tooltip(|window, cx| Tooltip::text("Open note", window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| this.show(source, cx))),
                    );
                }
                let mention = mention_row.mention.clone();
                let matched = mention.matched.clone();
                let start = mention.start;
                let source_title = self.notes[source].title.clone();
                column = column.child(
                    stack::row()
                        .items_center()
                        .gap(px(theme::layout::space_4()))
                        .pl(px(theme::layout::space_20()))
                        .pr(px(theme::layout::space_2()))
                        .child(
                            shell::item(
                                theme,
                                gpui::ElementId::Name(
                                    format!("backlink-mention-{suffix}-{row}").into(),
                                ),
                            )
                            .flex_1()
                            .min_w_0()
                            .h(px(shell::TREE_ROW))
                            .px(px(theme::layout::space_6()))
                            .child(shell::line(theme, mention.context.clone()))
                            .tooltip(move |window, cx| {
                                Tooltip::text(
                                    format!("Line {} in {source_title}", mention.line),
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.show(source, cx))),
                        )
                        .child(
                            theme
                                .button("Link", ButtonStyle::Secondary, None)
                                .id(gpui::ElementId::Name(
                                    format!("backlink-mention-link-{suffix}-{row}").into(),
                                ))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Turn this mention into a link", window, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.linkify_mention(note, source, start, matched.clone(), cx)
                                })),
                        ),
                );
            }
            if data.mentions_total > MAX_ROWS {
                column = column.child(shell::hint(
                    theme,
                    format!(
                        "Showing the first {MAX_ROWS} of {} unlinked mentions.",
                        data.mentions_total
                    ),
                ));
            }
        }
        column.into_any_element()
    }

    /// The embedded backlinks section at a note's end (Obsidian's
    /// "Backlinks in document"): a collapsible header carrying the
    /// counts, then linked and unlinked mentions. Painted only
    /// when the setting is on (see `document`).
    pub(super) fn backlinks_in_document_section(
        &self,
        note: usize,
        alt_editor: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let suffix = if alt_editor { "doc-alt" } else { "doc" };
        let linked = self.linked_mentions(note);
        let linked_total: usize = linked.iter().map(|(_, rows)| rows.len()).sum();
        let data = self.links_data(note);
        let unlinked_total = data.mentions_total;
        let collapsed = self.backlinks_doc_collapsed;
        let mut section = stack::column()
            .mt(px(theme::layout::space_36()))
            .pt(px(theme::layout::space_14()))
            .border_t_1()
            .border_color(theme.border_faint)
            .child(
                stack::row()
                    .id(gpui::ElementId::Name(
                        format!("backlinks-in-document-{suffix}").into(),
                    ))
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .px(px(theme::layout::space_6()))
                    .py(px(theme::layout::space_4()))
                    .rounded(px(theme::corner::radius(6.0)))
                    .cursor_pointer()
                    .hover(|el| el.bg(theme.element_hover))
                    .tooltip(move |window, cx| {
                        Tooltip::text(
                            if collapsed {
                                "Expand backlinks"
                            } else {
                                "Collapse backlinks"
                            },
                            window,
                            cx,
                        )
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.backlinks_doc_collapsed = !this.backlinks_doc_collapsed;
                        cx.notify();
                    }))
                    .child(
                        theme
                            .icon(if collapsed {
                                glyph::ChevronRight
                            } else {
                                glyph::ChevronDown
                            })
                            .size(crate::ui_tokens::icon_14())
                            .text_color(theme.text_muted),
                    )
                    .child(
                        theme
                            .icon(glyph::Link2)
                            .size(crate::ui_tokens::icon_14())
                            .text_color(theme.text_muted),
                    )
                    .child(shell::text(
                        TextStyle::Subheadline,
                        theme.text,
                        crate::link_intel::backlinks_header(linked_total, unlinked_total),
                    )),
            );
        if !collapsed {
            if self.index_building {
                section = section.child(shell::hint(
                    theme,
                    "Indexing the vault — mentions may be incomplete.",
                ));
            }
            section =
                section.child(self.backlink_rows(note, suffix, true, &linked, &data, theme, cx));
        }
        section.into_any_element()
    }

    pub(super) fn backlinks_panel(
        &self,
        note: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The pane and the in-document section paint the same rows;
        // the pane's are never collapsed away.
        let linked = self.linked_mentions(note);
        let data = self.links_data(note);
        self.backlink_rows(note, "pane", false, &linked, &data, theme, cx)
    }
}

#[cfg(test)]
mod editor_layout_tests {
    use super::{
        DocumentColumn, document_column, document_pads, editor_column_layout, stacked_column_width,
    };
    use crate::reading::ViewMode;
    use crate::settings::EditorAlignment;

    #[test]
    fn source_mode_starts_at_the_left_edge_like_a_code_editor() {
        // MD 2026-12-23: source lines + gutter sat in the centred
        // readable column; they belong at the pane's left edge,
        // full width, readable length and alignment aside.
        for alignment in [EditorAlignment::Left, EditorAlignment::Centered] {
            assert_eq!(
                document_column(true, alignment, ViewMode::Source),
                DocumentColumn::FullWidth(12.0)
            );
            assert_eq!(
                document_column(false, alignment, ViewMode::Source),
                DocumentColumn::FullWidth(12.0)
            );
        }
    }

    #[test]
    fn reading_faces_follow_the_alignment_setting() {
        // Left by default (MD 2026-12-23); centred only on
        // request; readable-off is full width either way.
        for mode in [ViewMode::Blocks, ViewMode::LivePreview, ViewMode::Reading] {
            assert_eq!(
                document_column(true, EditorAlignment::default(), mode),
                DocumentColumn::LeftReadable
            );
            assert_eq!(
                document_column(true, EditorAlignment::Centered, mode),
                DocumentColumn::CenteredReadable
            );
            assert_eq!(
                document_column(false, EditorAlignment::Left, mode),
                DocumentColumn::FullWidth(24.0)
            );
            assert_eq!(
                document_column(false, EditorAlignment::Centered, mode),
                DocumentColumn::FullWidth(24.0)
            );
        }
    }

    #[test]
    fn focus_mode_never_pads_the_top() {
        // MD 2026-12-23: the 420px focus top pad left line 1
        // mid-pane under a huge gap. Top stays 16px in every
        // mode; only the bottom grows so the last line can
        // centre. Reading never gets focus pads.
        assert_eq!(document_pads(true, false), (16.0, 420.0));
        assert_eq!(document_pads(false, false), (16.0, 120.0));
        assert_eq!(document_pads(true, true), (16.0, 120.0));
    }

    #[test]
    fn single_stacked_column_fills_the_pane() {
        // MD 2026-12-22: one stacked tab in a wide pane was a
        // 440px strip with dead space to its right.
        assert_eq!(stacked_column_width(1910.0, 1), 1910.0);
        assert_eq!(stacked_column_width(1910.0, 2), 955.0);
    }

    #[test]
    fn many_stacked_columns_keep_the_minimum_and_scroll() {
        assert_eq!(stacked_column_width(1910.0, 32), 440.0);
        assert_eq!(stacked_column_width(800.0, 2), 440.0);
    }

    #[test]
    fn editor_column_starts_left_by_default() {
        // MD 2026-12-23: left is the default alignment; centred is
        // opt-in, and readable-off is full width from the left.
        assert_eq!(EditorAlignment::default(), EditorAlignment::Left);
        assert_eq!(
            editor_column_layout(true, EditorAlignment::default()),
            DocumentColumn::LeftReadable
        );
        assert_eq!(
            editor_column_layout(true, EditorAlignment::Centered),
            DocumentColumn::CenteredReadable
        );
        assert_eq!(
            editor_column_layout(false, EditorAlignment::Left),
            DocumentColumn::FullWidth(24.0)
        );
        assert_eq!(
            editor_column_layout(false, EditorAlignment::Centered),
            DocumentColumn::FullWidth(24.0)
        );
    }

    #[test]
    fn first_frame_without_bounds_uses_the_minimum() {
        assert_eq!(stacked_column_width(0.0, 1), 440.0);
        assert_eq!(stacked_column_width(1910.0, 0), 440.0);
    }
}
