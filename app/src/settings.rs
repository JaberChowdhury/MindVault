//! Obsidian-style settings modal: left category nav, right content pane.

use gpui::{AnyElement, Context, SharedString, Window, prelude::*, px};
use theme::{AppExt as _, Appearance, Theme};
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
    Hotkeys,
    About,
}

impl SettingsTab {
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Editor,
        Self::Appearance,
        Self::Hotkeys,
        Self::About,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Editor => "Editor",
            Self::Appearance => "Appearance",
            Self::Hotkeys => "Hotkeys",
            Self::About => "About",
        }
    }

    pub fn icon(self) -> &'static [u8] {
        match self {
            Self::General => glyph::Settings2,
            Self::Editor => glyph::SquarePen,
            Self::Appearance => glyph::Palette,
            Self::Hotkeys => glyph::Command,
            Self::About => glyph::Info,
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::General => "Configure vault behavior and basics.",
            Self::Editor => "Configure how notes are edited and displayed.",
            Self::Appearance => "Choose themes and visual preferences.",
            Self::Hotkeys => "Keyboard shortcuts (coming soon).",
            Self::About => "Version and app information.",
        }
    }
}

pub struct SettingsState {
    pub open: bool,
    pub tab: SettingsTab,
    pub query: String,
    pub glass_opacity: u8,
    pub autosave_enabled: bool,
    pub git_integration_enabled: bool,
    pub diff_view_mode: String,
    pub diff_show_commits: bool,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            open: false,
            tab: SettingsTab::Appearance,
            query: String::new(),
            glass_opacity: 65,
            autosave_enabled: true,
            git_integration_enabled: true,
            diff_view_mode: "split".to_string(),
            diff_show_commits: true,
        }
    }
}

pub fn render(app: &NotesApp, theme: &Theme, _window: &mut Window, cx: &mut Context<NotesApp>) -> AnyElement {
    let painter = app.painter();
    let active = app.settings().tab;
    let query = app.settings().query.to_lowercase();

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
        .child(search_box(theme, &app.settings().query))
        .child(section_label(theme, "Options"));

    for tab in SettingsTab::ALL {
        let hay = format!("{} {}", tab.name(), tab.description()).to_lowercase();
        if query.is_empty() || hay.contains(&query) {
            nav = nav.child(nav_item(theme, painter, tab, active == tab, cx));
        }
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
                .child(content_body(app, theme, active, cx)),
        );

    let card = stack::row()
        .w(px(980.0))
        .max_w(px(980.0))
        .h(px(700.0))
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

fn search_box(theme: &Theme, query: &str) -> AnyElement {
    gpui::div()
        .id(SharedString::from("search-hotkeys"))
        .h(px(34.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(theme.input_bg)
        .border_1()
        .border_color(theme.border_faint)
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_color(if query.is_empty() { theme.text_faint } else { theme.text })
        .child(ui::icons::icon(glyph::Search).size(px(13.0)).text_color(theme.text_faint))
        .child(if query.is_empty() {
            "Search settings...".to_string()
        } else {
            query.to_string()
        })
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
                .on_click(cx.listener(|this, _, _, cx| this.close_settings(cx))),
        )
        .into_any_element()
}

fn content_body(app: &NotesApp, theme: &Theme, tab: SettingsTab, cx: &mut Context<NotesApp>) -> AnyElement {
    let body = match tab {
        SettingsTab::Appearance => appearance_tab(app, theme, cx),
        SettingsTab::General => general_tab(app, theme, cx),
        SettingsTab::Editor => editor_tab(theme),
        SettingsTab::Hotkeys => hotkeys_tab(app, theme, cx),
        SettingsTab::About => about_tab(theme),
    };
    stack::column().p(px(28.0)).gap(px(8.0)).child(body).into_any_element()
}

fn appearance_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use ui::widgets::{Controls as _, SliderDrag, slider_fraction};

    let mut col = stack::column().gap(px(8.0));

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
            .on_drag(SliderDrag(slider_id.clone()), |_, _, _, cx| cx.new(|_| gpui::Empty))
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

fn theme_card(app: &NotesApp, theme: &Theme, def: themes::ThemeDef, cx: &mut Context<NotesApp>) -> AnyElement {
    let name = def.name;
    let active = app.theme_name() == name;
    let preview = themes::build(&def, app.settings().glass_opacity);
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
        .on_click(cx.listener(move |_this, _, _, cx| {
            cx.set_appearance_mode(match appearance {
                Appearance::Dark => theme::appearance::AppearanceMode::Dark,
                Appearance::Light => theme::appearance::AppearanceMode::Light,
            });
            cx.notify();
        }))
        .child(label.to_string())
        .into_any_element()
}

fn general_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let git_enabled = app.settings().git_integration_enabled;
    let autosave_enabled = app.settings().autosave_enabled;
    stack::column()
        .gap(px(6.0))
        .child(group_title(theme, "Vault"))
        .child(info_row(theme, "Vault name", "The name of this vault.", "Bezel vault"))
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
        .child(group_title(theme, "Git integration"))
        .child(setting_row(
            theme,
            "Enable Git integration",
            "Show git status colors in the explorer and enable version history.",
            toggle_switch(
                theme,
                git_enabled,
                "git-integration-toggle",
                cx.listener(|this, _, _, cx| this.toggle_git_integration(cx)),
            ),
        ))
        .child(info_row(theme, "Files & links", "Basic note behavior will appear here.", "Default"))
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

fn editor_tab(theme: &Theme) -> AnyElement {
    stack::column()
        .gap(px(6.0))
        .child(group_title(theme, "Editor"))
        .child(info_row(theme, "Readable line length", "Limit maximum line length (planned).", "On"))
        .child(info_row(theme, "Strict line breaks", "Markdown line break behavior (planned).", "Off"))
        .child(info_row(theme, "Show line numbers", "Display line numbers in source mode (planned).", "Off"))
        .into_any_element()
}

fn about_tab(theme: &Theme) -> AnyElement {
    stack::column()
        .gap(px(6.0))
        .child(group_title(theme, "App"))
        .child(info_row(theme, "Name", "Application name.", "Bezel Notes"))
        .child(info_row(theme, "Engine", "UI framework.", "GPUI + Bezel"))
        .into_any_element()
}

fn hotkeys_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    // Build the list of built-in keyboard shortcuts once as static data.
    // Each entry is (display name, description, key chord string).
    static SHORTCUTS: &[(&'static str, &'static str, &'static str)] = &[
        ("New Note", "create a new note", "Ctrl+Shift+N"),
        ("Close Note", "close the current note", "Ctrl+W"),
        ("Quick Switcher", "open the quick switcher/search", "Ctrl+O"),
        ("Save", "save the active note", "Ctrl+S"),
        ("Toggle Source", "toggle between live preview and source mode", "Ctrl+Shift+E"),
        ("Toggle Left Sidebar", "show/hide the left sidebar", "Ctrl+Shift+B"),
        ("Toggle Right Sidebar", "show/hide the right sidebar", "Ctrl+Shift+R"),
        ("Open Settings", "open the settings modal", "Ctrl+,"),
        ("Close Settings", "close the settings modal", "Esc"),
    ];

    let query = app.settings().query.to_lowercase();

    // Filter shortcuts by search query.
    let filtered: Vec<(&'static str, &'static str, &'static str)> = SHORTCUTS
        .iter()
        .filter(|(name, _, _)| name.to_lowercase().contains(&query) || query.is_empty())
        .copied()
        .collect();

    let nav = stack::column()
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
                .child("Hotkeys"),
        )
        .child(
            gpui::div()
                .id(SharedString::from("search-hotkeys"))
                .h(px(34.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .bg(theme.input_bg)
                .border_1()
                .border_color(theme.border_faint)
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_color(if query.is_empty() { theme.text_faint } else { theme.text })
                .child(ui::icons::icon(glyph::Search).size(px(13.0)).text_color(theme.text_faint))
                .child(if query.is_empty() {
                    "Search shortcuts...".to_string()
                } else {
                    query.to_string()
                }),
        )
        .child(section_label(theme, "Options"));

    // Build the shortcut rows directly to avoid a nested function and lifetime issues.
    let rows: Vec<AnyElement> = filtered
        .into_iter()
        .map(|(name, desc, chord)| {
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
                        .child(gpui::div().text_size(px(14.0)).text_color(theme.text).child(name))
                        .child(gpui::div().text_size(px(12.0)).text_color(theme.text_muted).child(desc)),
                )
                .child(
                    gpui::div()
                        .h(px(32.0))
                        .px(px(8.0))
                        .rounded(px(8.0))
                        .bg(theme.surface_raised)
                        .border_1()
                        .border_color(theme.border_faint)
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .child(chord),
                )
                .into_any_element()
        })
        .collect();

    let content = stack::column()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(theme.content_bg())
        .child(content_header(theme, SettingsTab::Hotkeys, app.painter(), cx))
        .child(
            scroll::pane("hotkeys-content", Axes::Vertical)
                .flex_1()
                .min_h_0()
                .child(
                    stack::column().gap(px(8.0)).children(rows),
                ),
        );

    let card = stack::row()
        .w(px(980.0))
        .max_w(px(980.0))
        .h(px(700.0))
        .max_h(px(700.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .bg(theme.surface_overlay)
        .child(nav)
        .child(content);

    gpui::div()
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

