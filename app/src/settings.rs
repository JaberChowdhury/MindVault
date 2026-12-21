//! Obsidian-style settings modal: left category nav, right content pane.

use gpui::{AnyElement, Context, SharedString, Window, prelude::*, px};
use theme::{Appearance, Theme};
use ui::icons::glyph;
use ui::scroll::{self, Axes};
use ui::stack;
use ui::widgets::Controls;

use crate::app::NotesApp;
use crate::shell;
use crate::themes;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Editor,
    Appearance,
    Templates,
    Linter,
    Hotkeys,
    About,
}

impl SettingsTab {
    pub const ALL: [Self; 7] = [
        Self::General,
        Self::Editor,
        Self::Appearance,
        Self::Templates,
        Self::Linter,
        Self::Hotkeys,
        Self::About,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Editor => "Editor",
            Self::Appearance => "Appearance",
            Self::Templates => "Templates",
            Self::Linter => "Linter",
            Self::Hotkeys => "Hotkeys",
            Self::About => "About",
        }
    }

    pub fn icon(self) -> &'static [u8] {
        match self {
            Self::General => glyph::Settings2,
            Self::Editor => glyph::SquarePen,
            Self::Appearance => glyph::Palette,
            Self::Templates => glyph::CopyPlus,
            Self::Linter => glyph::Sparkles,
            Self::Hotkeys => glyph::Command,
            Self::About => glyph::Info,
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::General => "Configure vault behavior and basics.",
            Self::Editor => "Configure how notes are edited and displayed.",
            Self::Appearance => "Choose themes and visual preferences.",
            Self::Templates => "Templates folder and periodic (daily/weekly/…) notes.",
            Self::Linter => "Format-on-save and per-rule formatting for this vault.",
            Self::Hotkeys => "Keyboard shortcuts.",
            Self::About => "Version and app information.",
        }
    }
}

pub struct SettingsState {
    pub open: bool,
    pub tab: SettingsTab,
    pub glass_opacity: u8,
    pub autosave_enabled: bool,
    /// Developer performance overlay (see `perf.rs`). Persisted in
    /// the global state; written through on toggle.
    pub show_stats: bool,
    pub git_integration_enabled: bool,
    pub diff_view_mode: String,
    pub diff_show_commits: bool,
    /// Folder inside the vault where pasted/dropped images are stored,
    /// relative to the vault root (see `attachments.rs`).
    pub attachments_folder: String,
    /// MCP server master switch for the open vault (per-vault,
    /// persisted in `.mindvault/state.json`; off by default). See
    /// `mcp.rs` / `docs/mcp.md`.
    /// Git auto-commit for the open vault (per-vault, off by
    /// default; see `git.rs` / `git_panel.rs`).
    pub git_auto_commit: crate::git::GitAutoCommitSettings,
    pub mcp_enabled: bool,
    /// MCP write capability for the open vault; only takes effect
    /// while `mcp_enabled` is on.
    pub mcp_allow_write: bool,
    /// Search panel: snippet context under results (global,
    /// write-through; see `search.rs`).
    pub search_show_context: bool,
    /// Search panel: sort by title instead of BM25 relevance.
    pub search_sort_title: bool,
    /// Folder inside the vault where new drawings are created,
    /// relative to the vault root (see `excalidraw.rs`). Per vault,
    /// written through on edit like the attachments folder.
    pub drawings_folder: String,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            open: false,
            tab: SettingsTab::Appearance,
            glass_opacity: 65,
            autosave_enabled: true,
            show_stats: false,
            git_integration_enabled: true,
            diff_view_mode: "split".to_string(),
            diff_show_commits: true,
            attachments_folder: crate::attachments::DEFAULT_FOLDER.to_string(),
            git_auto_commit: crate::git::GitAutoCommitSettings::default(),
            mcp_enabled: false,
            mcp_allow_write: false,
            search_show_context: true,
            search_sort_title: false,
            drawings_folder: crate::excalidraw::DEFAULT_FOLDER.to_string(),
        }
    }
}

pub fn render(app: &NotesApp, theme: &Theme, window: &mut Window, cx: &mut Context<NotesApp>) -> AnyElement {
    let painter = app.painter();
    let active = app.settings().tab;

    let mut nav = stack::column()
        .flex_none()
        .w(px(240.0))
        .h_full()
        .bg(theme.sidebar_bg())
        .border_r_1()
        .border_color(theme.border_faint)
        .p(px(12.0))
        .gap(px(4.0))
        .child(
            gpui::div()
                .px(px(8.0))
                .py(px(10.0))
                .text_color(theme.text)
                .text_size(px(18.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Settings"),
        )
        .child(section_label(theme, "Options"));

    for tab in SettingsTab::ALL {
        nav = nav.child(nav_item(theme, painter, tab, active == tab, cx));
    }

    let content = stack::column()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(theme.content_bg())
        .child(content_header(theme, active, painter, cx))
        .child(
            scroll::pane("settings-content", Axes::Vertical)
                .flex_1()
                .min_h_0()
                .child(content_body(app, theme, active, window, cx)),
        );

    // Cap the card to the window: a fixed 980x700 card clipped its
    // close affordances and content in small windows (scenario audit).
    let viewport = window.viewport_size();
    let card = stack::row()
        .w(px(980.0_f32.min((f32::from(viewport.width) - 32.0).max(320.0))))
        .max_w(px(980.0))
        .h(px(700.0_f32.min((f32::from(viewport.height) - 32.0).max(320.0))))
        .max_h(px(700.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .bg(theme.surface_overlay)
        .child(nav)
        .child(content);

    gpui::div()
        .id("settings-overlay")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.scrim())
        .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
            this.close_settings(cx);
        }))
        .on_scroll(cx.listener(|_, _, _, cx| {
            cx.stop_propagation();
        }))
        .child(
            gpui::div()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(card),
        )
        .into_any_element()
}

fn section_label(theme: &Theme, label: &str) -> AnyElement {
    gpui::div()
        .px(px(8.0))
        .pt(px(10.0))
        .pb(px(4.0))
        .text_size(px(11.0))
        .text_color(theme.text_faint)
        .child(label.to_uppercase())
        .into_any_element()
}

fn nav_item(theme: &Theme, _painter: motion::Painter, tab: SettingsTab, active: bool, cx: &mut Context<NotesApp>) -> AnyElement {
    let hover = theme.element_hover;
    let bg = if active { theme.element_active } else { gpui::transparent_black() };
    let text = if active { theme.text } else { theme.text_muted };
    let icon_color = if active { theme.text } else { theme.text_muted };
    gpui::div()
        .id(SharedString::from(format!("settings-tab-{}", tab.name())))
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(32.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .bg(bg)
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.set_settings_tab(tab, cx);
        }))
        .child(ui::icons::icon(tab.icon()).size(px(14.0)).text_color(icon_color))
        .child(gpui::div().text_size(px(13.0)).text_color(text).child(tab.name()))
        .into_any_element()
}

fn content_header(theme: &Theme, tab: SettingsTab, painter: motion::Painter, cx: &mut Context<NotesApp>) -> AnyElement {
    stack::row()
        .flex_none()
        .w_full()
        .px(px(28.0))
        .pt(px(22.0))
        .pb(px(16.0))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            stack::column()
                .gap(px(4.0))
                .child(gpui::div().text_size(px(24.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text).child(tab.name()))
                .child(gpui::div().text_size(px(13.0)).text_color(theme.text_muted).child(tab.description())),
        )
        .child(gpui::div().flex_1())
        .child(
            shell::icon(theme, painter, "settings-close", glyph::X, false)
                .id("settings-close")
                .tooltip(|window, cx| ui::tooltip::Tooltip::text("Close settings", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.close_settings(cx))),
        )
        .into_any_element()
}

fn content_body(app: &NotesApp, theme: &Theme, tab: SettingsTab, window: &Window, cx: &mut Context<NotesApp>) -> AnyElement {
    let body = match tab {
        SettingsTab::Appearance => appearance_tab(app, theme, cx),
        SettingsTab::General => general_tab(app, theme, cx),
        SettingsTab::Editor => editor_tab(app, theme, cx),
        SettingsTab::Templates => templates_tab(app, theme, cx),
        SettingsTab::Linter => crate::linter::settings_section(app, theme, cx),
        SettingsTab::Hotkeys => crate::commands::render_hotkeys(app, theme, window, cx),
        SettingsTab::About => about_tab(theme),
    };
    stack::column().p(px(28.0)).gap(px(8.0)).child(body).into_any_element()
}

fn appearance_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use ui::widgets::{Controls as _, SliderDrag, slider_fraction};

    let mut col = stack::column().gap(px(8.0));

    col = col.child(theme_editor(app, theme, cx));

    col = col
        .child(group_title(theme, "Color scheme"))
        .child(setting_row(
            theme,
            "Base color scheme",
            "Choose how the app follows light or dark appearance.",
            mode_control(theme, cx),
        ));

    // Glass opacity slider
    let selected_is_glass = app.theme_name().contains("Glass");
    let opacity = app.settings().glass_opacity as f32 / 100.0;
    let slider_id: gpui::ElementId = "glass-opacity-slider".into();
    let mut slider = theme.slider(opacity)
        .id(slider_id.clone())
        .w(px(220.0));
    if selected_is_glass {
        slider = slider
            .on_drag(SliderDrag(slider_id), |_, _, _, cx| cx.new(|_| gpui::Empty))
            .on_drag_move(cx.listener(move |this, event: &gpui::DragMoveEvent<SliderDrag>, window, cx| {
                let Some(f) = slider_fraction(event, "glass-opacity-slider", cx) else { return; };
                let pct = (f * 100.0).round().clamp(0.0, 100.0) as u8;
                this.set_glass_opacity(pct, window, cx);
            }));
    } else {
        slider = slider.opacity(0.45).cursor_not_allowed();
    }

    let slider_row = stack::row()
        .items_center()
        .gap(px(12.0))
        .child(slider)
        .child(gpui::div().text_size(px(12.0)).text_color(theme.text_muted).child(format!("{}%", app.settings().glass_opacity)));

    col = col
        .child(group_title(theme, "Glass opacity"))
        .child(setting_row(
            theme,
            "Glass intensity",
            if selected_is_glass { "Adjust glass effect (0 = solid, 100 = most transparent)." } else { "Select a Glass theme to enable this slider." },
            slider_row.into_any_element(),
        ));

    col = col
        .child(group_title(theme, "Themes"))
        .child(gpui::div().text_size(px(12.0)).text_color(theme.text_muted).child("Bezel themes + DBDelve themes (normal / glass)."));

    // 2-column grid: normal | glass
    let mut grid = gpui::div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .pt(px(6.0));

    // group by (family, appearance) preserving order
    let mut seen: Vec<(String, Appearance)> = Vec::new();
    for def in themes::all() {
        let key = (def.family.to_string(), def.appearance);
        if !seen.contains(&key) { seen.push(key); }
    }

    for (family, appearance) in seen {
        let normal = themes::all().iter().find(|d| d.family == family && d.appearance == appearance && !d.glass).copied();
        let glass = themes::all().iter().find(|d| d.family == family && d.appearance == appearance && d.glass).copied();
        let mut row = gpui::div().flex().gap(px(8.0)).w_full();
        if let Some(def) = normal {
            row = row.child(theme_card(app, theme, def, cx));
        } else {
            row = row.child(gpui::div().flex_1());
        }
        if let Some(def) = glass {
            row = row.child(theme_card(app, theme, def, cx));
        } else {
            row = row.child(gpui::div().flex_1());
        }
        grid = grid.child(row);
    }

    col.child(grid).into_any_element()
}

// ---- custom theme editor ----------------------------------------------------
//
// Style Settings-style controls over the selected family: Brand
// tint/accent sliders, exact colours via ui::color::ColorPicker,
// radius/font-size/line-width, and named saved themes with JSON
// import/export. Every control writes through immediately (live
// preview + persisted global state); see `themes.rs`.

fn theme_editor(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use themes::range;

    let custom = app.custom_theme();
    let mut col = stack::column().gap(px(4.0));
    col = col.child(group_title(theme, "Custom theme")).child(
        gpui::div()
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .child(match app.active_custom_theme() {
                Some(name) => format!(
                    "\u{201c}{name}\u{201d} on {}. Every change previews live and is saved immediately.",
                    app.theme_name()
                ),
                None if custom.is_default() => format!(
                    "{} family default. Move a slider or pick a colour to customise; \
                     every change previews live and is saved immediately.",
                    app.theme_name()
                ),
                None => format!(
                    "Unsaved overrides on {}. Every change previews live and is saved immediately.",
                    app.theme_name()
                ),
            }),
    );

    // Save under a name.
    col = col.child(
        stack::row()
            .items_center()
            .gap(px(8.0))
            .py(px(4.0))
            .child(gpui::div().w(px(240.0)).child(app.theme_name_field()))
            .child(action_button(
                theme,
                "theme-save",
                "Save theme",
                cx.listener(|this, _, _, cx| this.save_custom_theme(cx)),
            ))
            .child(action_button(
                theme,
                "theme-export",
                "Export JSON\u{2026}",
                cx.listener(|this, _, _, cx| this.export_custom_theme(cx)),
            ))
            .child(action_button(
                theme,
                "theme-import",
                "Import JSON\u{2026}",
                cx.listener(|this, _, _, cx| this.import_custom_theme(cx)),
            ))
            .child(action_button(
                theme,
                "theme-reset",
                "Reset to family default",
                cx.listener(|this, _, _, cx| this.reset_custom_theme(cx)),
            )),
    );

    // Saved themes: load / delete.
    for saved in app.saved_themes() {
        let name = saved.name.clone();
        let load_name = name.clone();
        let delete_name = name.clone();
        let active = app.active_custom_theme() == Some(name.as_str());
        // Preview tokens from the saved theme itself, so a theme
        // defined by sliders (no exact colours) still swatches true.
        let preview = themes::find_def(&saved.base_theme)
            .map(|def| themes::build_custom(&def, saved.glass_opacity, saved));
        let (preview_bg, preview_accent, preview_text) = match &preview {
            Some(preview) => (preview.bg, preview.accent, preview.text),
            None => (theme.bg, theme.accent, theme.text),
        };
        let swatch = |hex: &Option<String>, fallback: gpui::Hsla| {
            let color = hex
                .as_deref()
                .and_then(themes::parse_hex)
                .unwrap_or(fallback);
            gpui::div()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(4.0))
                .bg(color)
                .border_1()
                .border_color(theme.border_faint)
        };
        col = col.child(
            stack::row()
                .items_center()
                .gap(px(8.0))
                .py(px(4.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(if active { theme.accent } else { theme.border_faint })
                .child(swatch(&saved.background_color, preview_bg))
                .child(swatch(&saved.accent_color, preview_accent))
                .child(swatch(&saved.text_color, preview_text))
                .child(
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .child(
                            gpui::div()
                                .text_size(px(13.0))
                                .text_color(theme.text)
                                .child(name.clone()),
                        )
                        .child(
                            gpui::div()
                                .text_size(px(11.0))
                                .text_color(theme.text_faint)
                                .child(if saved.base_theme.is_empty() {
                                    "Current family".to_string()
                                } else {
                                    saved.base_theme.clone()
                                }),
                        ),
                )
                .child(small_button(
                    theme,
                    SharedString::from(format!("theme-load-{name}")),
                    if active { "Active" } else { "Load" },
                    active,
                    cx.listener(move |this, _, _, cx| this.load_saved_theme(&load_name, cx)),
                ))
                .child(small_button(
                    theme,
                    SharedString::from(format!("theme-delete-{name}")),
                    "Delete",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.delete_saved_theme(&delete_name, cx)
                    }),
                )),
        );
    }
    if let Some(message) = app.theme_message() {
        col = col.child(
            gpui::div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(message.to_string()),
        );
    }

    // Brand base-colour presets (theme::BASE_COLORS).
    let mut presets = stack::row().items_center().gap(px(6.0)).py(px(4.0)).child(
        gpui::div()
            .w(px(180.0))
            .text_size(px(13.0))
            .text_color(theme.text)
            .child("Base colour"),
    );
    for (label, tint) in theme::BASE_COLORS {
        let selected = (custom.tint_hue - tint.hue).abs() < 0.01
            && (custom.tint_chroma - tint.chroma).abs() < 0.001;
        presets = presets.child(small_button(
            theme,
            SharedString::from(format!("theme-base-{label}")),
            label,
            selected,
            cx.listener(move |this, _, _, cx| {
                this.update_custom_theme(cx, |c| {
                    c.tint_hue = tint.hue;
                    c.tint_chroma = tint.chroma;
                });
            }),
        ));
    }
    col = col.child(presets);

    col = col
        .child(theme_slider(
            theme,
            "theme-tint-hue",
            "Tint hue",
            custom.tint_hue / 360.0,
            format!("{:.0}\u{b0}", custom.tint_hue),
            cx,
            |this, f, cx| this.update_custom_theme(cx, |c| c.tint_hue = f * 360.0),
        ))
        .child(theme_slider(
            theme,
            "theme-tint-chroma",
            "Tint strength",
            custom.tint_chroma / range::TINT_CHROMA_MAX,
            format!("{:.3}", custom.tint_chroma),
            cx,
            |this, f, cx| {
                this.update_custom_theme(cx, |c| c.tint_chroma = f * range::TINT_CHROMA_MAX)
            },
        ))
        .child(theme_slider(
            theme,
            "theme-accent-hue",
            "Accent hue",
            custom.accent_hue / 360.0,
            format!("{:.0}\u{b0}", custom.accent_hue),
            cx,
            |this, f, cx| this.update_custom_theme(cx, |c| c.accent_hue = f * 360.0),
        ))
        .child(theme_slider(
            theme,
            "theme-accent-chroma",
            "Accent strength",
            custom.accent_chroma / range::ACCENT_CHROMA_MAX,
            format!("{:.3}", custom.accent_chroma),
            cx,
            |this, f, cx| {
                this.update_custom_theme(cx, |c| {
                    c.accent_chroma = f * range::ACCENT_CHROMA_MAX
                })
            },
        ));

    for slot in themes::ColorSlot::ALL {
        col = col.child(color_row(app, theme, slot, cx));
    }

    col.child(theme_slider(
        theme,
        "theme-radius",
        "Corner radius",
        (custom.radius - range::RADIUS.0) / (range::RADIUS.1 - range::RADIUS.0),
        format!("{:.0}px", custom.radius),
        cx,
        |this, f, cx| {
            this.update_custom_theme(cx, |c| {
                c.radius = (range::RADIUS.0 + f * (range::RADIUS.1 - range::RADIUS.0)).round()
            })
        },
    ))
    .child(theme_slider(
        theme,
        "theme-font-size",
        "Font size",
        (custom.font_size - range::FONT_SIZE.0) / (range::FONT_SIZE.1 - range::FONT_SIZE.0),
        format!("{:.1}pt", custom.font_size),
        cx,
        |this, f, cx| {
            this.update_custom_theme(cx, |c| {
                c.font_size =
                    ((range::FONT_SIZE.0 + f * (range::FONT_SIZE.1 - range::FONT_SIZE.0)) * 2.0)
                        .round()
                        / 2.0
            })
        },
    ))
    .child(theme_slider(
        theme,
        "theme-line-width",
        "Line width",
        (custom.line_width - range::LINE_WIDTH.0) / (range::LINE_WIDTH.1 - range::LINE_WIDTH.0),
        format!("{:.0}px", custom.line_width),
        cx,
        |this, f, cx| {
            this.update_custom_theme(cx, |c| {
                c.line_width =
                    ((range::LINE_WIDTH.0 + f * (range::LINE_WIDTH.1 - range::LINE_WIDTH.0))
                        / 10.0)
                        .round()
                        * 10.0
            })
        },
    ))
    .child(
        gpui::div()
            .text_size(px(11.0))
            .text_color(theme.text_faint)
            .child(
                "Line width caps the editor column while Readable line length is on \
                 (Editor tab). An exact colour wins over its hue/strength sliders.",
            ),
    )
    .into_any_element()
}

fn theme_slider(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
    fraction: f32,
    value: String,
    cx: &mut Context<NotesApp>,
    on_fraction: impl Fn(&mut NotesApp, f32, &mut Context<NotesApp>) + 'static,
) -> AnyElement {
    use ui::widgets::{Controls as _, SliderDrag, slider_fraction};

    let slider_id: gpui::ElementId = id.into();
    let slider = theme
        .slider(fraction.clamp(0.0, 1.0))
        .id(slider_id.clone())
        .w(px(220.0))
        .on_drag(SliderDrag(slider_id), |_, _, _, cx| cx.new(|_| gpui::Empty))
        .on_drag_move(cx.listener(move |this, event: &gpui::DragMoveEvent<SliderDrag>, _, cx| {
            let Some(f) = slider_fraction(event, id, cx) else { return };
            on_fraction(this, f, cx);
        }));
    stack::row()
        .items_center()
        .gap(px(12.0))
        .py(px(5.0))
        .child(
            gpui::div()
                .w(px(180.0))
                .text_size(px(13.0))
                .text_color(theme.text)
                .child(label),
        )
        .child(slider)
        .child(
            gpui::div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(value),
        )
        .into_any_element()
}

/// One exact-colour slot: swatch + hex, opens the Bezel
/// `ColorPicker` inline; Clear returns to sliders/family.
fn color_row(
    app: &NotesApp,
    theme: &Theme,
    slot: themes::ColorSlot,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let override_hex = app.custom_theme().color(slot).map(str::to_string);
    let effective = override_hex
        .as_deref()
        .and_then(themes::parse_hex)
        .unwrap_or(match slot {
            themes::ColorSlot::Accent => theme.accent,
            themes::ColorSlot::Background => theme.bg,
            themes::ColorSlot::Text => theme.text,
        });
    let open = app.theme_open_slot() == Some(slot);
    let hover = theme.element_hover;
    let mut col = stack::column().gap(px(6.0)).child(
        stack::row()
            .items_center()
            .gap(px(12.0))
            .py(px(5.0))
            .child(
                gpui::div()
                    .w(px(180.0))
                    .text_size(px(13.0))
                    .text_color(theme.text)
                    .child(slot.label()),
            )
            .child(
                gpui::div()
                    .id(SharedString::from(format!("theme-color-{}", slot.id())))
                    .w(px(44.0))
                    .h(px(24.0))
                    .rounded(px(6.0))
                    .bg(effective)
                    .border_1()
                    .border_color(if open { theme.accent } else { theme.border })
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_color_picker(slot, cx)
                    })),
            )
            .child(
                gpui::div()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(override_hex.clone().unwrap_or_else(|| "Family default".into())),
            )
            .when(override_hex.is_some(), |row| {
                row.child(small_button(
                    theme,
                    SharedString::from(format!("theme-color-clear-{}", slot.id())),
                    "Clear",
                    false,
                    cx.listener(move |this, _, _, cx| this.set_custom_color(slot, None, cx)),
                ))
            }),
    );
    if open {
        col = col.child(
            gpui::div()
                .w(px(320.0))
                .p(px(12.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(theme.border_faint)
                .bg(theme.surface_card)
                .child(app.theme_picker(slot)),
        );
    }
    col.into_any_element()
}

fn small_button(
    theme: &Theme,
    id: SharedString,
    label: &str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(id)
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .bg(if active { theme.accent } else { theme.surface_raised })
        .border_1()
        .border_color(theme.border_faint)
        .text_size(px(12.0))
        .text_color(if active { theme.on_accent } else { theme.text })
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .on_click(on_click)
        .child(label.to_string())
        .into_any_element()
}

fn theme_card(app: &NotesApp, theme: &Theme, def: themes::ThemeDef, cx: &mut Context<NotesApp>) -> AnyElement {
    let name = def.name;
    let active = app.theme_name() == name;
    let preview = if active {
        themes::build_custom(&def, app.settings().glass_opacity, app.custom_theme())
    } else {
        themes::build(&def, app.settings().glass_opacity)
    };
    let border = if active { theme.accent } else { theme.border_faint };
    let hover = theme.element_hover;
    let text = if active { theme.text } else { theme.text_muted };
    let kind = match (def.appearance, def.glass) {
        (Appearance::Dark, false) => "Dark",
        (Appearance::Dark, true) => "Dark Glass",
        (Appearance::Light, false) => "Light",
        (Appearance::Light, true) => "Light Glass",
    };

    // color swatches
    let swatches = gpui::div()
        .flex()
        .gap(px(4.0))
        .child(gpui::div().w(px(18.0)).h(px(18.0)).rounded(px(4.0)).bg(preview.bg).border_1().border_color(theme.border_faint))
        .child(gpui::div().w(px(18.0)).h(px(18.0)).rounded(px(4.0)).bg(preview.surface).border_1().border_color(theme.border_faint))
        .child(gpui::div().w(px(18.0)).h(px(18.0)).rounded(px(4.0)).bg(preview.accent).border_1().border_color(theme.border_faint))
        .child(gpui::div().w(px(18.0)).h(px(18.0)).rounded(px(4.0)).bg(preview.text).border_1().border_color(theme.border_faint));

    gpui::div()
        .id(SharedString::from(format!("settings-theme-{name}")))
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .items_center()
        .justify_between()
        .h(px(52.0))
        .px(px(12.0))
        .rounded(px(10.0))
        .bg(preview.surface)
        .border_1()
        .border_color(border)
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.apply_theme(name, window, cx);
        }))
        .child(
            gpui::div().flex().flex_col().gap(px(2.0))
                .child(gpui::div().text_size(px(13.0)).text_color(text).child(name))
                .child(gpui::div().text_size(px(10.0)).text_color(theme.text_faint).child(kind)),
        )
        .child(swatches)
        .into_any_element()
}

fn mode_control(theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let is_dark = matches!(theme.appearance, Appearance::Dark);
    stack::row()
        .gap(px(6.0))
        .child(mode_button(theme, "Dark", is_dark, Appearance::Dark, cx))
        .child(mode_button(theme, "Light", !is_dark, Appearance::Light, cx))
        .into_any_element()
}

fn mode_button(theme: &Theme, label: &str, active: bool, appearance: Appearance, cx: &mut Context<NotesApp>) -> AnyElement {
    let hover = theme.element_hover;
    let bg = if active { theme.accent } else { theme.surface_raised };
    let text = if active { theme.on_accent } else { theme.text_muted };
    gpui::div()
        .id(SharedString::from(format!("mode-{label}")))
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(bg)
        .text_size(px(13.0))
        .text_color(text)
        .hover(move |s| s.bg(if active { bg } else { hover }))
        .cursor_pointer()
        // Through the theme itself (same family, other appearance),
        // so the choice is written through to the persisted theme
        // name and survives restart — flipping only the session
        // appearance mode did not.
        .on_click(cx.listener(move |this, _, window, cx| {
            this.apply_appearance(appearance, window, cx);
        }))
        .child(label.to_string())
        .into_any_element()
}

fn general_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let git_enabled = app.settings().git_integration_enabled;
    let vault_path = app
        .vault_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "No vault opened".to_string());
    let autosave_enabled = app.settings().autosave_enabled;
    let mut col = stack::column()
        .gap(px(6.0))
        .child(group_title(theme, "Vault"))
        .child(info_row(theme, "Vault name", "The name of this vault.", app.vault_name()))
        .child(info_row(theme, "Vault path", "The folder this vault is loaded from.", &vault_path))
        .child(group_title(theme, "MCP server"))
        .child(setting_row(
            theme,
            "Enable MCP server for this vault",
            "Let MCP clients (Claude Desktop, Claude Code, other agents) search and read this vault through the mindvault-mcp binary. Off by default, per vault: enabling this vault exposes no other. Turning it off revokes access for already-connected clients immediately.",
            toggle_switch(
                theme,
                app.settings().mcp_enabled,
                "mcp-enabled-toggle",
                cx.listener(|this, _, _, cx| this.toggle_mcp_enabled(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Allow MCP clients to write",
            "Additionally let MCP clients create and update notes (and create the daily note) in this vault. Only applies while the MCP server is enabled above; leave off for read-only access.",
            toggle_switch(
                theme,
                app.settings().mcp_allow_write,
                "mcp-allow-write-toggle",
                cx.listener(|this, _, _, cx| this.toggle_mcp_allow_write(cx)),
            ),
        ))
        .child(
            gpui::div()
                .py(px(8.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(format!(
                    "Client setup: point your MCP client at the mindvault-mcp binary with this vault as its argument — {{\"command\": \"mindvault-mcp\", \"args\": [\"{vault_path}\"]}} — see docs/mcp.md for Claude Desktop/Code examples."
                )),
        )
        .child(group_title(theme, "Recent vaults"))
        .child(gpui::div().text_size(px(12.0)).text_color(theme.text_muted).child(
            "Switch between vaults. Each vault keeps its own tabs, bookmarks and panel layout in its .mindvault folder; switching saves unsaved notes first.",
        ));
    if app.recent_vaults().is_empty() {
        col = col.child(
            gpui::div()
                .py(px(8.0))
                .text_size(px(12.0))
                .text_color(theme.text_faint)
                .child("No recent vaults yet."),
        );
    }
    for path in app.recent_vaults() {
        col = col.child(vault_row(app, theme, path, cx));
    }
    col = col.child(setting_row(
        theme,
        "Open another vault",
        "Pick a folder to open as a vault. It is added to the recent list.",
        action_button(theme, "open-another-vault", "Open vault…", cx.listener(|this, _, window, cx| {
            this.open_another_vault(window, cx);
        })),
    ));
    col
        .child(group_title(theme, "Search"))
        .child(setting_row(
            theme,
            "Show search context",
            "Show matching lines with highlighted terms under each result in the search panel (Ctrl+Shift+F). Search supports Obsidian operators: path:, file:, tag:, line:, section:, task:, task-todo:, task-done:, /regex/, -negation, OR, \"exact phrase\" and [property:value].",
            toggle_switch(
                theme,
                app.settings().search_show_context,
                "search-context-toggle",
                cx.listener(|this, _, _, cx| this.toggle_search_context(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Sort search results by title",
            "Off: ranked by relevance (BM25 over title, tags, headings and body, PDFs included). On: alphabetical by title.",
            toggle_switch(
                theme,
                app.settings().search_sort_title,
                "search-sort-toggle",
                cx.listener(|this, _, _, cx| this.toggle_search_sort(cx)),
            ),
        ))
        .child(group_title(theme, "Saving"))
        .child(setting_row(
            theme,
            "Autosave",
            "Save dirty notes automatically after a short pause in typing. Closing a tab or window also saves first; unsaved notes that cannot be saved block the close instead of being dropped.",
            toggle_switch(
                theme,
                autosave_enabled,
                "autosave-toggle",
                cx.listener(|this, _, _, cx| this.toggle_autosave(cx)),
            ),
        ))
        .child(group_title(theme, "Attachments"))
        .child(setting_row(
            theme,
            "Attachments folder",
            "Folder inside the vault where pasted and dropped images are stored, relative to the vault root. Leave empty to store them at the vault root. A path that escapes the vault falls back to \u{201c}attachments\u{201d}.",
            gpui::div()
                .w(px(220.0))
                .child(app.attachments_field())
                .into_any_element(),
        ))
        .child(group_title(theme, "Drawings"))
        .child(setting_row(
            theme,
            "Drawings folder",
            "Folder inside the vault where new drawings (Excalidraw-compatible .excalidraw.md files) are created, relative to the vault root. Leave empty to create them at the vault root. A path that escapes the vault falls back to \u{201c}Excalidraw\u{201d}.",
            gpui::div()
                .w(px(220.0))
                .child(app.drawings_field())
                .into_any_element(),
        ))
        .child(group_title(theme, "Developer"))
        .child(setting_row(
            theme,
            "Performance overlay",
            "Show a draggable FPS / CPU / GPU / memory meter over the workspace. GPU reads as unavailable where the platform does not measure it. Also available as the Toggle performance overlay command.",
            toggle_switch(
                theme,
                app.settings().show_stats,
                "show-stats-toggle",
                cx.listener(|this, _, _, cx| this.toggle_stats(cx)),
            ),
        ))
        .child(group_title(theme, "Git integration"))
        .child(setting_row(
            theme,
            "Enable Git integration",
            "Show git status colors in the explorer, the Git panel (stage, commit, pull, push, branches) and version history.",
            toggle_switch(
                theme,
                git_enabled,
                "git-integration-toggle",
                cx.listener(|this, _, _, cx| this.toggle_git_integration(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Git auto-commit (this vault)",
            "Opt-in, per vault, off by default. On save commits the vault subtree shortly after a note save (debounced, so a burst of autosaves is one commit); Interval commits on a timer while the vault is open. Auto-commit never pushes, never touches files outside the vault, and pauses with a notice during conflicts or a merge/rebase.",
            auto_commit_mode_control(app, theme, cx),
        ))
        .child(setting_row(
            theme,
            "Auto-commit interval",
            "Minutes between interval auto-commits. Only applies in Interval mode.",
            auto_commit_interval_control(app, theme, cx),
        ))
        .into_any_element()
}

/// One recent-vault row in the switcher: name + path, click to switch,
/// ✕ to forget it. The current vault and missing folders are marked and
/// do not switch.

fn auto_commit_mode_control(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use crate::git::AutoCommitMode;
    let current = app.settings().git_auto_commit.mode;
    let mut row = stack::row().gap(px(6.0));
    for mode in [AutoCommitMode::Off, AutoCommitMode::OnSave, AutoCommitMode::Interval] {
        let active = current == mode;
        let hover = theme.element_hover;
        let bg = if active { theme.accent } else { theme.surface_raised };
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("git-auto-commit-{}", mode.label())))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(bg)
                .text_size(px(13.0))
                .text_color(if active { theme.on_accent } else { theme.text_muted })
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_git_auto_commit_mode(mode, cx)
                }))
                .child(mode.label()),
        );
    }
    row.into_any_element()
}

fn auto_commit_interval_control(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let current = app.settings().git_auto_commit.interval_minutes;
    let mut row = stack::row().gap(px(6.0));
    for minutes in [5_u32, 15, 30, 60] {
        let active = current == minutes;
        let hover = theme.element_hover;
        let bg = if active { theme.accent } else { theme.surface_raised };
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("git-auto-commit-interval-{minutes}")))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(bg)
                .text_size(px(13.0))
                .text_color(if active { theme.on_accent } else { theme.text_muted })
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_git_auto_commit_interval(minutes, cx)
                }))
                .child(format!("{minutes} min")),
        );
    }
    row.into_any_element()
}

fn vault_row(
    app: &NotesApp,
    theme: &Theme,
    path: &std::path::Path,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let is_current = app.vault_path() == Some(path);
    let exists = path.is_dir();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("Vault")
        .to_string();
    let status = if is_current {
        "Current"
    } else if exists {
        "Switch"
    } else {
        "Missing"
    };
    let name_color = if exists || is_current { theme.text } else { theme.text_faint };
    let hover = theme.element_hover;
    let switch_path = path.to_path_buf();
    let remove_path = path.to_path_buf();
    let mut row = stack::row()
        .id(SharedString::from(format!("recent-vault-{}", path.display())))
        .w_full()
        .items_center()
        .gap(px(12.0))
        .py(px(10.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(if is_current { theme.accent } else { theme.border_faint })
        .child(ui::icons::icon(glyph::Vault).size(px(16.0)).text_color(theme.text_muted))
        .child(
            stack::column()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(gpui::div().text_size(px(13.0)).text_color(name_color).child(name))
                .child(
                    gpui::div()
                        .text_size(px(11.0))
                        .text_color(theme.text_faint)
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(path.display().to_string()),
                ),
        )
        .child(
            gpui::div()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(px(12.0))
                .text_color(if is_current { theme.accent } else { theme.text_muted })
                .child(status),
        );
    if !is_current {
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("recent-vault-remove-{}", path.display())))
                .px(px(6.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .tooltip(|window, cx| {
                    ui::tooltip::Tooltip::text("Remove from recent vaults", window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.remove_recent_vault(&remove_path, cx);
                }))
                .child(ui::icons::icon(glyph::X).size(px(12.0)).text_color(theme.text_muted)),
        );
    }
    if exists && !is_current {
        row = row
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.switch_to_vault(switch_path.clone(), cx);
            }));
    }
    row.into_any_element()
}

fn action_button(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(id)
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(theme.surface_raised)
        .border_1()
        .border_color(theme.border_faint)
        .text_size(px(13.0))
        .text_color(theme.text)
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

fn toggle_switch(
    theme: &Theme,
    enabled: bool,
    id: impl Into<gpui::ElementId>,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    gpui::div()
        .id(id.into())
        .cursor_pointer()
        .on_click(on_click)
        .child(theme.toggle(enabled))
        .into_any_element()
}

fn editor_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    stack::column()
        .gap(px(6.0))
        .child(group_title(theme, "Editor"))
        .child(setting_row(
            theme,
            "Readable line length",
            "Limit the editor to a readable maximum line length.",
            toggle_switch(
                theme,
                app.readable_line_length(),
                "readable-line-length-toggle",
                cx.listener(|this, _, _, cx| this.toggle_readable_line_length(cx)),
            ),
        ))
        .child(crate::quick_capture::settings_section(app, theme, cx))
        .into_any_element()
}

fn about_tab(theme: &Theme) -> AnyElement {
    stack::column()
        .gap(px(6.0))
        .child(group_title(theme, "App"))
        .child(info_row(theme, "Name", "Application name.", "MindVault"))
        .child(info_row(theme, "Version", "Application version.", env!("CARGO_PKG_VERSION")))
        .child(info_row(theme, "Engine", "UI framework.", "GPUI + Bezel"))
        .into_any_element()
}

fn group_title(theme: &Theme, title: &str) -> AnyElement {
    gpui::div()
        .pt(px(8.0))
        .pb(px(4.0))
        .text_size(px(11.0))
        .text_color(theme.text_faint)
        .child(title.to_uppercase())
        .into_any_element()
}

fn setting_row(theme: &Theme, title: &str, description: &str, control: AnyElement) -> AnyElement {
    stack::row()
        .w_full()
        .items_start()
        .gap(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            stack::column()
                .flex_1()
                .min_w_0()
                .gap(px(3.0))
                .child(gpui::div().text_size(px(14.0)).text_color(theme.text).child(title.to_string()))
                .child(gpui::div().text_size(px(12.0)).text_color(theme.text_muted).child(description.to_string())),
        )
        .child(control)
        .into_any_element()
}

fn info_row(theme: &Theme, title: &str, description: &str, value: &str) -> AnyElement {
    setting_row(
        theme,
        title,
        description,
        gpui::div()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border_faint)
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .child(value.to_string())
            .into_any_element(),
    )
}

/// Templates folder + per-period periodic-note configuration. The
/// text fields live on the app (like the attachments field); editing
/// one updates the vault-scoped config and persists it immediately.
fn templates_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use crate::periodic::{Period, PeriodField};

    let template_count = app.template_list().len();
    let mut col = stack::column()
        .gap(px(6.0))
        .child(group_title(theme, "Templates"))
        .child(setting_row(
            theme,
            "Templates folder",
            "Folder inside the vault holding template notes, relative to the vault root. \
             Insert a template from the ribbon (or the editor menu); {{title}}, {{date}}, \
             {{time}}, {{date:FORMAT}}, {{time:FORMAT}} and {{cursor}} are expanded, \
             as are dynamic <% tp.* %> blocks (tp.file, tp.date, tp.frontmatter, \
             tp.system.prompt/suggester, tp.file.cursor).",
            gpui::div()
                .w(px(220.0))
                .child(app.templates_field())
                .into_any_element(),
        ))
        .child(
            gpui::div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(match template_count {
                    0 => "No templates found in that folder yet.".to_string(),
                    1 => "1 template found.".to_string(),
                    n => format!("{n} templates found."),
                }),
        );

    col = col
        .child(group_title(theme, "Dynamic templates"))
        .child(setting_row(
            theme,
            "Allow system commands in templates",
            "Off by default. Dynamic templates (<% tp.* %>) never run arbitrary code; \
             turning this on additionally lets tp.system.command run shell commands \
             from templates in this vault. Only enable it for templates you trust.",
            toggle_switch(
                theme,
                app.templater_allow_execution(),
                "templater-allow-execution-toggle",
                cx.listener(|this, _, _, cx| this.toggle_templater_execution(cx)),
            ),
        ));

    for period in Period::ALL {
        let config = app.periodic_config().get(period);
        let (toggle_id, open_id): (&'static str, &'static str) = match period {
            Period::Daily => ("periodic-daily-toggle", "periodic-daily-open"),
            Period::Weekly => ("periodic-weekly-toggle", "periodic-weekly-open"),
            Period::Monthly => ("periodic-monthly-toggle", "periodic-monthly-open"),
            Period::Quarterly => ("periodic-quarterly-toggle", "periodic-quarterly-open"),
            Period::Yearly => ("periodic-yearly-toggle", "periodic-yearly-open"),
        };
        col = col
            .child(group_title(theme, &format!("{} notes", period.label())))
            .child(setting_row(
                theme,
                &format!("Enable {} notes", period.noun()),
                "Disabled periods are hidden from the calendar shortcuts; daily notes \
                 stay reachable from the ribbon and the calendar grid.",
                toggle_switch(
                    theme,
                    config.enabled,
                    toggle_id,
                    cx.listener(move |this, _, _, cx| this.toggle_period_enabled(period, cx)),
                ),
            ))
            .child(setting_row(
                theme,
                "Folder",
                if period == Period::Daily {
                    "Where daily notes live, relative to the vault root. Empty keeps the \
                     classic rule: the Daily folder when the vault has one, else the root."
                } else {
                    "Where these notes live, relative to the vault root. Empty is the root."
                },
                gpui::div()
                    .w(px(220.0))
                    .child(app.periodic_field(period, PeriodField::Folder))
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Filename format",
                &format!(
                    "Moment-style format; empty uses {}. May contain / for subfolders.",
                    period.default_format()
                ),
                gpui::div()
                    .w(px(220.0))
                    .child(app.periodic_field(period, PeriodField::Format))
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Template",
                "Template used for new notes of this period, picked from the templates \
                 folder. (none) starts from a plain heading.",
                gpui::div()
                    .w(px(220.0))
                    .child(app.periodic_template_combobox(period))
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                &format!("Current {} note", period.noun()),
                "Open (creating if needed) the current period's note.",
                action_button(
                    theme,
                    open_id,
                    "Open",
                    cx.listener(move |this, _, _, cx| {
                        this.open_period_note_current(period, cx)
                    }),
                ),
            ));
    }
    col.into_any_element()
}
