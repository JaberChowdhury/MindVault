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
    Plugins,
    Hotkeys,
    About,
}

impl SettingsTab {
    pub const ALL: [Self; 8] = [
        Self::General,
        Self::Editor,
        Self::Appearance,
        Self::Templates,
        Self::Linter,
        Self::Plugins,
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
            Self::Plugins => "Plugins",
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
            Self::Plugins => glyph::Sparkles,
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
            Self::Plugins => "Sandboxed JavaScript plugins for this vault, capability-gated.",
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
    /// Diff panes soft-wrap long lines (global, write-through).
    pub diff_wrap: bool,
    /// Reduce motion (global, write-through; applied live via
    /// `motion::AppExt::set_reduced_motion`).
    pub reduce_motion: bool,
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
    /// Render `$…$`/`$$…$$` math typeset (global, on by default,
    /// written through on toggle; see `markdown::math`). Off paints
    /// the TeX source instead, still editable in place.
    pub render_math: bool,
    /// Obsidian Editor settings: fold content under a heading.
    /// Global, write-through; on by default.
    pub fold_heading: bool,
    /// Obsidian Editor settings: fold indented content such as lists.
    pub fold_indent: bool,
    /// Obsidian Editor settings: vertical relationship lines between
    /// list items.
    pub show_indent_guides: bool,
    /// Vim modal editing (global, write-through; off by default).
    /// Applied to every open editor on toggle; the mode indicator
    /// lives in the status bar.
    pub vim_enabled: bool,
    /// Spellcheck underlines (global, write-through; on by default
    /// like Obsidian). See `spellcheck.rs`.
    pub spellcheck_enabled: bool,
    /// Bundled dictionary spellcheck uses (global, write-through).
    pub spellcheck_dictionary: crate::spellcheck::DictionaryKind,
    /// Typewriter/focus mode (global, write-through; off by
    /// default). Applied to every open editor on toggle.
    pub focus_mode: bool,
    /// Line numbers in source mode (global, write-through; on by
    /// default, as the source view has always painted them).
    pub line_numbers: bool,
    /// Default per-note word goal (global, write-through; 0 = off).
    /// A note's `word-goal` frontmatter overrides it. See `writing.rs`.
    pub word_goal: u32,
    /// Insert-date format, moment-style (global, write-through).
    pub date_format: String,
    /// Insert-time format, moment-style (global, write-through).
    pub time_format: String,
    /// Insert-date-and-time format, moment-style (global, write-through).
    pub datetime_format: String,
    /// The `:` emoji shortcode picker (global, write-through; on by
    /// default). See `writing.rs`.
    pub emoji_picker_enabled: bool,
    /// Obsidian Editor settings: indent with tabs (global,
    /// write-through; on by default, as Obsidian).
    pub indent_use_tabs: bool,
    /// Obsidian Editor settings: tab size, 2/4/8 in the UI.
    pub indent_tab_width: u8,
    /// Obsidian Editor settings: auto-pair brackets and markdown
    /// syntax (one switch; on by default).
    pub auto_pair: bool,
    /// Obsidian Editor settings: strict line breaks (off by
    /// default). Re-reads open notes under the new reading.
    pub strict_line_breaks: bool,
    /// Page preview (Obsidian's core plugin): hovering a wikilink
    /// previews the target note. On by default, write-through.
    pub page_preview_enabled: bool,
    /// Obsidian's "Require Ctrl to trigger page preview on hover"
    /// (Cmd counts on macOS). Off by default.
    pub page_preview_require_ctrl: bool,
    /// How long the pointer rests on a wikilink before the preview
    /// opens, milliseconds (see `link_intel::PREVIEW_DELAYS_MS`).
    pub page_preview_delay_ms: u64,
    /// Obsidian Backlinks' "Show backlinks in document": the
    /// linked + unlinked mentions section at the note's end.
    /// Off by default, as in Obsidian.
    pub backlinks_in_document: bool,
    /// Ctrl/Cmd+click a web link opens the reader-mode web viewer
    /// instead of the system browser (global, write-through; on by
    /// default, plain click unchanged). See `web.rs`.
    pub web_ctrl_click_viewer: bool,
    /// Fetch Open Graph metadata for link preview cards (bookmark
    /// blocks, web-link hover, web bookmarks). On by default; off
    /// means cards show the host only and no request is made until
    /// the user opens the web viewer. Global, write-through.
    pub link_previews_enabled: bool,
    /// Print & export (global, write-through; see `export.rs`):
    /// inline local images as data URIs in HTML/site export.
    pub export_embed_images: bool,
    /// Add the note title as a heading in exports that lack one.
    pub export_include_title: bool,
    /// Open the exported site index in the default browser.
    pub export_open_site: bool,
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
            diff_wrap: false,
            reduce_motion: false,
            attachments_folder: crate::attachments::DEFAULT_FOLDER.to_string(),
            git_auto_commit: crate::git::GitAutoCommitSettings::default(),
            mcp_enabled: false,
            mcp_allow_write: false,
            search_show_context: true,
            search_sort_title: false,
            drawings_folder: crate::excalidraw::DEFAULT_FOLDER.to_string(),
            render_math: true,
            fold_heading: true,
            fold_indent: true,
            show_indent_guides: true,
            vim_enabled: false,
            spellcheck_enabled: true,
            spellcheck_dictionary: crate::spellcheck::DictionaryKind::default(),
            focus_mode: false,
            line_numbers: true,
            word_goal: 0,
            date_format: crate::writing::DEFAULT_DATE_FORMAT.to_string(),
            time_format: crate::writing::DEFAULT_TIME_FORMAT.to_string(),
            datetime_format: crate::writing::DEFAULT_DATETIME_FORMAT.to_string(),
            emoji_picker_enabled: true,
            indent_use_tabs: true,
            indent_tab_width: 4,
            auto_pair: true,
            strict_line_breaks: false,
            page_preview_enabled: true,
            page_preview_require_ctrl: false,
            page_preview_delay_ms: crate::link_intel::PREVIEW_BASE_DELAY_MS,
            backlinks_in_document: false,
            web_ctrl_click_viewer: true,
            link_previews_enabled: true,
            export_embed_images: true,
            export_include_title: true,
            export_open_site: true,
        }
    }
}

pub fn render(
    app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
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
        .w(px(
            980.0_f32.min((f32::from(viewport.width) - 32.0).max(320.0))
        ))
        .max_w(px(980.0))
        .h(px(
            700.0_f32.min((f32::from(viewport.height) - 32.0).max(320.0))
        ))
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
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.close_settings(cx);
            }),
        )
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

fn nav_item(
    theme: &Theme,
    _painter: motion::Painter,
    tab: SettingsTab,
    active: bool,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let hover = theme.element_hover;
    let bg = if active {
        theme.element_active
    } else {
        gpui::transparent_black()
    };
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
        .child(
            ui::icons::icon(tab.icon())
                .size(px(14.0))
                .text_color(icon_color),
        )
        .child(
            gpui::div()
                .text_size(px(13.0))
                .text_color(text)
                .child(tab.name()),
        )
        .into_any_element()
}

fn content_header(
    theme: &Theme,
    tab: SettingsTab,
    painter: motion::Painter,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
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
                .child(
                    gpui::div()
                        .text_size(px(24.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(tab.name()),
                )
                .child(
                    gpui::div()
                        .text_size(px(13.0))
                        .text_color(theme.text_muted)
                        .child(tab.description()),
                ),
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

fn content_body(
    app: &NotesApp,
    theme: &Theme,
    tab: SettingsTab,
    window: &Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let body = match tab {
        SettingsTab::Appearance => appearance_tab(app, theme, cx),
        SettingsTab::General => general_tab(app, theme, cx),
        SettingsTab::Editor => editor_tab(app, theme, cx),
        SettingsTab::Templates => templates_tab(app, theme, cx),
        SettingsTab::Linter => crate::linter::settings_section(app, theme, cx),
        SettingsTab::Plugins => plugins_tab(app, theme, cx),
        SettingsTab::Hotkeys => crate::commands::render_hotkeys(app, theme, window, cx),
        SettingsTab::About => about_tab(theme),
    };
    stack::column()
        .p(px(28.0))
        .gap(px(8.0))
        .child(body)
        .into_any_element()
}

fn appearance_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use ui::widgets::{Controls as _, SliderDrag, slider_fraction};

    let mut col = stack::column().gap(px(8.0));

    col = col
        .child(group_title(theme, "Accessibility"))
        .child(setting_row(
            theme,
            "Reduce motion",
            "Animations snap to their end state, hover fades and the caret blink hold still.",
            toggle_switch(
                theme,
                app.settings().reduce_motion,
                "reduce-motion-toggle",
                cx.listener(|this, _, _, cx| this.toggle_reduce_motion(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Wrap long lines in diffs",
            "Version history and Git diffs soft-wrap long lines instead of cutting them off.",
            toggle_switch(
                theme,
                app.settings().diff_wrap,
                "diff-wrap-toggle",
                cx.listener(|this, _, _, cx| this.toggle_diff_wrap(cx)),
            ),
        ));

    col = col.child(fonts_section(app, theme, cx));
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
    let mut slider = theme.slider(opacity).id(slider_id.clone()).w(px(220.0));
    if selected_is_glass {
        slider = slider
            .on_drag(SliderDrag(slider_id), |_, _, _, cx| cx.new(|_| gpui::Empty))
            .on_drag_move(cx.listener(
                move |this, event: &gpui::DragMoveEvent<SliderDrag>, window, cx| {
                    let Some(f) = slider_fraction(event, "glass-opacity-slider", cx) else {
                        return;
                    };
                    let pct = (f * 100.0).round().clamp(0.0, 100.0) as u8;
                    this.set_glass_opacity(pct, window, cx);
                },
            ));
    } else {
        slider = slider.opacity(0.45).cursor_not_allowed();
    }

    let slider_row = stack::row()
        .items_center()
        .gap(px(12.0))
        .child(slider)
        .child(
            gpui::div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(format!("{}%", app.settings().glass_opacity)),
        );

    col = col
        .child(group_title(theme, "Glass opacity"))
        .child(setting_row(
            theme,
            "Glass intensity",
            if selected_is_glass {
                "Adjust glass effect (0 = solid, 100 = most transparent)."
            } else {
                "Select a Glass theme to enable this slider."
            },
            slider_row.into_any_element(),
        ));

    col = col.child(group_title(theme, "Themes")).child(
        gpui::div()
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .child("Bezel themes + DBDelve themes (normal / glass)."),
    );

    // 2-column grid: normal | glass
    let mut grid = gpui::div().flex().flex_col().gap(px(8.0)).pt(px(6.0));

    // group by (family, appearance) preserving order
    let mut seen: Vec<(String, Appearance)> = Vec::new();
    for def in themes::all() {
        let key = (def.family.to_string(), def.appearance);
        if !seen.contains(&key) {
            seen.push(key);
        }
    }

    for (family, appearance) in seen {
        let normal = themes::all()
            .iter()
            .find(|d| d.family == family && d.appearance == appearance && !d.glass)
            .copied();
        let glass = themes::all()
            .iter()
            .find(|d| d.family == family && d.appearance == appearance && d.glass)
            .copied();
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

// ---- fonts ------------------------------------------------------------------
//
// Editor (source mode) / reading (live preview) / monospace
// family + size, and the document zoom. The picker lists the
// bundled Geist faces first, then every installed system family,
// each row previewed in its own face; every control applies live
// and writes through immediately (see `fonts.rs`).

fn fonts_section(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use crate::fonts::FontSlot;

    let fonts = app.fonts().clone();
    let mut col = stack::column()
        .gap(px(4.0))
        .child(group_title(theme, "Fonts"))
        .child(
            gpui::div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(
                    "Editor is source mode, reading is live preview, monospace is code. \
                     Every change previews live and is saved immediately.",
                ),
        );

    for slot in FontSlot::ALL {
        col = col.child(font_slot_row(app, theme, slot, &fonts, cx));
    }

    // Zoom: the same adjustment Ctrl/Cmd +/-/0 moves, as a stepper.
    let zoom_label = if fonts.zoom.abs() < f32::EPSILON {
        format!("{}% (configured sizes)", fonts.zoom_percent())
    } else {
        format!("{}% ({:+.0}pt)", fonts.zoom_percent(), fonts.zoom)
    };
    col = col
        .child(setting_row(
            theme,
            "Zoom",
            "Document zoom over the sizes above. Ctrl/Cmd + and Ctrl/Cmd - step it, \
             Ctrl/Cmd+0 resets it; the level is remembered across restarts.",
            stack::row()
                .items_center()
                .gap(px(6.0))
                .child(small_button(
                    theme,
                    SharedString::from("font-zoom-out"),
                    "\u{2212}",
                    false,
                    cx.listener(|this, _, _, cx| this.step_zoom(-1.0, cx)),
                ))
                .child(
                    gpui::div()
                        .min_w(px(120.0))
                        .text_size(px(12.0))
                        .text_color(theme.text)
                        .child(zoom_label),
                )
                .child(small_button(
                    theme,
                    SharedString::from("font-zoom-in"),
                    "+",
                    false,
                    cx.listener(|this, _, _, cx| this.step_zoom(1.0, cx)),
                ))
                .child(small_button(
                    theme,
                    SharedString::from("font-zoom-reset"),
                    "Reset",
                    fonts.zoom.abs() < f32::EPSILON,
                    cx.listener(|this, _, _, cx| this.reset_zoom(cx)),
                ))
                .into_any_element(),
        ))
        .child(stack::row().py(px(4.0)).child(small_button(
            theme,
            SharedString::from("fonts-reset"),
            "Reset all fonts",
            false,
            cx.listener(|this, _, _, cx| {
                this.update_fonts(cx, |fonts| {
                    *fonts = crate::fonts::FontSettings::default();
                });
            }),
        )));
    col.into_any_element()
}

fn font_slot_row(
    app: &NotesApp,
    theme: &Theme,
    slot: crate::fonts::FontSlot,
    fonts: &crate::fonts::FontSettings,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let family = fonts.family(slot).map(str::to_string);
    let size = fonts.size(slot);
    let (lo, hi) = slot.size_range();
    let slider_id: &'static str = match slot {
        crate::fonts::FontSlot::Editor => "font-editor-size",
        crate::fonts::FontSlot::Reading => "font-reading-size",
        crate::fonts::FontSlot::Mono => "font-mono-size",
    };
    let hover = theme.element_hover;
    let open = app.font_picker() == Some(slot);

    let mut col = stack::column()
        .gap(px(2.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            stack::row()
                .items_start()
                .gap(px(16.0))
                .child(
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.0))
                        .child(
                            gpui::div()
                                .text_size(px(14.0))
                                .text_color(theme.text)
                                .child(slot.label()),
                        )
                        .child(
                            gpui::div()
                                .text_size(px(12.0))
                                .text_color(theme.text_muted)
                                .child(slot.description()),
                        ),
                )
                .child(
                    gpui::div()
                        .id(SharedString::from(format!("font-picker-{}", slot.id())))
                        .min_w(px(200.0))
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(theme.surface_raised)
                        .border_1()
                        .border_color(if open {
                            theme.accent
                        } else {
                            theme.border_faint
                        })
                        .text_size(px(13.0))
                        .text_color(theme.text)
                        .hover(move |s| s.bg(hover))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_font_picker(slot, cx);
                        }))
                        .child(match &family {
                            Some(name) => format!("{name}  \u{25be}"),
                            None => "System default  \u{25be}".to_string(),
                        }),
                ),
        )
        .child(theme_slider(
            theme,
            slider_id,
            "Size",
            (size - lo) / (hi - lo),
            format!("{size:.1}pt"),
            cx,
            move |this, f, cx| {
                this.update_fonts(cx, |fonts| {
                    fonts.set_size(slot, lo + f * (hi - lo));
                });
            },
        ))
        .child(font_preview(theme, slot, fonts));

    if open {
        col = col.child(font_picker_list(app, theme, slot, fonts, cx));
    }
    col.into_any_element()
}

/// The slot's sample, set in its family at its effective
/// (zoomed) size, so the row itself is the live preview.
fn font_preview(
    theme: &Theme,
    slot: crate::fonts::FontSlot,
    fonts: &crate::fonts::FontSettings,
) -> AnyElement {
    let family: SharedString = match fonts.family(slot) {
        Some(name) => name.to_string().into(),
        None => match slot {
            crate::fonts::FontSlot::Editor => theme.font_sans.clone(),
            crate::fonts::FontSlot::Reading => theme.font_body.clone(),
            crate::fonts::FontSlot::Mono => theme.font_mono.clone(),
        },
    };
    let size = fonts.effective_size(slot).min(30.0);
    gpui::div()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.border_faint)
        .font_family(family)
        .text_size(px(size))
        .line_height(px(size * 1.35))
        .text_color(theme.text)
        .child(slot.sample())
        .into_any_element()
}

/// The open picker: filter field over the bundled + system
/// families, each row in its own face, current choice marked.
fn font_picker_list(
    app: &NotesApp,
    theme: &Theme,
    slot: crate::fonts::FontSlot,
    fonts: &crate::fonts::FontSettings,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let query = app.font_filter_field().read(cx).content().to_string();
    let families = crate::fonts::available_families();
    const SHOWN: usize = 80;
    let shown = crate::fonts::filter_families(families, &query, SHOWN);
    let current = fonts.family(slot).map(str::to_string);
    let hover = theme.element_hover;

    let mut list = stack::column().gap(px(2.0));
    // System default first: clearing the slot is a choice too.
    list = list.child(font_picker_row(
        theme,
        slot,
        None,
        "System default",
        current.is_none(),
        hover,
        cx,
    ));
    for name in &shown {
        let bundled = crate::fonts::is_bundled(name);
        let label = if bundled {
            format!("{name}  (bundled)")
        } else {
            name.to_string()
        };
        list = list.child(font_picker_row(
            theme,
            slot,
            Some(name.to_string()),
            &label,
            current.as_deref() == Some(name),
            hover,
            cx,
        ));
    }
    if shown.is_empty() {
        list = list.child(
            gpui::div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(px(12.0))
                .text_color(theme.text_faint)
                .child(format!("No font family matches \u{201c}{query}\u{201d}.")),
        );
    }

    stack::column()
        .gap(px(6.0))
        .p(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_raised)
        .child(
            gpui::div()
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(format!(
                    "Choose the {} family \u{2014} {} installed, bundled faces first",
                    slot.id(),
                    families.len()
                )),
        )
        .child(app.font_filter_field())
        .child(
            gpui::div()
                .id(SharedString::from(format!("font-list-{}", slot.id())))
                .max_h(px(240.0))
                .overflow_y_scroll()
                .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .child(list),
        )
        .when(shown.len() >= SHOWN, |col| {
            col.child(
                gpui::div()
                    .text_size(px(11.0))
                    .text_color(theme.text_faint)
                    .child(format!(
                        "Showing the first {SHOWN} \u{2014} filter to narrow."
                    )),
            )
        })
        .into_any_element()
}

fn font_picker_row(
    theme: &Theme,
    slot: crate::fonts::FontSlot,
    family: Option<String>,
    label: &str,
    active: bool,
    hover: gpui::Hsla,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let preview_family = family.clone();
    let mut row = gpui::div()
        .id(SharedString::from(format!(
            "font-choice-{}-{}",
            slot.id(),
            family.as_deref().unwrap_or("system-default")
        )))
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(if active {
            theme.element_active
        } else {
            gpui::transparent_black()
        })
        .hover(move |s| s.bg(hover))
        .text_size(px(13.0))
        .text_color(if active { theme.accent } else { theme.text })
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.set_font_family(slot, family.clone(), cx);
        }))
        .child(label.to_string());
    if let Some(name) = &preview_family {
        row = row.font_family(SharedString::from(name.clone()));
    }
    row.into_any_element()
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
                .border_color(if active {
                    theme.accent
                } else {
                    theme.border_faint
                })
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
                    cx.listener(move |this, _, _, cx| this.delete_saved_theme(&delete_name, cx)),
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
                this.update_custom_theme(cx, |c| c.accent_chroma = f * range::ACCENT_CHROMA_MAX)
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
        "Interface font size",
        (custom.font_size - range::FONT_SIZE.0) / (range::FONT_SIZE.1 - range::FONT_SIZE.0),
        format!("{:.1}pt", custom.font_size),
        cx,
        |this, f, cx| {
            this.update_custom_theme(cx, |c| {
                c.font_size = ((range::FONT_SIZE.0 + f * (range::FONT_SIZE.1 - range::FONT_SIZE.0))
                    * 2.0)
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
                    ((range::LINE_WIDTH.0 + f * (range::LINE_WIDTH.1 - range::LINE_WIDTH.0)) / 10.0)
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
        .on_drag_move(cx.listener(
            move |this, event: &gpui::DragMoveEvent<SliderDrag>, _, cx| {
                let Some(f) = slider_fraction(event, id, cx) else {
                    return;
                };
                on_fraction(this, f, cx);
            },
        ));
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
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_color_picker(slot, cx)),
                    ),
            )
            .child(
                gpui::div()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(
                        override_hex
                            .clone()
                            .unwrap_or_else(|| "Family default".into()),
                    ),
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
        .bg(if active {
            theme.accent
        } else {
            theme.surface_raised
        })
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

fn theme_card(
    app: &NotesApp,
    theme: &Theme,
    def: themes::ThemeDef,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let name = def.name;
    let active = app.theme_name() == name;
    let preview = if active {
        themes::build_custom(&def, app.settings().glass_opacity, app.custom_theme())
    } else {
        themes::build(&def, app.settings().glass_opacity)
    };
    let border = if active {
        theme.accent
    } else {
        theme.border_faint
    };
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
        .child(
            gpui::div()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(4.0))
                .bg(preview.bg)
                .border_1()
                .border_color(theme.border_faint),
        )
        .child(
            gpui::div()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(4.0))
                .bg(preview.surface)
                .border_1()
                .border_color(theme.border_faint),
        )
        .child(
            gpui::div()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(4.0))
                .bg(preview.accent)
                .border_1()
                .border_color(theme.border_faint),
        )
        .child(
            gpui::div()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(4.0))
                .bg(preview.text)
                .border_1()
                .border_color(theme.border_faint),
        );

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
            gpui::div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(gpui::div().text_size(px(13.0)).text_color(text).child(name))
                .child(
                    gpui::div()
                        .text_size(px(10.0))
                        .text_color(theme.text_faint)
                        .child(kind),
                ),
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

fn mode_button(
    theme: &Theme,
    label: &str,
    active: bool,
    appearance: Appearance,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let hover = theme.element_hover;
    let bg = if active {
        theme.accent
    } else {
        theme.surface_raised
    };
    let text = if active {
        theme.on_accent
    } else {
        theme.text_muted
    };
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

/// Explorer sort mode as three chips, like the tab-width picker.
fn explorer_sort_picker(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use crate::explorer_ops::SortMode;
    let current = app.explorer_sort();
    let mut row = stack::row().gap(px(6.0));
    for (mode, label) in [
        (SortMode::NameAsc, "A\u{2192}Z"),
        (SortMode::NameDesc, "Z\u{2192}A"),
        (SortMode::Manual, "Manual"),
    ] {
        let active = mode == current;
        let hover = theme.element_hover;
        let bg = if active {
            theme.accent
        } else {
            theme.surface_raised
        };
        let text = if active {
            theme.on_accent
        } else {
            theme.text_muted
        };
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("explorer-sort-{}", mode.id())))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(bg)
                .text_size(px(13.0))
                .text_color(text)
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.set_explorer_sort(mode, cx)))
                .child(label),
        );
    }
    row.into_any_element()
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
        action_button(
            theme,
            "open-another-vault",
            "Open vault…",
            cx.listener(|this, _, window, cx| {
                this.open_another_vault(window, cx);
            }),
        ),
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
        .child(group_title(theme, "File explorer"))
        .child(setting_row(
            theme,
            "Sort order",
            "How files and folders are ordered in the explorer. Manual order is yours: drag a file onto a sibling to reorder it, or use Move up/down in a row's context menu. The explorer header button cycles the same modes.",
            explorer_sort_picker(app, theme, cx),
        ))
        .child(setting_row(
            theme,
            "Show unsupported files",
            "Show files MindVault cannot open itself (archives and unknown types) in the explorer. Clicking one opens it in the system's default application. Notes, canvases, bases, images, PDFs, audio and video always show.",
            toggle_switch(
                theme,
                app.show_unsupported_files(),
                "show-unsupported-toggle",
                cx.listener(|this, _, _, cx| this.toggle_show_unsupported_files(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Auto-reveal active file",
            "Expand the active file's folders and highlight it in the explorer whenever you navigate to a note.",
            toggle_switch(
                theme,
                app.auto_reveal_active_file(),
                "auto-reveal-toggle",
                cx.listener(|this, _, _, cx| this.toggle_auto_reveal_active_file(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Excluded files",
            "Comma-separated patterns for this vault, e.g. \u{201c}archive, *.tmp, drafts/**\u{201d}. Matching files and folders are hidden from the explorer and left out of the index and search. A plain name matches at any depth; * stays within one path segment, ** spans segments.",
            gpui::div()
                .w(px(220.0))
                .child(app.excluded_field())
                .into_any_element(),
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
        .child(group_title(theme, "Print & export"))
        .child(setting_row(
            theme,
            "Embed images in HTML export",
            "Inline local images as data URIs so a single-file HTML export is self-contained and a site export needs no asset files. Off: site export copies image files alongside the pages; single-file HTML keeps relative paths. Mermaid diagrams always export as inline SVG.",
            toggle_switch(
                theme,
                app.settings().export_embed_images,
                "export-embed-images-toggle",
                cx.listener(|this, _, _, cx| this.toggle_export_embed_images(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Include note title in exports",
            "Add the note title as a heading when the note does not start with one (HTML, plain text and site pages).",
            toggle_switch(
                theme,
                app.settings().export_include_title,
                "export-include-title-toggle",
                cx.listener(|this, _, _, cx| this.toggle_export_include_title(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Open exported site",
            "Open the site index in the default browser after Export vault as static site. DOCX/ODT export uses the pandoc program when installed; print uses lp when present and otherwise opens the PDF in your viewer.",
            toggle_switch(
                theme,
                app.settings().export_open_site,
                "export-open-site-toggle",
                cx.listener(|this, _, _, cx| this.toggle_export_open_site(cx)),
            ),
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

fn auto_commit_mode_control(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    use crate::git::AutoCommitMode;
    let current = app.settings().git_auto_commit.mode;
    let mut row = stack::row().gap(px(6.0));
    for mode in [
        AutoCommitMode::Off,
        AutoCommitMode::OnSave,
        AutoCommitMode::Interval,
    ] {
        let active = current == mode;
        let hover = theme.element_hover;
        let bg = if active {
            theme.accent
        } else {
            theme.surface_raised
        };
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!(
                    "git-auto-commit-{}",
                    mode.label()
                )))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(bg)
                .text_size(px(13.0))
                .text_color(if active {
                    theme.on_accent
                } else {
                    theme.text_muted
                })
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(
                    cx.listener(move |this, _, _, cx| this.set_git_auto_commit_mode(mode, cx)),
                )
                .child(mode.label()),
        );
    }
    row.into_any_element()
}

fn auto_commit_interval_control(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let current = app.settings().git_auto_commit.interval_minutes;
    let mut row = stack::row().gap(px(6.0));
    for minutes in [5_u32, 15, 30, 60] {
        let active = current == minutes;
        let hover = theme.element_hover;
        let bg = if active {
            theme.accent
        } else {
            theme.surface_raised
        };
        row =
            row.child(
                gpui::div()
                    .id(SharedString::from(format!(
                        "git-auto-commit-interval-{minutes}"
                    )))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .bg(bg)
                    .text_size(px(13.0))
                    .text_color(if active {
                        theme.on_accent
                    } else {
                        theme.text_muted
                    })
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

/// One recent-vault row in the switcher: name + path, click to switch,
/// ✕ to forget it. The current vault and missing folders are marked and
/// do not switch.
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
    let name_color = if exists || is_current {
        theme.text
    } else {
        theme.text_faint
    };
    let hover = theme.element_hover;
    let switch_path = path.to_path_buf();
    let remove_path = path.to_path_buf();
    let mut row = stack::row()
        .id(SharedString::from(format!(
            "recent-vault-{}",
            path.display()
        )))
        .w_full()
        .items_center()
        .gap(px(12.0))
        .py(px(10.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(if is_current {
            theme.accent
        } else {
            theme.border_faint
        })
        .child(
            ui::icons::icon(glyph::Vault)
                .size(px(16.0))
                .text_color(theme.text_muted),
        )
        .child(
            stack::column()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    gpui::div()
                        .text_size(px(13.0))
                        .text_color(name_color)
                        .child(name),
                )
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
                .text_color(if is_current {
                    theme.accent
                } else {
                    theme.text_muted
                })
                .child(status),
        );
    if !is_current {
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!(
                    "recent-vault-remove-{}",
                    path.display()
                )))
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
                .child(
                    ui::icons::icon(glyph::X)
                        .size(px(12.0))
                        .text_color(theme.text_muted),
                ),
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
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(id.into())
        .role(gpui::Role::Button)
        .aria_label(label)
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
    let id: gpui::ElementId = id.into();
    // Switch role + name + state for the a11y tree (Wave 11): the id
    // is a descriptive slug ("readable-line-length-toggle").
    let name = if let gpui::ElementId::Name(name) = &id {
        crate::shell::a11y_name(name.trim_end_matches("-toggle"))
    } else {
        "Toggle".to_string()
    };
    gpui::div()
        .id(id)
        .role(gpui::Role::Switch)
        .aria_label(name)
        .aria_toggled(if enabled {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .cursor_pointer()
        .on_click(on_click)
        .child(theme.toggle(enabled))
        .into_any_element()
}

/// Tab size as three chips — 2, 4, 8 — the sizes Obsidian offers.
fn tab_width_picker(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let current = app.settings().indent_tab_width;
    let mut row = stack::row().gap(px(6.0));
    for width in [2u8, 4, 8] {
        let active = width == current;
        let hover = theme.element_hover;
        let bg = if active {
            theme.accent
        } else {
            theme.surface_raised
        };
        let text = if active {
            theme.on_accent
        } else {
            theme.text_muted
        };
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("indent-tab-width-{width}")))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(bg)
                .text_size(px(13.0))
                .text_color(text)
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.set_indent_tab_width(width, cx)))
                .child(width.to_string()),
        );
    }
    row.into_any_element()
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
        .child(setting_row(
            theme,
            "Typewriter / focus mode",
            "Keep the caret line centred while you write and dim the paragraphs around it.",
            toggle_switch(
                theme,
                app.focus_mode(),
                "focus-mode-toggle",
                cx.listener(|this, _, _, cx| this.toggle_focus_mode(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Show line numbers",
            "Number the lines in source mode.",
            toggle_switch(
                theme,
                app.line_numbers(),
                "line-numbers-toggle",
                cx.listener(|this, _, _, cx| this.toggle_line_numbers(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Render math",
            "Typeset $inline$ and $$block$$ LaTeX. Off shows the TeX source instead.",
            toggle_switch(
                theme,
                app.render_math(),
                "render-math-toggle",
                cx.listener(|this, _, _, cx| this.toggle_render_math(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Indent using tabs",
            "Tab indents with a tab character. Off indents with spaces, tab size at a time. In live preview Tab nests list items either way.",
            toggle_switch(
                theme,
                app.settings().indent_use_tabs,
                "indent-use-tabs-toggle",
                cx.listener(|this, _, _, cx| this.toggle_indent_use_tabs(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Tab size",
            "Spaces per indent level when indenting with spaces, and what Shift-Tab takes back.",
            tab_width_picker(app, theme, cx),
        ))
        .child(setting_row(
            theme,
            "Auto pair brackets and markdown syntax",
            "Typing (, [, {, quotes, **, [[, ==, $ and friends inserts the closing half; typing over it steps over it, typing one over a selection wraps it, and backspace in an empty pair takes both halves.",
            toggle_switch(
                theme,
                app.settings().auto_pair,
                "auto-pair-toggle",
                cx.listener(|this, _, _, cx| this.toggle_auto_pair(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Strict line breaks",
            "A single newline is a space, as in standard Markdown; a line break needs a blank line, two trailing spaces, or a trailing backslash. Off, a single newline breaks the line, as in Obsidian by default.",
            toggle_switch(
                theme,
                app.settings().strict_line_breaks,
                "strict-line-breaks-toggle",
                cx.listener(|this, _, _, cx| this.toggle_strict_line_breaks(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Fold heading",
            "Fold all content under a heading by selecting the collapse icon next to it.",
            toggle_switch(
                theme,
                app.settings().fold_heading,
                "fold-heading-toggle",
                cx.listener(|this, _, _, cx| this.toggle_fold_heading(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Fold indent",
            "Fold part of an indentation, such as lists, by selecting the collapse icon.",
            toggle_switch(
                theme,
                app.settings().fold_indent,
                "fold-indent-toggle",
                cx.listener(|this, _, _, cx| this.toggle_fold_indent(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Show indentation guides",
            "Show vertical relationship lines between list items.",
            toggle_switch(
                theme,
                app.settings().show_indent_guides,
                "indent-guides-toggle",
                cx.listener(|this, _, _, cx| this.toggle_indent_guides(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Vim key bindings",
            "Modal editing in the editor: normal, insert and visual modes (hjkl, w/b/e, gg/G, dd/yy/p, counts, u and Ctrl+R). Esc returns to normal mode; the current mode shows in the status bar.",
            toggle_switch(
                theme,
                app.vim_enabled(),
                "vim-mode-toggle",
                cx.listener(|this, _, _, cx| this.toggle_vim_mode(cx)),
            ),
        ))
        .child(links_section(app, theme, cx))
        .child(writing_section(app, theme, cx))
        .child(spellcheck_section(app, theme, cx))
        .child(crate::quick_capture::settings_section(app, theme, cx))
        .into_any_element()
}

/// Page preview + backlinks in document (Obsidian's core plugins
/// of those names). Every control writes through immediately.
fn links_section(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let settings = app.settings();
    let mut delays = stack::row().gap(px(6.0));
    for delay_ms in crate::link_intel::PREVIEW_DELAYS_MS {
        let active =
            crate::link_intel::preview_delay_choice(settings.page_preview_delay_ms) == delay_ms;
        let hover = theme.element_hover;
        let bg = if active {
            theme.accent
        } else {
            theme.surface_raised
        };
        let text = if active {
            theme.on_accent
        } else {
            theme.text_muted
        };
        delays = delays.child(
            gpui::div()
                .id(SharedString::from(format!("page-preview-delay-{delay_ms}")))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(bg)
                .text_size(px(13.0))
                .text_color(text)
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .tooltip(|window, cx| {
                    ui::tooltip::Tooltip::text(
                        "How long the pointer rests on a link before its preview opens",
                        window,
                        cx,
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_page_preview_delay(delay_ms, cx);
                }))
                .child(format!("{:.1}s", delay_ms as f32 / 1000.0)),
        );
    }
    stack::column()
        .gap(px(6.0))
        .child(group_title(theme, "Links"))
        .child(setting_row(
            theme,
            "Page preview",
            "Hover a wikilink to preview the note it names — the whole note, \
             or just the heading or block the link points at. The preview \
             scrolls; click its title to open the note. It is read-only: \
             editing happens in the note itself.",
            toggle_switch(
                theme,
                settings.page_preview_enabled,
                "page-preview-toggle",
                cx.listener(|this, _, _, cx| this.toggle_page_preview(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Require Ctrl for page preview",
            "Only preview while Ctrl is held (Cmd on macOS), as in Obsidian. \
             Holding it after the pointer is already resting works too: \
             move slightly, or press it before you hover.",
            toggle_switch(
                theme,
                settings.page_preview_require_ctrl,
                "page-preview-require-ctrl-toggle",
                cx.listener(|this, _, _, cx| this.toggle_page_preview_require_ctrl(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Page preview delay",
            "How long the pointer rests on a link before its preview opens.",
            delays.into_any_element(),
        ))
        .child(setting_row(
            theme,
            "Ctrl+click opens web viewer",
            "Ctrl+click (Cmd on macOS) a web link to read it in the              reader-mode web viewer instead of the system browser.              Plain click still opens your browser; the viewer is a              reader, not a browser — no JavaScript, forms or logins.",
            toggle_switch(
                theme,
                settings.web_ctrl_click_viewer,
                "web-ctrl-click-viewer-toggle",
                cx.listener(|this, _, _, cx| this.toggle_web_ctrl_click_viewer(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Fetch link previews",
            "Fetch title, description and favicon for bookmark cards              and web-link hovers, cached in the vault for offline use.              Off: cards show the host only and nothing is requested              until you open the web viewer yourself.",
            toggle_switch(
                theme,
                settings.link_previews_enabled,
                "link-previews-toggle",
                cx.listener(|this, _, _, cx| this.toggle_link_previews(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Backlinks in document",
            "Show linked and unlinked mentions in a section at the end of \
             every note, collapsible from its header. The Backlinks pane \
             keeps working either way.",
            toggle_switch(
                theme,
                settings.backlinks_in_document,
                "backlinks-in-document-toggle",
                cx.listener(|this, _, _, cx| this.toggle_backlinks_in_document(cx)),
            ),
        ))
        .into_any_element()
}

/// Word goal, insert date/time formats, and the emoji picker. Every
/// control writes through immediately (see `writing.rs`).
fn writing_section(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let now = chrono::Local::now().naive_local();
    let preview =
        |format: &str, fallback: &str| crate::writing::format_insert(now, format, fallback);
    let settings = app.settings();
    stack::column()
        .gap(px(6.0))
        .child(group_title(theme, "Writing"))
        .child(setting_row(
            theme,
            "Word count goal",
            "Default goal for every note, shown as progress in the status bar. \
             Empty or 0 turns it off; a note's word-goal frontmatter overrides it.",
            gpui::div()
                .w(px(120.0))
                .child(app.word_goal_field())
                .into_any_element(),
        ))
        .child(setting_row(
            theme,
            "Date format",
            &format!(
                "Insert date command, moment-style. Now: {}",
                preview(&settings.date_format, crate::writing::DEFAULT_DATE_FORMAT)
            ),
            gpui::div()
                .w(px(220.0))
                .child(app.date_format_field())
                .into_any_element(),
        ))
        .child(setting_row(
            theme,
            "Time format",
            &format!(
                "Insert time command, moment-style. Now: {}",
                preview(&settings.time_format, crate::writing::DEFAULT_TIME_FORMAT)
            ),
            gpui::div()
                .w(px(220.0))
                .child(app.time_format_field())
                .into_any_element(),
        ))
        .child(setting_row(
            theme,
            "Date and time format",
            &format!(
                "Insert date and time command, moment-style. Now: {}",
                preview(
                    &settings.datetime_format,
                    crate::writing::DEFAULT_DATETIME_FORMAT
                )
            ),
            gpui::div()
                .w(px(220.0))
                .child(app.datetime_format_field())
                .into_any_element(),
        ))
        .child(setting_row(
            theme,
            "Emoji picker",
            "Typing : opens shortcode autocomplete (:rocket: and friends) in the editor.",
            toggle_switch(
                theme,
                settings.emoji_picker_enabled,
                "emoji-picker-toggle",
                cx.listener(|this, _, _, cx| this.toggle_emoji_picker(cx)),
            ),
        ))
        .into_any_element()
}

/// Spellcheck toggle, dictionary choice, and this vault's ignore
/// list. Every control writes through immediately (see
/// `spellcheck.rs`); the dictionaries are bundled, so this works
/// offline and only English variants are offered for now.
fn spellcheck_section(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use crate::spellcheck::DictionaryKind;

    let enabled = app.settings().spellcheck_enabled;
    let current = app.settings().spellcheck_dictionary;
    let mut col = stack::column()
        .gap(px(6.0))
        .child(group_title(theme, "Spellcheck"))
        .child(setting_row(
            theme,
            "Spellcheck",
            "Underline misspelled words in live preview. Right-click a \
             word for suggestions or to ignore it in this vault. Code, \
             links, URLs and frontmatter are never checked.",
            toggle_switch(
                theme,
                enabled,
                "spellcheck-toggle",
                cx.listener(|this, _, _, cx| this.toggle_spellcheck(cx)),
            ),
        ));

    let mut dictionaries = stack::row().gap(px(6.0));
    for kind in DictionaryKind::ALL {
        let active = kind == current;
        let hover = theme.element_hover;
        let bg = if active {
            theme.accent
        } else {
            theme.surface_raised
        };
        let text = if active {
            theme.on_accent
        } else {
            theme.text_muted
        };
        dictionaries = dictionaries.child(
            gpui::div()
                .id(SharedString::from(format!(
                    "spellcheck-dictionary-{}",
                    kind.id()
                )))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(bg)
                .text_size(px(13.0))
                .text_color(text)
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_spellcheck_dictionary(kind, cx);
                }))
                .child(kind.label()),
        );
    }
    col = col.child(setting_row(
        theme,
        "Dictionary",
        "Bundled English dictionaries (offline). Other languages are \
         not bundled yet.",
        dictionaries.into_any_element(),
    ));

    let ignored = app.spellcheck_ignored();
    col = col.child(group_title(
        theme,
        &format!("Ignored in this vault ({})", ignored.len()),
    ));
    if ignored.is_empty() {
        col = col.child(
            gpui::div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(
                    "No ignored words yet. Right-click a misspelled word \
                     and choose Ignore to add one.",
                ),
        );
    } else {
        // Bounded display; the full list still applies.
        const SHOWN: usize = 50;
        let hover = theme.element_hover;
        let mut chips = gpui::div().flex().flex_wrap().gap(px(6.0));
        for word in ignored.iter().take(SHOWN) {
            let remove = word.clone();
            chips = chips.child(
                stack::row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(8.0))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border_faint)
                    .text_size(px(12.0))
                    .text_color(theme.text)
                    .child(word.clone())
                    .child(
                        gpui::div()
                            .id(SharedString::from(format!("spellcheck-unignore-{word}")))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .tooltip(|window, cx| {
                                ui::tooltip::Tooltip::text("Stop ignoring this word", window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.spellcheck_unignore(&remove, cx);
                            }))
                            .child(
                                ui::icons::icon(glyph::X)
                                    .size(px(12.0))
                                    .text_color(theme.text_muted),
                            ),
                    ),
            );
        }
        col = col.child(chips);
        if ignored.len() > SHOWN {
            col = col.child(
                gpui::div()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "Showing the first {SHOWN} of {} ignored words.",
                        ignored.len()
                    )),
            );
        }
    }
    col.into_any_element()
}

fn about_tab(theme: &Theme) -> AnyElement {
    stack::column()
        .gap(px(6.0))
        .child(group_title(theme, "App"))
        .child(info_row(theme, "Name", "Application name.", "MindVault"))
        .child(info_row(
            theme,
            "Version",
            "Application version.",
            env!("CARGO_PKG_VERSION"),
        ))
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
                .child(
                    gpui::div()
                        .text_size(px(14.0))
                        .text_color(theme.text)
                        .child(title.to_string()),
                )
                .child(
                    gpui::div()
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .child(description.to_string()),
                ),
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
                    cx.listener(move |this, _, _, cx| this.open_period_note_current(period, cx)),
                ),
            ));
    }
    col.into_any_element()
}

// ---- plugins tab --------------------------------------------------------------
//
// Plugin host v1 (see `plugins.rs` / `context/plugin-api.md`):
// plugins are disabled by default, enabling grants the declared
// permissions except network, every grant is individually
// toggleable, and safe mode stops all plugin code. Every control
// writes through to `<vault>/.mindvault/state.json` immediately and
// reloads the host, so what is shown is what is running.

fn plugins_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let settings = app.plugin_settings();
    let entries = app.plugin_entries();
    let mut col = stack::column().gap(px(6.0));

    col = col
        .child(group_title(theme, "Plugin safety"))
        .child(setting_row(
            theme,
            "Safe mode",
            "Run no plugin code at all in this vault, whatever is enabled below. \
             The escape hatch for a misbehaving plugin: turn it on, then re-enable \
             plugins one at a time.",
            toggle_switch(
                theme,
                settings.safe_mode,
                "plugins-safe-mode-toggle",
                cx.listener(|this, _, _, cx| this.toggle_plugin_safe_mode(cx)),
            ),
        ))
        .child(
            gpui::div()
                .py(px(4.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(
                    "Plugins live in this vault's .mindvault/plugins folder and run \
                     sandboxed (QuickJS): no filesystem or network access except \
                     through the permissions you grant. Plugins are disabled by \
                     default; enabling one grants its declared permissions except \
                     network and secrets, which always need their own toggles. JavaScript inside \
                     notes is never executed.",
                ),
        )
        .child(
            stack::row()
                .gap(px(8.0))
                .py(px(4.0))
                .child(action_button(
                    theme,
                    "plugins-rescan",
                    "Rescan plugins",
                    cx.listener(|this, _, _, cx| this.rescan_plugins(cx)),
                ))
                .child(action_button(
                    theme,
                    "plugins-install-example",
                    "Install example plugin",
                    cx.listener(|this, _, _, cx| this.install_example_plugin(cx)),
                )),
        );

    if app.vault_path().is_none() {
        return col
            .child(
                gpui::div()
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_faint)
                    .child("Open a vault to manage its plugins."),
            )
            .into_any_element();
    }

    col = col.child(group_title(theme, "Installed plugins"));
    if entries.is_empty() {
        col = col.child(
            gpui::div()
                .py(px(8.0))
                .text_size(px(12.0))
                .text_color(theme.text_faint)
                .child(
                    "No plugins in this vault yet. Install the example plugin above, \
                     or copy a plugin folder into .mindvault/plugins/ and rescan.",
                ),
        );
    }

    for entry in &entries {
        col = col.child(plugin_card(app, theme, entry, cx));
    }

    // Secrets: OS-keychain backend status + stored key names.
    // Values never enter the vault and are never shown; the index
    // holds names only so they can be listed and deleted here.
    col = col.child(group_title(theme, "Secrets (OS keychain)"));
    let (status_text, status_color) = match app.plugin_secrets_status() {
        Ok(()) => (
            "OS keychain available. Plugin secrets (API keys, tokens) are stored              there, namespaced per plugin and vault \u{2014} never in the vault.              A plugin needs the secrets permission, which is never granted              automatically."
                .to_string(),
            theme.text_muted,
        ),
        Err(error) => (
            format!(
                "OS keychain unavailable ({error}). Plugins cannot store secrets                  until a credential store is available; MindVault does not fall                  back to storing secrets in the vault or in a plain file."
            ),
            theme.warning,
        ),
    };
    col = col.child(
        gpui::div()
            .py(px(4.0))
            .text_size(px(12.0))
            .text_color(status_color)
            .child(status_text),
    );
    let mut any_secrets = false;
    for (plugin_id, keys) in &settings.secret_keys {
        for key in keys {
            any_secrets = true;
            let (pid, key_name) = (plugin_id.clone(), key.clone());
            col = col.child(setting_row(
                theme,
                &format!("{plugin_id}: {key}"),
                "Stored in the OS keychain. Deleting removes the value; the plugin will need it entered again.",
                action_button(
                    theme,
                    SharedString::from(format!("plugin-secret-delete-{plugin_id}-{key}")),
                    "Delete secret",
                    cx.listener(move |this, _, _, cx| {
                        this.delete_plugin_secret(&pid, &key_name, cx)
                    }),
                ),
            ));
        }
    }
    if !any_secrets {
        col = col.child(
            gpui::div()
                .py(px(4.0))
                .text_size(px(12.0))
                .text_color(theme.text_faint)
                .child("No plugin secrets stored for this vault."),
        );
    }
    col.into_any_element()
}

fn plugin_card(
    app: &NotesApp,
    theme: &Theme,
    entry: &crate::plugins::EntryInfo,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    use crate::plugins::{PluginStatus, SettingKind};

    let settings = app.plugin_settings();
    let plugin_id = entry.id().to_string();
    let enabled = settings.is_enabled(&plugin_id);
    let (name, version, description, author) = match &entry.manifest {
        Some(manifest) => (
            manifest.name.clone(),
            manifest.version.clone(),
            manifest.description.clone(),
            manifest.author.clone().unwrap_or_default(),
        ),
        None => (
            entry.dir_name.clone(),
            String::new(),
            String::new(),
            String::new(),
        ),
    };
    let status_color = match &entry.status {
        PluginStatus::Loaded => theme.success,
        PluginStatus::Failed(_) | PluginStatus::Invalid(_) => theme.danger,
        PluginStatus::SafeMode => theme.warning,
        PluginStatus::Disabled => theme.text_faint,
    };

    let mut card = stack::column()
        .w_full()
        .gap(px(2.0))
        .py(px(10.0))
        .px(px(12.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme.border_faint)
        .bg(theme.surface_card);

    // Header: name + version, status chip, enable toggle.
    let mut header = stack::row()
        .w_full()
        .items_center()
        .gap(px(10.0))
        .child(
            stack::column()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    gpui::div()
                        .text_size(px(14.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(if version.is_empty() {
                            name
                        } else {
                            format!("{name} {version}")
                        }),
                )
                .child(
                    gpui::div()
                        .text_size(px(11.0))
                        .text_color(theme.text_faint)
                        .child(if author.is_empty() {
                            plugin_id.clone()
                        } else {
                            format!("{plugin_id} · by {author}")
                        }),
                ),
        )
        .child(
            gpui::div()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(8.0))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(px(11.0))
                .text_color(status_color)
                .child(entry.status.label()),
        );
    if entry.manifest.is_some() {
        let toggle_id = plugin_id.clone();
        header = header.child(toggle_switch(
            theme,
            enabled,
            SharedString::from(format!("plugin-enabled-{plugin_id}")),
            cx.listener(move |this, _, _, cx| this.toggle_plugin_enabled(&toggle_id, cx)),
        ));
    }
    card = card.child(header);

    if !description.is_empty() {
        card = card.child(
            gpui::div()
                .py(px(2.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(description),
        );
    }

    // The plugin's own settings, host-rendered (loaded plugins only).
    if entry.status == PluginStatus::Loaded {
        for def in &entry.setting_defs {
            let control = match def.kind {
                SettingKind::Toggle => {
                    let value = entry.setting_value(def).as_bool().unwrap_or(false);
                    let (pid, key) = (def.plugin_id.clone(), def.key.clone());
                    toggle_switch(
                        theme,
                        value,
                        SharedString::from(format!("plugin-setting-{}-{}", def.plugin_id, def.key)),
                        cx.listener(move |this, _, _, cx| {
                            this.set_plugin_setting_toggle(&pid, &key, !value, cx)
                        }),
                    )
                }
                SettingKind::Text => match app.plugin_setting_field(&def.plugin_id, &def.key) {
                    Some(field) => gpui::div().w(px(220.0)).child(field).into_any_element(),
                    None => gpui::div()
                        .text_size(px(12.0))
                        .text_color(theme.text_faint)
                        .child(
                            entry
                                .setting_value(def)
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                        )
                        .into_any_element(),
                },
            };
            card = card.child(setting_row(theme, &def.title, &def.description, control));
        }
    }

    // Declared permissions: grant toggles once enabled, a plain list
    // before that (enabling grants all but network).
    if let Some(manifest) = &entry.manifest {
        if manifest.permissions.is_empty() {
            card = card.child(
                gpui::div()
                    .py(px(2.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_faint)
                    .child("Declares no permissions."),
            );
        } else if enabled {
            for permission in &manifest.permissions {
                let granted = settings.grants(&plugin_id).contains(permission);
                let (pid, permission) = (plugin_id.clone(), *permission);
                card = card.child(setting_row(
                    theme,
                    permission.label(),
                    permission.description(),
                    toggle_switch(
                        theme,
                        granted,
                        SharedString::from(format!(
                            "plugin-grant-{}-{}",
                            plugin_id,
                            permission.as_str()
                        )),
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_plugin_grant(&pid, permission, cx)
                        }),
                    ),
                ));
            }
        } else {
            let declared = manifest
                .permissions
                .iter()
                .map(|permission| permission.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            card = card.child(
                gpui::div()
                    .py(px(2.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "Declares: {declared}. Enabling grants these except network/secrets."
                    )),
            );
        }
    }

    // What the loaded plugin registered, in plain words.
    if entry.status == PluginStatus::Loaded {
        let mut registered: Vec<String> = Vec::new();
        for command in &entry.commands {
            registered.push(format!("Command: {}", command.title));
        }
        for item in &entry.ribbon {
            registered.push(format!("Ribbon: {}", item.title));
        }
        for language in &entry.fence_languages {
            registered.push(format!("Fence: ```{language}"));
        }
        if entry.post_processor_count > 0 {
            registered.push(format!(
                "Markdown post-processors: {}",
                entry.post_processor_count
            ));
        }
        if !registered.is_empty() {
            card = card.child(
                gpui::div()
                    .py(px(2.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_faint)
                    .child(registered.join("  ·  ")),
            );
        }
    }

    // Recent log lines (console.* and host errors).
    if !entry.log.is_empty() {
        let mut log = stack::column()
            .gap(px(1.0))
            .py(px(4.0))
            .px(px(8.0))
            .rounded(px(8.0))
            .bg(theme.surface_raised);
        for line in entry.log.iter().rev().take(6).rev() {
            log = log.child(
                gpui::div()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(line.clone()),
            );
        }
        card = card.child(log);
    }

    card.into_any_element()
}
