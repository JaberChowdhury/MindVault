//! Obsidian-style settings modal: left category nav, right content pane.

use gpui::{AnyElement, Context, SharedString, Window, prelude::*, px};
use theme::{Appearance, Theme};
use ui::icons::glyph;
use ui::scroll::{self, Axes};
use ui::stack;

use crate::app::NotesApp;
use crate::i18n::{self, Locale};
use crate::modal;
use crate::themes;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Appearance,
    Editor,
    FilesLinks,
    Hotkeys,
    Migration,
    CorePlugins,
    Templates,
    Canvas,
    Linter,
    Ai,
    Plugins,
    About,
}

impl SettingsTab {
    pub const ALL: [Self; 13] = [
        Self::General,
        Self::Appearance,
        Self::Editor,
        Self::FilesLinks,
        Self::Hotkeys,
        Self::Migration,
        Self::CorePlugins,
        Self::Templates,
        Self::Canvas,
        Self::Linter,
        Self::Ai,
        Self::Plugins,
        Self::About,
    ];

    /// Nav groups, Obsidian's shape: options, then the built-in
    /// feature modules, then community plugins.
    pub const GROUPS: [(&'static str, &'static [Self]); 3] = [
        (
            "Options",
            &[
                Self::General,
                Self::Appearance,
                Self::Editor,
                Self::FilesLinks,
                Self::Hotkeys,
                Self::Migration,
                Self::About,
            ],
        ),
        (
            "Core plugins",
            &[
                Self::CorePlugins,
                Self::Templates,
                Self::Canvas,
                Self::Linter,
                Self::Ai,
            ],
        ),
        ("Community plugins", &[Self::Plugins]),
    ];

    /// Stable lowercase id (screenshot seeds, search registry).
    pub fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Editor => "editor",
            Self::FilesLinks => "files-links",
            Self::Hotkeys => "hotkeys",
            Self::Migration => "migration",
            Self::CorePlugins => "core-plugins",
            Self::Templates => "templates",
            Self::Canvas => "canvas",
            Self::Linter => "linter",
            Self::Ai => "ai",
            Self::Plugins => "plugins",
            Self::About => "about",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Editor => "Editor",
            Self::FilesLinks => "Files & links",
            Self::Hotkeys => "Hotkeys",
            Self::Migration => "Migration",
            Self::CorePlugins => "Core plugins",
            Self::Templates => "Templates",
            Self::Canvas => "Canvas",
            Self::Linter => "Linter",
            Self::Ai => "AI",
            Self::Plugins => "Community plugins",
            Self::About => "About",
        }
    }

    pub fn icon(self) -> &'static [u8] {
        match self {
            Self::General => glyph::Settings2,
            Self::Appearance => glyph::Palette,
            Self::Editor => glyph::SquarePen,
            Self::FilesLinks => glyph::Link2,
            Self::Hotkeys => glyph::Keyboard,
            Self::Migration => glyph::ArrowRightLeft,
            Self::CorePlugins => glyph::LayoutGrid,
            Self::Templates => glyph::CopyPlus,
            Self::Canvas => glyph::Frame,
            Self::Linter => glyph::Sparkles,
            Self::Ai => glyph::Sparkles,
            Self::Plugins => glyph::Gem,
            Self::About => glyph::Info,
        }
    }

    #[allow(dead_code)]
    pub fn description(self) -> &'static str {
        match self {
            Self::General => {
                "Vault, saving, search and app-wide basics. Rows say whether they apply to this vault or every vault."
            }
            Self::Appearance => "Themes, fonts, accent and interface chrome.",
            Self::Editor => "How notes open, edit and display.",
            Self::FilesLinks => {
                "Where new files go, how links are written, and what deleting does. Stored per vault."
            }
            Self::Hotkeys => "Keyboard shortcuts: filter, conflicts, rebinding and ribbon pins.",
            Self::Migration => {
                "Import an Obsidian vault's configuration and manage named hotkey profiles."
            }
            Self::CorePlugins => {
                "Turn built-in feature modules on or off. A disabled module's commands, ribbon buttons and panes go away."
            }
            Self::Templates => "Templates folder and periodic (daily/weekly/…) notes.",
            Self::Canvas => "Canvas behaviour: snapping, card names and where new canvases go.",
            Self::Linter => "Format-on-save and per-rule formatting for this vault.",
            Self::Ai => {
                "Semantic search is local and offline. AI chat is optional, bring-your-own-key, and off until you enable it."
            }
            Self::Plugins => "Sandboxed JavaScript plugins for this vault, capability-gated.",
            Self::About => "Version, config locations and app information.",
        }
    }

    /// Nav/header name in the chosen interface language
    /// (`settings.tab.*` in `app/locales/`); `name()` stays the
    /// English registry name search and tests key on.
    pub fn name_localized(self, locale: Locale) -> &'static str {
        i18n::t(
            locale,
            match self {
                Self::General => "settings.tab.general",
                Self::Appearance => "settings.tab.appearance",
                Self::Editor => "settings.tab.editor",
                Self::FilesLinks => "settings.tab.files_links",
                Self::Hotkeys => "settings.tab.hotkeys",
                Self::Migration => "settings.tab.migration",
                Self::CorePlugins => "settings.tab.core_plugins",
                Self::Templates => "settings.tab.templates",
                Self::Canvas => "settings.tab.canvas",
                Self::Linter => "settings.tab.linter",
                Self::Ai => "settings.tab.ai",
                Self::Plugins => "settings.tab.plugins",
                Self::About => "settings.tab.about",
            },
        )
    }

    /// Header description in the chosen interface language.
    pub fn description_localized(self, locale: Locale) -> &'static str {
        i18n::t(
            locale,
            match self {
                Self::General => "settings.tab.general.desc",
                Self::Appearance => "settings.tab.appearance.desc",
                Self::Editor => "settings.tab.editor.desc",
                Self::FilesLinks => "settings.tab.files_links.desc",
                Self::Hotkeys => "settings.tab.hotkeys.desc",
                Self::Migration => "settings.tab.migration.desc",
                Self::CorePlugins => "settings.tab.core_plugins.desc",
                Self::Templates => "settings.tab.templates.desc",
                Self::Canvas => "settings.tab.canvas.desc",
                Self::Linter => "settings.tab.linter.desc",
                Self::Ai => "settings.tab.ai.desc",
                Self::Plugins => "settings.tab.plugins.desc",
                Self::About => "settings.tab.about.desc",
            },
        )
    }
}

/// The language picker is a `Choice` like every other
/// choice-valued setting; labels are each language's own name,
/// except System, which the picker localises at paint time.
impl Choice for Locale {
    const ALL: &'static [Self] = Locale::ALL;
    fn id(self) -> &'static str {
        Locale::id(self)
    }
    fn label(self) -> &'static str {
        Locale::label(self)
    }
}

/// One choice-valued setting's options: stable id (persisted),
/// label (shown). Every choice setting below is one of these
/// enums, so the UI chips, the persisted string and the tests
/// all read the same table.
pub trait Choice: Copy + PartialEq + 'static {
    const ALL: &'static [Self];
    fn id(self) -> &'static str;
    fn label(self) -> &'static str;
    fn from_id(id: &str) -> Self
    where
        Self: Sized,
    {
        Self::ALL
            .iter()
            .copied()
            .find(|choice| choice.id() == id)
            .unwrap_or(Self::ALL[0])
    }
}

macro_rules! choice_enum {
    ($name:ident, ($first:ident, $first_id:literal, $first_label:literal) $(, ($variant:ident, $id:literal, $label:literal))* $(,)?) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub enum $name {
            #[default]
            $first,
            $($variant),*
        }
        impl Choice for $name {
            const ALL: &'static [Self] = &[Self::$first, $(Self::$variant),*];
            fn id(self) -> &'static str {
                match self {
                    Self::$first => $first_id,
                    $(Self::$variant => $id),*
                }
            }
            fn label(self) -> &'static str {
                match self {
                    Self::$first => $first_label,
                    $(Self::$variant => $label),*
                }
            }
        }
    };
}

choice_enum!(
    DefaultView,
    (Editing, "editing", "Editing view"),
    (Reading, "reading", "Reading view"),
);
choice_enum!(
    DefaultEditingMode,
    (LivePreview, "live-preview", "Live Preview"),
    (Source, "source", "Source mode"),
);
choice_enum!(
    PropertiesDisplay,
    (Visible, "visible", "Visible"),
    (Source, "source", "Source"),
    (Hidden, "hidden", "Hidden"),
);
choice_enum!(
    DeleteAttachments,
    (Ask, "ask", "Ask each time"),
    (Always, "always", "Always delete"),
    (Never, "never", "Never delete"),
);
choice_enum!(
    DefaultFileToOpen,
    (LastOpened, "last-opened", "Last opened"),
    (NewTab, "new-tab", "New tab"),
);
choice_enum!(
    NewNotesLocation,
    (VaultRoot, "vault-root", "Vault folder"),
    (SameFolder, "same-folder", "Same folder as current file"),
    (
        SpecifiedFolder,
        "specified-folder",
        "In the folder specified below"
    ),
);
choice_enum!(
    LinkPathStyle,
    (Shortest, "shortest", "Shortest path when possible"),
    (Relative, "relative", "Relative path to file"),
    (Absolute, "absolute", "Absolute path in vault"),
);
choice_enum!(
    WindowFrameStyle,
    (MindVault, "mindvault", "MindVault frame"),
    (Native, "native", "Native frame"),
);
choice_enum!(
    CanvasCardNames,
    (Always, "always", "Always"),
    (Never, "never", "Never"),
);
// HotkeyFilter lives in commands.rs (one canonical enum; the
// settings and keys workers each built one in Wave 11).

pub struct SettingsState {
    pub open: bool,
    pub tab: SettingsTab,
    pub glass_opacity: u8,
    /// Corner curvature G0-G3 (global, write-through; G2 default).
    pub corner_curve: theme::CornerCurve,
    /// Follow the OS accent colour (global, write-through; see
    /// `platform::system_accent`). Overrides the custom accent.
    pub use_system_accent: bool,
    /// Custom app icon path (global; Linux desktop-entry override,
    /// see `platform::apply_custom_icon`). Empty = packaged icon.
    pub custom_icon: String,
    /// Open Settings in its own window instead of the modal
    /// (global, write-through; see `settings_window.rs`). The
    /// modal's pop-out button opens the window once regardless.
    pub settings_in_window: bool,
    /// Window frame style (global, write-through): MindVault's
    /// own chrome, or the OS-native frame. GPUI takes the choice
    /// at window creation, so it applies to new windows and
    /// after a restart (see `settings_window::frame_options`).
    pub window_frame: WindowFrameStyle,
    /// Session only: Settings is currently up in its own window
    /// for this app, so the main window must not also paint the
    /// modal. Set by `settings_window::open`, cleared when that
    /// window closes.
    pub in_own_window: bool,
    /// Startup phase breakdown this session, ms per phase
    /// (session only; About tab + slow-startup notice).
    pub startup_breakdown: Vec<(String, u64)>,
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
    /// Hold-Ctrl/Cmd which-key shortcut hints (global, write-through;
    /// on by default). Off never shows the panel.
    pub whichkey_hints: bool,
    /// Folder inside the vault where pasted/dropped images are stored,
    /// relative to the vault root (see `attachments.rs`).
    pub attachments_folder: String,
    /// MCP server master switch for the open vault (per-vault,
    /// persisted in `.mindvault/state.json`; off by default). See
    /// `mcp.rs` / `docs/mcp.md`.
    /// Git auto-commit for the open vault (per-vault, off by
    /// default; see `git.rs` / `git_panel.rs`).
    pub git_auto_commit: crate::git::GitAutoCommitSettings,
    /// Sync strategy for the open vault: git sync + WebDAV/S3 remote
    /// target (per vault, opt-in, off by default; see `sync.rs`).
    /// The secret is never here — OS keychain only.
    pub sync: crate::sync::SyncSettings,
    pub mcp_enabled: bool,
    /// MCP write capability for the open vault; only takes effect
    /// while `mcp_enabled` is on.
    pub mcp_allow_write: bool,
    /// Search panel: snippet context under results (global,
    /// write-through; see `search.rs`).
    pub search_show_context: bool,
    /// Search panel: sort by title instead of BM25 relevance.
    pub search_sort_title: bool,
    /// Local-first AI (global, write-through; on by default):
    /// on-device hashing TF-IDF embeddings power the Related
    /// notes pane. No cloud, no account, no network — see
    /// `local_ai.rs` / `docs/local-ai.md`. Off stops indexing
    /// and empties the pane; the cached index file is left alone.
    pub local_ai_enabled: bool,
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
    /// Publish (global, write-through; see `publish.rs`): site
    /// colour scheme, selection scope, preview after publishing.
    pub publish_theme: crate::export::SiteTheme,
    pub publish_scope: crate::publish::PublishScope,
    pub publish_open_preview: bool,
    // ---- Wave 11 settings completeness -----------------------------------
    /// Interface chrome (global, write-through): the ribbon rail.
    pub show_ribbon: bool,
    /// The note header row (back/forward, title, more-options).
    pub show_tab_title_bar: bool,
    /// What a newly opened tab shows (global, write-through).
    pub default_view: DefaultView,
    /// Which editing face new tabs and leaving reading use.
    pub default_editing_mode: DefaultEditingMode,
    /// Editable file name at the top of the document.
    pub inline_title: bool,
    /// Frontmatter at the top of the document.
    pub properties_in_document: PropertiesDisplay,
    /// Editing mode in the status bar.
    pub show_editing_mode_status: bool,
    /// Ask before deleting files (per vault, write-through).
    pub confirm_before_delete: bool,
    /// What happens to attachments only the deleted note used.
    pub delete_attachments: DeleteAttachments,
    /// New tabs take focus instead of opening in the background.
    pub always_focus_new_tabs: bool,
    /// What opening a vault lands on (per vault).
    pub default_file_to_open: DefaultFileToOpen,
    /// Where new notes are created (per vault).
    pub new_notes_location: NewNotesLocation,
    /// Folder for `SpecifiedFolder`, vault-relative (per vault).
    pub new_notes_folder: String,
    /// Folder new canvases are created in, vault-relative.
    pub canvas_folder: String,
    /// Rename/move rewrites links to the file (per vault).
    pub auto_update_links: bool,
    /// Write `[[wikilinks]]` instead of `[text](path.md)`.
    pub use_wikilinks: bool,
    /// How much path a new link carries.
    pub link_path_style: LinkPathStyle,
    /// Tell the user when startup was slow, with the breakdown.
    pub notify_slow_startup: bool,
    /// Built-in plugin ids turned off in this vault (per vault,
    /// write-through; see `builtin_plugins.rs`). The global config
    /// keeps a legacy copy only as a first-open seed.
    pub core_disabled: std::collections::BTreeSet<String>,
    /// Per-vault built-in plugin tweaks, `"<plugin>.<key>"` (today
    /// the ribbon-visibility row; see `builtin_plugins.rs`).
    pub plugin_settings: std::collections::BTreeMap<String, bool>,
    /// User order of the movable ribbon plugins (per vault;
    /// essential plugins are pinned below the separator and
    /// never listed). Empty = registry default; always read
    /// through `builtin_plugins::sanitize_order`.
    pub plugin_order: Vec<String>,
    /// Session only: the built-in plugin whose settings page is
    /// open inside Settings → Core plugins.
    pub core_plugin_page: Option<&'static str>,
    /// Canvas: dragged cards snap to other cards' edges.
    pub canvas_snap_objects: bool,
    /// Canvas: file-card names above their content.
    pub canvas_card_names: CanvasCardNames,
    /// Canvas: hide card content below this zoom percent.
    pub canvas_zoom_threshold: u8,
    /// Hotkeys tab filter chip (session only).
    pub hotkey_filter: crate::commands::HotkeyFilter,
    /// Last startup duration, for the General/About rows.
    pub startup_ms: u64,
    /// Check GitHub Releases for a newer MindVault on startup and
    /// every few hours (global, write-through; on by default).
    /// Checking never installs: the banner asks first (see
    /// `update.rs`).
    pub auto_update_check: bool,
    /// AI panel (global, write-through; see `ai.rs`). Endpoint/model
    /// only — the API key lives in the OS keychain, never here.
    pub ai: crate::ai::AiSettings,
    /// Opt-in local crash log (global, write-through; OFF by
    /// default). While on, a panic appends to the local crash file;
    /// nothing is ever uploaded (see `diagnostics.rs`).
    pub crash_reporting: bool,
    /// Interface language (global, write-through; see `i18n.rs`).
    pub locale: Locale,
    /// About → Changelog expanded (session only).
    pub show_changelog: bool,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            open: false,
            tab: SettingsTab::Appearance,
            glass_opacity: 65,
            corner_curve: theme::CornerCurve::G2,
            use_system_accent: false,
            custom_icon: String::new(),
            settings_in_window: false,
            window_frame: WindowFrameStyle::default(),
            in_own_window: false,
            startup_breakdown: Vec::new(),
            autosave_enabled: true,
            show_stats: false,
            git_integration_enabled: true,
            diff_view_mode: "split".to_string(),
            diff_show_commits: true,
            diff_wrap: false,
            reduce_motion: false,
            whichkey_hints: true,
            attachments_folder: crate::attachments::DEFAULT_FOLDER.to_string(),
            git_auto_commit: crate::git::GitAutoCommitSettings::default(),
            sync: crate::sync::SyncSettings::default(),
            mcp_enabled: false,
            mcp_allow_write: false,
            search_show_context: true,
            search_sort_title: false,
            local_ai_enabled: true,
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
            publish_theme: crate::export::SiteTheme::Auto,
            publish_scope: crate::publish::PublishScope::All,
            publish_open_preview: true,
            show_ribbon: true,
            show_tab_title_bar: true,
            default_view: DefaultView::default(),
            default_editing_mode: DefaultEditingMode::default(),
            inline_title: true,
            properties_in_document: PropertiesDisplay::default(),
            show_editing_mode_status: true,
            confirm_before_delete: true,
            delete_attachments: DeleteAttachments::default(),
            always_focus_new_tabs: true,
            default_file_to_open: DefaultFileToOpen::default(),
            new_notes_location: NewNotesLocation::default(),
            new_notes_folder: String::new(),
            canvas_folder: String::new(),
            auto_update_links: true,
            use_wikilinks: true,
            link_path_style: LinkPathStyle::default(),
            notify_slow_startup: true,
            core_disabled: std::collections::BTreeSet::new(),
            plugin_settings: std::collections::BTreeMap::new(),
            plugin_order: Vec::new(),
            core_plugin_page: None,
            canvas_snap_objects: true,
            canvas_card_names: CanvasCardNames::default(),
            canvas_zoom_threshold: 0,
            hotkey_filter: crate::commands::HotkeyFilter::default(),
            startup_ms: 0,
            auto_update_check: true,
            ai: crate::ai::AiSettings::default(),
            crash_reporting: false,
            locale: Locale::System,
            show_changelog: false,
        }
    }
}

/// Settings as the modal over the main window.
pub fn render(
    app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    render_shell(app, theme, window, cx, None)
}

/// Settings filling its own window (see `settings_window.rs`):
/// same nav/content, no scrim or card, and the topbar's middle
/// is the window drag grip instead of a spacer.
pub fn render_window(
    app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
    drag: &ui::titlebar::DragState,
) -> AnyElement {
    render_shell(app, theme, window, cx, Some(drag))
}

fn render_shell(
    app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
    drag: Option<&ui::titlebar::DragState>,
) -> AnyElement {
    let in_window = drag.is_some();
    let painter = app.painter();
    let active = app.settings().tab;
    let viewport = window.viewport_size();
    let card_w = match in_window {
        true => f32::from(viewport.width),
        false => 980.0_f32.min((f32::from(viewport.width) - 32.0).max(320.0)),
    };
    // Narrow windows: the nav collapses to an icon rail so the
    // content keeps a usable measure instead of being crushed
    // beside a fixed 240px nav.
    let narrow = card_w < 760.0;
    let query = app.settings_search_query(cx);
    let searching = !query.trim().is_empty();

    let mut nav = stack::column()
        .flex_none()
        .w(px(if narrow { 60.0 } else { modal::NAV_W }))
        .h_full()
        .bg(theme.sidebar_bg())
        .border_r_1()
        .border_color(theme.border_faint)
        .p(px(if narrow { 8.0 } else { 12.0 }))
        .gap(px(4.0));
    if !narrow {
        nav = nav.child(app.settings_search_field());
    }
    let nav_scroll = {
        let mut col = stack::column().gap(px(4.0));
        for (group, tabs) in SettingsTab::GROUPS {
            if !narrow {
                let label = i18n::t(
                    app.settings().locale,
                    match group {
                        "Core plugins" => "settings.group.core",
                        "Community plugins" => "settings.group.community",
                        _ => "settings.group.options",
                    },
                );
                col = col.child(section_label(theme, label));
            }
            for tab in tabs {
                col = col.child(nav_item(
                    app,
                    theme,
                    *tab,
                    active == *tab && !searching,
                    narrow,
                    cx,
                ));
            }
        }
        col
    };
    nav = nav.child(
        scroll::pane("settings-nav", Axes::Vertical)
            .flex_1()
            .min_h_0()
            .child(nav_scroll),
    );

    let (header_tab, body) = if searching {
        (active, search_results(app, theme, &query, cx))
    } else {
        (active, content_body(app, theme, active, window, cx))
    };
    let mut content = stack::column()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(theme.content_bg());
    if narrow {
        // The icon rail has no room for the search field; it
        // moves atop the content so search survives narrow.
        content = content.child(
            gpui::div()
                .px(px(16.0))
                .pt(px(14.0))
                .child(app.settings_search_field()),
        );
    }
    let content = content
        .child(if searching {
            search_header(theme, &query, app.settings().locale)
        } else {
            content_header(theme, header_tab, app.settings().locale)
        })
        .child(
            scroll::pane("settings-content", Axes::Vertical)
                .flex_1()
                .min_h_0()
                .child(body),
        );

    let close = ui::focus::focusable(
        theme,
        &app.key_focus_handle("settings-close", cx),
        modal::close_button(theme, painter, "settings-close", "Close settings (Esc)")
            .on_click(cx.listener(|this, _, _, cx| this.close_settings(cx))),
    )
    .on_action(cx.listener(|this, _: &ui::focus::Activate, _, cx| this.close_settings(cx)));
    // The modal can pop out into its own window for this visit
    // even when the standing preference is the modal.
    let actions = stack::row()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .when(!in_window, |row| {
            row.child(
                modal::topbar_button(
                    theme,
                    painter,
                    "settings-pop-out",
                    glyph::ExternalLink,
                    "Open settings in its own window",
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_settings_in_window(cx))),
            )
        })
        .child(close);
    let topbar = match drag {
        Some(drag) => modal::topbar_with(
            theme,
            "Settings",
            ui::titlebar::grip("settings-window-grip", drag, window),
            actions,
        ),
        None => modal::topbar_with(theme, "Settings", gpui::div().flex_1(), actions),
    };
    let body = stack::row()
        .flex_1()
        .min_h_0()
        .gap(px(0.0))
        .items_stretch()
        .child(nav)
        .child(content);

    if in_window {
        // Fill the window: the frame (Bezel `ui::window::frame`
        // in the settings window's root) owns corners/border.
        return stack::column()
            .size_full()
            .gap(px(0.0))
            .bg(theme.modal_bg())
            .text_color(theme.text)
            .key_context(crate::app::SETTINGS_CONTEXT)
            .child(topbar)
            .child(body)
            .into_any_element();
    }

    // Cap the card to the window: a fixed 980x700 card clipped its
    // close affordances and content in small windows (scenario audit).
    let card = modal::card(theme)
        .w(px(card_w))
        .max_w(px(980.0))
        .h(px(
            700.0_f32.min((f32::from(viewport.height) - 32.0).max(320.0))
        ))
        .max_h(px(700.0))
        .child(topbar)
        .child(body);

    modal::backdrop(theme, "settings-overlay")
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
                .key_context(crate::app::SETTINGS_CONTEXT)
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(card),
        )
        .into_any_element()
}

/// Settings search results: every matching row across every tab,
/// grouped by tab; clicking one jumps to that tab. The registry
/// is `SEARCH_ENTRIES` below, kept honest by its tests.
fn search_results(
    _app: &NotesApp,
    theme: &Theme,
    query: &str,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let results = search_entries(query);
    let mut col = stack::column().p(px(28.0)).gap(px(4.0));
    if results.is_empty() {
        return col
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.text_muted)
                    .child(format!(
                        "No settings match \u{201c}{}\u{201d}. Try a shorter word, like \u{201c}font\u{201d} or \u{201c}delete\u{201d}.",
                        query.trim()
                    )),
            )
            .into_any_element();
    }
    let mut current_tab: Option<SettingsTab> = None;
    for entry in results {
        if current_tab != Some(entry.tab) {
            current_tab = Some(entry.tab);
            col = col.child(group_title(theme, entry.tab.name()));
        }
        let tab = entry.tab;
        let plugin = entry.plugin;
        let hover = theme.element_hover;
        col = col.child(
            stack::row()
                .id(SharedString::from(format!(
                    "settings-search-{}-{}",
                    tab.id(),
                    entry.title
                )))
                .w_full()
                .items_center()
                .gap(px(12.0))
                .py(px(10.0))
                .px(px(10.0))
                .rounded(px(theme::corner::radius(8.0)))
                .border_b_1()
                .border_color(theme.border_faint)
                .hover(move |s| s.bg(hover))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| match plugin {
                    Some(id) => this.open_core_plugin_page(id, cx),
                    None => this.jump_to_setting(tab, cx),
                }))
                .child(
                    ui::icons::icon(tab.icon())
                        .size(crate::ui_tokens::icon_14())
                        .text_color(theme.text_muted),
                )
                .child(
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                                .text_color(theme.text)
                                .child(entry.title),
                        )
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text_muted)
                                .child(format!("{} \u{b7} {}", tab.name(), entry.group)),
                        ),
                )
                .child(
                    ui::icons::icon(glyph::ChevronRight)
                        .size(crate::ui_tokens::icon_14())
                        .text_color(theme.text_faint),
                ),
        );
    }
    col.into_any_element()
}

fn search_header(theme: &Theme, query: &str, locale: Locale) -> AnyElement {
    modal::content_header(
        theme,
        &i18n::t(locale, "settings.search"),
        &format!(
            "{} matching setting{} for \u{201c}{}\u{201d} \u{2014} pick one to jump to its tab.",
            search_entries(query).len(),
            if search_entries(query).len() == 1 {
                ""
            } else {
                "s"
            },
            query.trim()
        ),
    )
    .into_any_element()
}

fn section_label(theme: &Theme, label: &str) -> AnyElement {
    gpui::div()
        .px(px(8.0))
        .pt(px(10.0))
        .pb(px(4.0))
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .text_color(theme.text_faint)
        .child(label.to_uppercase())
        .into_any_element()
}

fn nav_item(
    app: &NotesApp,
    theme: &Theme,
    tab: SettingsTab,
    active: bool,
    narrow: bool,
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
    let locale = app.settings().locale;
    let handle = app.key_focus_handle(&format!("settings-nav-{}", tab.name()), cx);
    let mut item = gpui::div()
        .id(SharedString::from(format!("settings-tab-{}", tab.id())))
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(32.0))
        .px(px(8.0))
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_color(gpui::transparent_black())
        .bg(bg)
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .tooltip(move |window, cx| {
            ui::tooltip::Tooltip::text(tab.name_localized(locale), window, cx)
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.jump_to_setting(tab, cx);
        }))
        .child(
            ui::icons::icon(tab.icon())
                .size(crate::ui_tokens::icon_14())
                .text_color(icon_color),
        );
    if !narrow {
        item = item.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(text)
                .child(tab.name_localized(locale)),
        );
    }
    ui::focus::focusable(theme, &handle, item)
        .on_action(cx.listener(move |this, _: &ui::focus::Activate, _, cx| {
            this.jump_to_setting(tab, cx);
        }))
        .into_any_element()
}

fn content_header(theme: &Theme, tab: SettingsTab, locale: Locale) -> AnyElement {
    modal::content_header(
        theme,
        &tab.name_localized(locale),
        &tab.description_localized(locale),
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
        SettingsTab::FilesLinks => files_links_tab(app, theme, cx),
        SettingsTab::Templates => templates_tab(app, theme, cx),
        SettingsTab::Canvas => canvas_tab(app, theme, cx),
        SettingsTab::CorePlugins => core_plugins_tab(app, theme, cx),
        SettingsTab::Linter => crate::linter::settings_section(app, theme, cx),
        SettingsTab::Ai => crate::app::render_ai_settings(app, theme, cx),
        SettingsTab::Plugins => plugins_tab(app, theme, cx),
        SettingsTab::Hotkeys => crate::commands::render_hotkeys(app, theme, window, cx),
        SettingsTab::Migration => crate::app::render_migration(app, theme, cx),
        SettingsTab::About => about_tab(app, theme, cx),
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
            "Shortcut hints while holding Ctrl",
            "Hold Ctrl (Cmd on macOS) alone for a moment to see shortcut hints.              Any key, Esc, or releasing Ctrl dismisses them.",
            toggle_switch(
                theme,
                app.settings().whichkey_hints,
                "whichkey-hints-toggle",
                cx.listener(|this, _, _, cx| this.toggle_whichkey_hints(cx)),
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
    col = col
        .child(group_title_scoped(theme, "Color scheme", Scope::Global))
        .child(setting_row(
            theme,
            "Base color scheme",
            "Choose how the app follows light or dark appearance.",
            mode_control(theme, cx),
        ));

    // User theme files + snippets sit with the other theme
    // choices, before the glass slider that modifies them.
    col = col.child(user_themes_section(app, theme, cx));
    col = col.child(snippets_section(app, theme, cx));

    // Glass opacity slider
    let selected_is_glass = themes::find_def(app.theme_name()).is_some_and(|def| def.glass);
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
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(format!("{}%", app.settings().glass_opacity)),
        );

    col = col
        .child(group_title_scoped(theme, "Glass opacity", Scope::Global))
        .child(setting_row(
            theme,
            "Glass intensity",
            if selected_is_glass {
                "0 = solid, 100 = most transparent. The editor stays \
                 more opaque than the sidebar so text keeps its \
                 contrast. Blur behind the window needs compositor \
                 support (KWin/ext-background-effect on Linux, \
                 vibrancy on macOS); without it, glass is plain \
                 translucency over the desktop."
            } else {
                "Select a Glass theme to enable this slider."
            },
            slider_row.into_any_element(),
        ));

    col = col
        .child(group_title_scoped(theme, "Corners", Scope::Global))
        .child(setting_row(
            theme,
            "Corner curve",
            "Roundness of every button, card, menu, modal, input, tab and pill. G0 sharp, G1 circular, G2 curvature-continuous squircle (default), G3 smoothest. Applies live.",
            corner_curve_control(app, theme, cx),
        ));

    // System accent + custom icon (Wave 14 platform chrome).
    let detected_accent = crate::platform::system_accent();
    col = col
        .child(group_title_scoped(theme, "Platform", Scope::Global))
        .child(setting_row(
            theme,
            "Use system accent colour",
            &match &detected_accent {
                Some(hex) => format!(
                    "Follow the OS accent ({hex}: KDE/GNOME on Linux, AppleAccentColor on macOS, DWM on Windows) instead of the theme accent. A user-theme accent token still wins."
                ),
                None => "Follow the OS accent colour instead of the theme accent. None detected on this desktop right now.".to_string(),
            },
            toggle_switch(
                theme,
                app.settings().use_system_accent,
                "system-accent-toggle",
                cx.listener(|this, _, window, cx| this.toggle_system_accent(window, cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Custom app icon",
            &if app.settings().custom_icon.is_empty() {
                "Use your own launcher/taskbar icon image. Linux writes a user desktop entry; macOS/Windows take the icon from the app bundle, so there it cannot change at runtime. Native menus: macOS menu bar is installed; Linux/Windows keep in-app chrome. Translucent window: pick a Glass theme above.".to_string()
            } else {
                format!("Current: {}. Linux desktop-entry override; restart may be needed.", app.settings().custom_icon)
            },
            stack::row()
                .items_center()
                .gap(px(8.0))
                .child(action_button(
                    theme,
                    "custom-icon-pick",
                    "Choose\u{2026}",
                    cx.listener(|this, _, _, cx| this.pick_custom_icon(cx)),
                ))
                .child(action_button(
                    theme,
                    "custom-icon-clear",
                    "Reset",
                    cx.listener(|this, _, _, cx| this.clear_custom_icon(cx)),
                ))
                .into_any_element(),
        ));

    col = col
        .child(setting_row(
            theme,
            "Settings in its own window",
            "Open Settings as a separate window you can move and resize, instead of a dialog over the vault. The dialog's pop-out button does this for one visit either way.",
            toggle_switch(
                theme,
                app.settings().settings_in_window,
                "settings-in-window-toggle",
                cx.listener(|this, _, _, cx| this.toggle_settings_in_window(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Window frame style",
            "MindVault frame: the app paints its own titlebar and caption buttons. Native frame: the operating system draws the window frame and titlebar. Applies to new windows and after a restart; a compositor without server decorations (GNOME Wayland) keeps the MindVault frame either way.",
            choice_control(
                theme,
                "window-frame-style",
                app.settings().window_frame,
                cx,
                |this, choice, cx| this.set_window_frame_style(choice, cx),
            ),
        ));

    col = col
        .child(group_title_scoped(theme, "Themes", Scope::Global))
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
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

    col = col.child(grid);
    col = col.child(fonts_section(app, theme, cx));
    col = col.child(theme_editor(app, theme, cx));
    col = col
        .child(group_title_scoped(theme, "Interface", Scope::Global))
        .child(setting_row(
            theme,
            "Show ribbon",
            "The icon rail at the far left (files, search, graph, canvas\u{2026}). Turning it off keeps every command reachable from the palette and hotkeys.",
            toggle_switch(
                theme,
                app.settings().show_ribbon,
                "show-ribbon-toggle",
                cx.listener(|this, _, _, cx| this.toggle_show_ribbon(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Show breadcrumb bar",
            "The header row above each pane: back/forward arrows, the folder path to the current note, and view controls (Obsidian's view header).",
            toggle_switch(
                theme,
                app.settings().show_tab_title_bar,
                "show-tab-title-bar-toggle",
                cx.listener(|this, _, _, cx| this.toggle_show_tab_title_bar(cx)),
            ),
        ));
    col.into_any_element()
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
        .child(group_title_scoped(theme, "Fonts", Scope::Global))
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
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
                        .text_size(crate::ui_tokens::TEXT_SMALL)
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
        .child(setting_row(
            theme,
            "Icon size",
            "Size of the app\u{2019}s icons (ribbon, explorer, tabs, menus). \
             Icons also scale with zoom above; this setting composes with it. \
             Icons inside notes do not change.",
            stack::row()
                .items_center()
                .gap(px(6.0))
                .child(small_button(
                    theme,
                    SharedString::from("icon-size-down"),
                    "\u{2212}",
                    fonts.icon_scale <= crate::fonts::ICON_SCALE_RANGE.0 + f32::EPSILON,
                    cx.listener(|this, _, _, cx| {
                        this.update_fonts(cx, |fonts| fonts.icon_scale -= 0.05);
                    }),
                ))
                .child(
                    gpui::div()
                        .min_w(px(120.0))
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text)
                        .child(if fonts.zoom.abs() < f32::EPSILON {
                            format!("{:.0}%", fonts.icon_scale * 100.0)
                        } else {
                            format!(
                                "{:.0}% ({:.0}% with zoom)",
                                fonts.icon_scale * 100.0,
                                fonts.effective_icon_scale() * 100.0
                            )
                        }),
                )
                .child(small_button(
                    theme,
                    SharedString::from("icon-size-up"),
                    "+",
                    fonts.icon_scale >= crate::fonts::ICON_SCALE_RANGE.1 - f32::EPSILON,
                    cx.listener(|this, _, _, cx| {
                        this.update_fonts(cx, |fonts| fonts.icon_scale += 0.05);
                    }),
                ))
                .child(small_button(
                    theme,
                    SharedString::from("icon-size-reset"),
                    "Reset",
                    (fonts.icon_scale - 1.0).abs() < f32::EPSILON,
                    cx.listener(|this, _, _, cx| {
                        this.update_fonts(cx, |fonts| fonts.icon_scale = 1.0);
                    }),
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
                                .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                                .text_color(theme.text)
                                .child(slot.label()),
                        )
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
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
                        .rounded(px(theme::corner::radius(8.0)))
                        .bg(theme.surface_raised)
                        .border_1()
                        .border_color(if open {
                            theme.accent
                        } else {
                            theme.border_faint
                        })
                        .text_size(crate::ui_tokens::TEXT_BODY)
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
        .rounded(px(theme::corner::radius(8.0)))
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
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child(format!("No font family matches \u{201c}{query}\u{201d}.")),
        );
    }

    stack::column()
        .gap(px(6.0))
        .p(px(8.0))
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_raised)
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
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
                    .text_size(crate::ui_tokens::TEXT_LABEL)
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
        .rounded(px(theme::corner::radius(6.0)))
        .bg(if active {
            theme.element_active
        } else {
            gpui::transparent_black()
        })
        .hover(move |s| s.bg(hover))
        .text_size(crate::ui_tokens::TEXT_BODY)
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

// ---- user themes + CSS snippets ---------------------------------------------
//
// Theme browser over the files in `<vault>/.mindvault/themes` and
// `~/.config/mindvault/themes` (vault shadows global), plus the
// snippet list from the sibling `snippets/` folders. Preview
// swatches are built from each theme itself (base family + its
// overrides + its tokens), so the card shows what enabling paints.
// See `user_themes.rs` / `docs/themes.md` for the formats.

fn user_themes_section(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let catalog = app.style_catalog();
    let mut col = stack::column().gap(px(4.0));
    col = col
        .child(group_title_scoped(theme, "User themes", Scope::Vault))
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(
                    "Theme files (JSON) from this vault's .mindvault/themes and the global \
                     themes folder. Vault themes shadow global ones of the same name; \
                     editing a file reloads it live.",
                ),
        )
        .child(
            stack::row()
                .items_center()
                .gap(px(8.0))
                .py(px(4.0))
                .child(action_button(
                    theme,
                    "user-theme-install",
                    "Install from file\u{2026}",
                    cx.listener(|this, _, _, cx| this.install_user_theme_from_file(cx)),
                ))
                .child(action_button(
                    theme,
                    "user-theme-folder",
                    "Themes folder",
                    cx.listener(|this, _, _, cx| this.open_style_folder("themes", cx)),
                ))
                .child(action_button(
                    theme,
                    "style-reload",
                    "Reload",
                    cx.listener(|this, _, _, cx| this.reload_styles_now(cx)),
                ))
                .when(app.active_user_theme().is_some(), |row| {
                    row.child(action_button(
                        theme,
                        "user-theme-disable",
                        "Disable file theme",
                        cx.listener(|this, _, _, cx| this.disable_user_theme(cx)),
                    ))
                }),
        );
    if catalog.themes.is_empty() {
        col = col.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child(
                    "No user themes yet. Install one from a file, or drop a theme JSON \
                     into the themes folder.",
                ),
        );
    }
    for user_theme in &catalog.themes {
        let active = app.active_user_theme() == Some(user_theme.id.as_str());
        let id = user_theme.id.clone();
        let def = themes::find_def(&user_theme.custom.base_theme)
            .or_else(|| themes::find_def(app.theme_name()));
        // Preview as installed (Brand ink/glass, then file tokens),
        // and paint the card in the preview's own colours so a light
        // theme's card stays readable in a dark UI (and vice versa).
        let preview = def.map(|def| {
            let mut preview =
                themes::build_custom(&def, user_theme.custom.glass_opacity, &user_theme.custom);
            themes::brand_for(&preview, &def, &user_theme.custom).apply(&mut preview);
            themes::apply_token_overrides(&mut preview, &user_theme.tokens, def.appearance);
            preview
        });
        let (bg, surface, accent, text, muted, faint) = match &preview {
            Some(preview) => (
                preview.bg,
                preview.surface,
                preview.accent,
                preview.text,
                preview.text_muted,
                preview.text_faint,
            ),
            None => (
                theme.bg,
                theme.surface,
                theme.accent,
                theme.text,
                theme.text_muted,
                theme.text_faint,
            ),
        };
        let swatch = |color: gpui::Hsla| {
            gpui::div()
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(theme::corner::radius(6.0)))
                .bg(color)
                .border_1()
                .border_color(theme.border_faint)
        };
        let mut meta = user_theme.scope.label().to_string();
        if !user_theme.author.is_empty() {
            meta.push_str(&format!(" \u{b7} by {}", user_theme.author));
        }
        if !user_theme.version.is_empty() {
            meta.push_str(&format!(" \u{b7} v{}", user_theme.version));
        }
        if !user_theme.custom.base_theme.is_empty() {
            meta.push_str(&format!(" \u{b7} on {}", user_theme.custom.base_theme));
        }
        if user_theme.shadowed {
            meta.push_str(" \u{b7} shadowed by the vault theme of this name");
        }
        let mut info = stack::column()
            .flex_1()
            .min_w_0()
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                    .text_color(text)
                    .child(user_theme.name.clone()),
            )
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(faint)
                    .child(meta),
            );
        if !user_theme.description.is_empty() {
            info = info.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(muted)
                    .child(user_theme.description.clone()),
            );
        }
        for warning in &user_theme.warnings {
            info = info.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.warning)
                    .child(warning.clone()),
            );
        }
        col = col.child(
            stack::row()
                .items_center()
                .gap(px(10.0))
                .py(px(8.0))
                .px(px(12.0))
                .rounded(px(theme::corner::radius(10.0)))
                .border_1()
                .border_color(if active {
                    theme.accent
                } else {
                    theme.border_faint
                })
                .bg(bg)
                .child(swatch(bg))
                .child(swatch(surface))
                .child(swatch(accent))
                .child(swatch(text))
                .child(info)
                .child(small_button(
                    theme,
                    SharedString::from(format!("user-theme-reveal-{}", user_theme.id)),
                    "Reveal",
                    false,
                    cx.listener({
                        let path = user_theme.path.clone();
                        move |this, _, _, cx| this.reveal_style_file(&path, cx)
                    }),
                ))
                .child(small_button(
                    theme,
                    SharedString::from(format!("user-theme-enable-{}", user_theme.id)),
                    if active {
                        "Active"
                    } else if user_theme.shadowed {
                        "Shadowed"
                    } else {
                        "Enable"
                    },
                    active,
                    cx.listener(move |this, _, _, cx| {
                        if !active {
                            this.enable_user_theme(&id, cx);
                        }
                    }),
                )),
        );
    }
    for error in &catalog.errors {
        col = col.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.danger)
                .child(format!("{}: {}", error.path.display(), error.message)),
        );
    }
    col.into_any_element()
}

fn snippets_section(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let catalog = app.style_catalog();
    let mut col = stack::column().gap(px(4.0));
    col = col
        .child(group_title_scoped(theme, "CSS snippets", Scope::Vault))
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(
                    "Snippet files (.css) from .mindvault/snippets and the global snippets \
                     folder. A documented subset maps onto theme tokens (variables, \
                     semantic selectors, radius/font/line-width); unsupported pieces are \
                     listed per snippet. Edits reload live; toggles save immediately.",
                ),
        )
        .child(
            stack::row()
                .items_center()
                .gap(px(8.0))
                .py(px(4.0))
                .child(action_button(
                    theme,
                    "snippet-folder",
                    "Snippets folder",
                    cx.listener(|this, _, _, cx| this.open_style_folder("snippets", cx)),
                )),
        );
    if catalog.snippets.is_empty() {
        col = col.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child("No snippets yet. Drop a .css file into the snippets folder."),
        );
    }
    for snippet in &catalog.snippets {
        let enabled = app.snippet_enabled(&snippet.id) && !snippet.shadowed;
        let id = snippet.id.clone();
        let mut meta = snippet.scope.label().to_string();
        if snippet.shadowed {
            meta.push_str(" \u{b7} shadowed by the vault snippet of this name");
        }
        if snippet.warning_count > 0 {
            meta.push_str(&format!(
                " \u{b7} {} unsupported piece{}",
                snippet.warning_count,
                if snippet.warning_count == 1 { "" } else { "s" }
            ));
        }
        let mut info = stack::column()
            .flex_1()
            .min_w_0()
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.text)
                    .child(snippet.name.clone()),
            )
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_faint)
                    .child(meta),
            );
        for warning in &snippet.warnings {
            info = info.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.warning)
                    .child(warning.clone()),
            );
        }
        col = col.child(
            stack::row()
                .items_center()
                .gap(px(10.0))
                .py(px(6.0))
                .px(px(12.0))
                .rounded(px(theme::corner::radius(10.0)))
                .border_1()
                .border_color(if enabled {
                    theme.accent
                } else {
                    theme.border_faint
                })
                .child(info)
                .child(small_button(
                    theme,
                    SharedString::from(format!("snippet-reveal-{}", snippet.id)),
                    "Reveal",
                    false,
                    cx.listener({
                        let path = snippet.path.clone();
                        move |this, _, _, cx| this.reveal_style_file(&path, cx)
                    }),
                ))
                .child(toggle_switch(
                    theme,
                    enabled,
                    SharedString::from(format!("snippet-{}-toggle", snippet.id)),
                    cx.listener(move |this, _, _, cx| this.toggle_snippet(&id, cx)),
                )),
        );
    }
    col.into_any_element()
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
    col = col.child(group_title_scoped(theme, "Custom theme", Scope::Global)).child(
        gpui::div()
            .text_size(crate::ui_tokens::TEXT_SMALL)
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
                .rounded(px(theme::corner::radius(4.0)))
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
                .rounded(px(theme::corner::radius(8.0)))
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
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .text_color(theme.text)
                                .child(name.clone()),
                        )
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_LABEL)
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
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(message.to_string()),
        );
    }

    // Brand base-colour presets (theme::BASE_COLORS).
    let mut presets = stack::row().items_center().gap(px(6.0)).py(px(4.0)).child(
        gpui::div()
            .w(px(180.0))
            .text_size(crate::ui_tokens::TEXT_BODY)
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
            .text_size(crate::ui_tokens::TEXT_LABEL)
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
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(theme.text)
                .child(label),
        )
        .child(slider)
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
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
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.text)
                    .child(slot.label()),
            )
            .child(
                gpui::div()
                    .id(SharedString::from(format!("theme-color-{}", slot.id())))
                    .w(px(44.0))
                    .h(px(24.0))
                    .rounded(px(theme::corner::radius(6.0)))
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
                    .text_size(crate::ui_tokens::TEXT_SMALL)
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
                .rounded(px(theme::corner::radius(10.0)))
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
        .rounded(px(theme::corner::radius(8.0)))
        .bg(if active {
            theme.accent
        } else {
            theme.surface_raised
        })
        .border_1()
        .border_color(theme.border_faint)
        .text_size(crate::ui_tokens::TEXT_SMALL)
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
    // Preview as installed (Brand applied: ink alphas, glass), and
    // paint the card in the *preview's* colours. The card used to
    // take its text from the current theme, so in a dark UI every
    // light family's card was pale text on a pale surface
    // (≈1.5:1), and glass cards previewed as opaque slabs.
    let custom = if active {
        app.custom_theme().clone()
    } else {
        themes::CustomTheme::default()
    };
    let mut preview = themes::build_custom(&def, app.settings().glass_opacity, &custom);
    themes::brand_for(&preview, &def, &custom).apply(&mut preview);
    let border = if active {
        theme.accent
    } else {
        preview.border_faint
    };
    let hover_border = preview.accent;
    let text = preview.text;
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
                .rounded(px(theme::corner::radius(4.0)))
                .bg(preview.bg)
                .border_1()
                .border_color(preview.border_faint),
        )
        .child(
            gpui::div()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(theme::corner::radius(4.0)))
                .bg(preview.sidebar_bg())
                .border_1()
                .border_color(preview.border_faint),
        )
        .child(
            gpui::div()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(theme::corner::radius(4.0)))
                .bg(preview.accent)
                .border_1()
                .border_color(preview.border_faint),
        )
        .child(
            gpui::div()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(theme::corner::radius(4.0)))
                .bg(preview.text)
                .border_1()
                .border_color(preview.border_faint),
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
        .rounded(px(theme::corner::radius(10.0)))
        .bg(preview.sidebar_bg())
        .border_1()
        .border_color(border)
        // Hover rings the card in its own accent: a wash bg
        // would replace the preview surface and strand the
        // preview-coloured label on the settings tone.
        .hover(move |s| s.border_color(hover_border))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.apply_family_theme(name, window, cx);
        }))
        .child(
            gpui::div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                        .text_color(text)
                        .child(name),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_CAPTION)
                        .text_color(preview.text_muted)
                        .child(kind),
                ),
        )
        .child(swatches)
        .into_any_element()
}

/// G0-G3 picker with a true-curve preview swatch per level: the
/// swatch paints the actual superellipse path (theme::corner), so
/// what you pick is what the geometry says, not a circular stand-in.
fn corner_curve_control(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let current = app.settings().corner_curve;
    let mut row = stack::row().gap(px(6.0));
    for curve in theme::CornerCurve::ALL {
        let active = curve == current;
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
        let swatch_ink = text;
        let preview = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let (ox, oy) = (bounds.origin.x.0, bounds.origin.y.0);
                let (w, h) = (bounds.size.width.0, bounds.size.height.0);
                let r = 9.0_f32.min(w / 2.0).min(h / 2.0);
                let mut path = gpui::PathBuilder::fill();
                // Four corners, each the true superellipse arc.
                // (centre, offset map) per corner, clockwise from
                // top-right; corner_points runs (r,0)->(0,r).
                let corners: [(f32, f32, fn(f32, f32) -> (f32, f32)); 4] = [
                    (ox + w - r, oy + r, |x, y| (y, -x)),
                    (ox + w - r, oy + h - r, |x, y| (x, y)),
                    (ox + r, oy + h - r, |x, y| (-y, x)),
                    (ox + r, oy + r, |x, y| (-x, -y)),
                ];
                let mut first = true;
                for (cx0, cy0, map) in corners {
                    for (x, y) in theme::corner::corner_points(curve, r, 12) {
                        let (dx, dy) = map(x, y);
                        let point = gpui::point(px(cx0 + dx), px(cy0 + dy));
                        if first {
                            path.move_to(point);
                            first = false;
                        } else {
                            path.line_to(point);
                        }
                    }
                }
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, swatch_ink);
                }
            },
        )
        .w(px(28.0))
        .h(px(28.0));
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("corner-curve-{}", curve.id())))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(bg)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(text)
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_corner_curve(curve, cx);
                }))
                .child(preview)
                .child(curve.label().to_string()),
        );
    }
    row.into_any_element()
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
        .rounded(px(theme::corner::radius(8.0)))
        .bg(bg)
        .text_size(crate::ui_tokens::TEXT_BODY)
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
                .rounded(px(theme::corner::radius(8.0)))
                .bg(bg)
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(text)
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.set_explorer_sort(mode, cx)))
                .child(label),
        );
    }
    row.into_any_element()
}

/// Explorer presentation (tree / navigator) as two chips, like the
/// sort picker. Writes through per vault via `set_explorer_mode`.
fn explorer_mode_picker(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use crate::explorer_ops::ExplorerMode;
    let current = app.explorer_mode();
    let mut row = stack::row().gap(px(6.0));
    for (mode, label) in [
        (ExplorerMode::Tree, "Tree"),
        (ExplorerMode::Navigator, "Navigator"),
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
                .id(SharedString::from(format!("explorer-mode-{}", mode.id())))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(bg)
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(text)
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.set_explorer_mode(mode, cx)))
                .child(label),
        );
    }
    row.into_any_element()
}

/// Language chips: System (localised) + each language's own name.
/// Picking one repaints the chrome immediately and persists.
fn locale_picker(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let current = app.settings().locale;
    let mut row = stack::row().gap(px(6.0)).flex_wrap();
    for choice in Locale::ALL {
        let choice = *choice;
        let active = choice == current;
        let hover = theme.element_hover;
        let bg = if active {
            theme.accent
        } else {
            theme.surface_raised
        };
        let label = if choice == Locale::System {
            i18n::t(current, "general.language.system")
        } else {
            choice.label()
        };
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("locale-{}", choice.id())))
                .role(gpui::Role::Button)
                .aria_label(label)
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(bg)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(px(13.0))
                .text_color(if active {
                    theme.on_accent
                } else {
                    theme.text_muted
                })
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.set_locale(choice, cx)))
                .child(label),
        );
    }
    row.into_any_element()
}

fn general_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let vault_path = app
        .vault_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "No vault opened".to_string());
    let autosave_enabled = app.settings().autosave_enabled;
    let locale = app.settings().locale;
    let (translated, total) = i18n::coverage(locale);
    let language_desc = format!(
        "{} {} {}",
        i18n::t(locale, "general.language.desc"),
        i18n::tf(
            locale,
            "general.language.coverage",
            &[
                (
                    "translated",
                    &i18n::format_integer(locale, translated as i64)
                ),
                ("total", &i18n::format_integer(locale, total as i64)),
            ],
        ),
        i18n::tf(
            locale,
            "general.language.example",
            &[
                ("date", &i18n::format_date(locale, 2026, 12, 22)),
                ("number", &i18n::format_decimal(locale, 1234567.89, 2)),
            ],
        ),
    );
    let mut col = stack::column()
        .gap(px(6.0))
        .child(group_title_scoped(
            theme,
            i18n::t(locale, "general.language"),
            Scope::Global,
        ))
        .child(setting_row(
            theme,
            i18n::t(locale, "general.language"),
            &language_desc,
            locale_picker(app, theme, cx),
        ))
        .child(group_title_scoped(theme, "Vault", Scope::Vault))
        .child(info_row(theme, "Vault name", "The name of this vault.", app.vault_name()))
        .child(info_row(theme, "Vault path", "The folder this vault is loaded from.", &vault_path))
        .child(setting_row(
            theme,
            "Per-vault settings",
            "Settings marked \u{201c}This vault\u{201d} live in this vault's .mindvault/state.json and travel with the folder; \u{201c}All vaults\u{201d} settings live in the global config. Every change writes through immediately \u{2014} there is no Apply button to forget.",
            action_button(
                theme,
                "open-vault-config-folder",
                "Open .mindvault\u{2026}",
                cx.listener(|this, _, _, cx| this.open_vault_config_folder(cx)),
            ),
        ))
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
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(format!(
                    "Client setup: point your MCP client at the mindvault-mcp binary with this vault as its argument — {{\"command\": \"mindvault-mcp\", \"args\": [\"{vault_path}\"]}} — see docs/mcp.md for Claude Desktop/Code examples."
                )),
        )
        .child(group_title_scoped(theme, "Recent vaults", Scope::Global))
        .child(gpui::div().text_size(crate::ui_tokens::TEXT_SMALL).text_color(theme.text_muted).child(
            "Switch between vaults. Each vault keeps its own tabs, bookmarks and panel layout in its .mindvault folder; switching saves unsaved notes first.",
        ));
    if app.recent_vaults().is_empty() {
        col = col.child(
            gpui::div()
                .py(px(8.0))
                .text_size(crate::ui_tokens::TEXT_SMALL)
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
        .child(group_title_scoped(theme, "Search", Scope::Global))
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
        .child(group_title_scoped(theme, "Local AI", Scope::Global))
        .child(setting_row(
            theme,
            "Related notes (on-device)",
            "Embed every note on this device (hashing TF-IDF vectors, 384 dimensions) and show the Related tab in the right sidebar: notes sharing vocabulary and phrasing with the open note. Fully offline \u{2014} no cloud, no account, nothing leaves the machine; the index (hashes and term counts, never note text) is cached in the vault's .mindvault folder. It matches shared words, not meaning: synonyms with no shared stems will not meet. Off stops indexing and empties the pane.",
            toggle_switch(
                theme,
                app.settings().local_ai_enabled,
                "local-ai-toggle",
                cx.listener(|this, _, _, cx| this.toggle_local_ai(cx)),
            ),
        ))
        .child(group_title_scoped(theme, "File explorer", Scope::Global))
        .child(setting_row(
            theme,
            "Explorer mode",
            "Tree is the classic nested file tree. Navigator shows the folder tree above the selected folder's notes with previews. Per vault (default Tree); the Toggle navigator explorer command changes the same setting.",
            explorer_mode_picker(app, theme, cx),
        ))
        .child(setting_row(
            theme,
            "Sort order",
            "How files and folders are ordered in the explorer. Manual order is yours: drag a file onto a sibling to reorder it, or use Move up/down in a row's context menu. The explorer header button cycles the same modes.",
            explorer_sort_picker(app, theme, cx),
        ))
        .child(setting_row(
            theme,
            "Auto-reveal active file",
            "When you switch notes, expand the explorer to the active note and scroll it into view.",
            toggle_switch(
                theme,
                app.auto_reveal_active_file(),
                "auto-reveal-toggle",
                cx.listener(|this, _, _, cx| this.toggle_auto_reveal_active_file(cx)),
            ),
        ))
        .child(group_title_scoped(theme, "Saving", Scope::Global))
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
        .child(group_title_scoped(theme, "Print & export", Scope::Global))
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
        .child(group_title_scoped(theme, "Publish", Scope::Global))
        .child(setting_row(
            theme,
            "Published site theme",
            "Colour scheme of the published static site. Auto follows each reader's system preference; readers can toggle on the site itself. Click to cycle.",
            gpui::div()
                .id("publish-theme-setting")
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(theme::corner::radius(999.0)))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface_raised)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .cursor_pointer()
                .child(app.settings().publish_theme.label())
                .on_click(cx.listener(|this, _, _, cx| this.cycle_publish_theme(cx)))
                .into_any_element(),
        ))
        .child(setting_row(
            theme,
            "Publish scope",
            "Which notes Publish includes by default: the whole vault, one folder, or the notes ticked in the Publish dialog. Notes with publish: false frontmatter are always excluded. Click to cycle.",
            gpui::div()
                .id("publish-scope-setting")
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(theme::corner::radius(999.0)))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface_raised)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .cursor_pointer()
                .child(app.settings().publish_scope.label())
                .on_click(cx.listener(|this, _, _, cx| this.cycle_publish_scope(cx)))
                .into_any_element(),
        ))
        .child(setting_row(
            theme,
            "Preview after publish",
            "Serve the published folder on 127.0.0.1 and open it in the browser right after publishing.",
            toggle_switch(
                theme,
                app.settings().publish_open_preview,
                "publish-open-preview-toggle",
                cx.listener(|this, _, _, cx| this.toggle_publish_open_preview(cx)),
            ),
        ))
        .child(group_title_scoped(theme, "Advanced", Scope::Global))
        .child(setting_row(
            theme,
            "Notify when startup is slow",
            "After opening, report how long startup took when it passes a few seconds, so a slow vault or disk is visible instead of mysterious. The last startup time is on the About tab.",
            toggle_switch(
                theme,
                app.settings().notify_slow_startup,
                "notify-slow-startup-toggle",
                cx.listener(|this, _, _, cx| this.toggle_notify_slow_startup(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Check for updates automatically",
            "Check GitHub Releases for a newer MindVault on startup and every 6 hours. Nothing downloads or installs without your click on the update banner; the Check for updates command checks on demand either way.",
            toggle_switch(
                theme,
                app.settings().auto_update_check,
                "auto-update-check-toggle",
                cx.listener(|this, _, _, cx| this.toggle_auto_update_check(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Crash reporting (local only)",
            "Off by default. While on, a crash appends the panic message and backtrace to a local crash log next to the app log. Nothing is uploaded or sent anywhere; use About \u{2192} Diagnostics to open the folder or copy a diagnostics summary.",
            toggle_switch(
                theme,
                app.settings().crash_reporting,
                "crash-reporting-toggle",
                cx.listener(|this, _, _, cx| this.toggle_crash_reporting(cx)),
            ),
        ))
        .child(group_title_scoped(theme, "Developer", Scope::Global))
        .child(setting_row(
            theme,
            "Developer mode",
            "Show the FPS / frame time / CPU / GPU / memory overlay in the bottom-right corner (60 s sparklines; click it for renderer, 1% low and copy diagnostics). GPU reads \u{2014} where the platform does not measure it. Also available as the Toggle developer mode command.",
            toggle_switch(
                theme,
                app.settings().show_stats,
                "show-stats-toggle",
                cx.listener(|this, _, _, cx| this.toggle_stats(cx)),
            ),
        ))
        .child(git_settings_section(app, theme, cx))
        .into_any_element()
}

/// Git integration + Sync: the exact section the Git plugin's
/// settings page embeds, so its gear never lands on General.
fn git_settings_section(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let git_enabled = app.settings().git_integration_enabled;
    stack::column()
        .gap(px(6.0))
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
        .child(group_title_scoped(theme, "Sync", Scope::Vault))
        .child(setting_row(
            theme,
            "Git sync (this vault)",
            "Opt-in, per vault, off by default. On a timer: auto-commit the vault, pull, then push (never forced). A conflicting pull pauses and the Sync dialog offers keep mine / theirs / both per file; status shows in the status bar.",
            sync_git_control(app, theme, cx),
        ))
        .child(setting_row(
            theme,
            "Remote sync — WebDAV / S3 (this vault)",
            "Sync this vault's files to a WebDAV server or S3-compatible bucket with a hash manifest and three-way diff (dry-run preview first; both-sides-changed files conflict and are never auto-overwritten). The password/secret key lives only in the OS keychain.",
            action_button(
                theme,
                "open-sync-dialog",
                "Open Sync dialog…",
                cx.listener(|this, _, _, cx| this.open_sync_dialog(cx)),
            ),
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
                .rounded(px(theme::corner::radius(8.0)))
                .bg(bg)
                .text_size(crate::ui_tokens::TEXT_BODY)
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
                    .rounded(px(theme::corner::radius(8.0)))
                    .bg(bg)
                    .text_size(crate::ui_tokens::TEXT_BODY)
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

/// Git-sync on/off + interval chips (Settings → General → Sync;
/// the same setters the Sync dialog uses, write-through).
fn sync_git_control(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let git = &app.settings().sync.git;
    let mut row = stack::row().gap(px(6.0));
    for (label, enabled) in [("Off", false), ("On", true)] {
        let active = git.enabled == enabled;
        let hover = theme.element_hover;
        let bg = if active {
            theme.accent
        } else {
            theme.surface_raised
        };
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("sync-git-{label}")))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(bg)
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(if active {
                    theme.on_accent
                } else {
                    theme.text_muted
                })
                .hover(move |style| style.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.set_git_sync_enabled(enabled, cx)))
                .child(label),
        );
    }
    for minutes in [5_u32, 15, 30, 60] {
        let active = git.interval_minutes == minutes;
        let hover = theme.element_hover;
        let bg = if active {
            theme.accent
        } else {
            theme.surface_raised
        };
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("sync-git-interval-{minutes}")))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(bg)
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(if active {
                    theme.on_accent
                } else {
                    theme.text_muted
                })
                .hover(move |style| style.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(
                    cx.listener(move |this, _, _, cx| this.set_git_sync_interval(minutes, cx)),
                )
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
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_color(if is_current {
            theme.accent
        } else {
            theme.border_faint
        })
        .child(
            ui::icons::icon(glyph::Vault)
                .size(crate::ui_tokens::icon_16())
                .text_color(theme.text_muted),
        )
        .child(
            stack::column()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .text_color(name_color)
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
        .child(
            gpui::div()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_SMALL)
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
                .rounded(px(theme::corner::radius(8.0)))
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
                        .size(crate::ui_tokens::icon_12())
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
        .rounded(px(theme::corner::radius(8.0)))
        .bg(theme.surface_raised)
        .border_1()
        .border_color(theme.border_faint)
        .text_size(crate::ui_tokens::TEXT_BODY)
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
    use ui::widgets::Controls as _;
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
                .rounded(px(theme::corner::radius(8.0)))
                .bg(bg)
                .text_size(crate::ui_tokens::TEXT_BODY)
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
    let settings = app.settings();
    stack::column()
        .gap(px(6.0))
        .child(group_title_scoped(theme, "Editor", Scope::Global))
        .child(setting_row(
            theme,
            "Default view for new tabs",
            "What a note opened in a new tab shows first. Existing tabs keep the view you left them in.",
            choice_control(
                theme,
                "default-view",
                settings.default_view,
                cx,
                |this, choice, cx| this.set_default_view(choice, cx),
            ),
        ))
        .child(setting_row(
            theme,
            "Default editing mode",
            "The editing face new tabs use, and the one leaving reading view returns to.",
            choice_control(
                theme,
                "default-editing-mode",
                settings.default_editing_mode,
                cx,
                |this, choice, cx| this.set_default_editing_mode(choice, cx),
            ),
        ))
        .child(setting_row(
            theme,
            "Show editing mode in status bar",
            "Name the current face (Live preview, Source, Reading) at the right of the status bar.",
            toggle_switch(
                theme,
                settings.show_editing_mode_status,
                "show-editing-mode-status-toggle",
                cx.listener(|this, _, _, cx| this.toggle_show_editing_mode_status(cx)),
            ),
        ))
        .child(group_title_scoped(theme, "Display", Scope::Global))
        .child(setting_row(
            theme,
            "Inline title",
            "Show the file name as an editable title at the top of the document. Clicking it renames the file (links update as usual).",
            toggle_switch(
                theme,
                settings.inline_title,
                "inline-title-toggle",
                cx.listener(|this, _, _, cx| this.toggle_inline_title(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Properties in document",
            "Frontmatter at the top of the document: as a property list, as raw YAML source, or hidden. The Properties pane edits them either way.",
            choice_control(
                theme,
                "properties-in-document",
                settings.properties_in_document,
                cx,
                |this, choice, cx| this.set_properties_in_document(choice, cx),
            ),
        ))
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
            "Formatting toolbar",
            "Bold, headings, lists and more above the editor. Also in the note menu and command palette.",
            toggle_switch(
                theme,
                app.formatting_toolbar(),
                "formatting-toolbar-toggle",
                cx.listener(|this, _, _, cx| this.toggle_formatting_toolbar(cx)),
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
                .rounded(px(theme::corner::radius(8.0)))
                .bg(bg)
                .text_size(crate::ui_tokens::TEXT_BODY)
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
        .child(group_title_scoped(theme, "Links", Scope::Global))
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
        .child(group_title_scoped(theme, "Writing", Scope::Global))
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
        .child(group_title_scoped(theme, "Spellcheck", Scope::Global))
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
                .rounded(px(theme::corner::radius(8.0)))
                .bg(bg)
                .text_size(crate::ui_tokens::TEXT_BODY)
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
                .text_size(crate::ui_tokens::TEXT_SMALL)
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
                    .rounded(px(theme::corner::radius(8.0)))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border_faint)
                    .text_size(crate::ui_tokens::TEXT_SMALL)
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
                                    .size(crate::ui_tokens::icon_12())
                                    .text_color(theme.text_muted),
                            ),
                    ),
            );
        }
        col = col.child(chips);
        if ignored.len() > SHOWN {
            col = col.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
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

fn about_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let locale = app.settings().locale;
    let t = |key: &'static str| i18n::t(locale, key);
    let global_path = crate::vault_config::global_state_file()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| format!("{} (no home directory)", t("about.unavailable")));
    let vault_config = app
        .vault_path()
        .map(|vault| {
            crate::vault_config::vault_state_file(vault)
                .display()
                .to_string()
        })
        .unwrap_or_else(|| t("about.no_vault").to_string());
    let startup = app.settings().startup_ms;
    // The real build version (Cargo.toml via update.rs), never a
    // literal typed here: a release bump is the only edit needed.
    let version = format!("v{}", crate::update::current_version());
    let update_status = app.update_status_text();
    let show_changelog = app.settings().show_changelog;
    let mut column = stack::column()
        .gap(px(6.0))
        .child(group_title(theme, t("about.app")))
        .child(info_row(
            theme,
            t("about.name"),
            t("about.name.desc"),
            "MindVault",
        ))
        .child(info_row(
            theme,
            t("about.version"),
            t("about.version.desc"),
            &version,
        ))
        .child(info_row(
            theme,
            t("about.engine"),
            t("about.engine.desc"),
            "GPUI + Bezel",
        ))
        .child(info_row(
            theme,
            t("about.last_startup"),
            t("about.last_startup.desc"),
            &if startup == 0 {
                t("about.measuring").to_string()
            } else {
                format!("{} ms", i18n::format_integer(locale, startup as i64))
            },
        ))
        .child(info_row(
            theme,
            "Startup breakdown",
            "Where this session's startup time went, slowest first. No hardware-acceleration toggle by design: GPUI picks the GPU with software fallback and exposes no switch; the performance overlay (View) shows the live GPU/CPU split.",
            &crate::diagnostics::startup_breakdown_line(&app.settings().startup_breakdown),
        ))
        .child(group_title(theme, t("about.updates")))
        .child(setting_row(
            theme,
            t("about.update_status"),
            &update_status,
            action_button(
                theme,
                "about-check-updates",
                if app.update_busy() {
                    t("about.checking")
                } else {
                    t("about.check_updates")
                },
                cx.listener(|this, _, _, cx| this.check_for_updates(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            t("about.changelog"),
            t("about.changelog.desc"),
            action_button(
                theme,
                "about-toggle-changelog",
                if show_changelog {
                    t("about.changelog.hide")
                } else {
                    t("about.changelog.show")
                },
                cx.listener(|this, _, _, cx| this.toggle_changelog(cx)),
            ),
        ));
    if show_changelog {
        column = column.child(changelog_section(app, theme));
    }
    column
        .child(data_safety_section(app, theme))
        .child(group_title(theme, t("about.diagnostics")))
        .child(info_row(
            theme,
            t("about.log_file"),
            "Errors and warnings are logged here (tracing, rotated at 2 MB). Open the folder to read or attach it to a bug report.",
            &crate::diagnostics::log_file()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| format!("{} (no config directory)", t("about.unavailable"))),
        ))
        .child(info_row(
            theme,
            t("about.crash_log"),
            "Written only while crash reporting is on (General \u{2192} Advanced, off by default). Local only \u{2014} MindVault never uploads it.",
            &crate::diagnostics::crash_file()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| format!("{} (no config directory)", t("about.unavailable"))),
        ))
        .child(info_row(
            theme,
            t("about.windows"),
            "Open windows sharing this vault model/index (multi-window hub).",
            &i18n::tf(
                locale,
                "about.windows_open",
                &[(
                    "count",
                    &i18n::format_integer(
                        locale,
                        crate::multi_window::window_infos().len() as i64,
                    ),
                )],
            ),
        ))
        .child(setting_row(
            theme,
            t("about.diagnostics_actions"),
            "Open the log folder, or copy a short summary (version, platform, log locations, last error, recent log lines \u{2014} no note names or contents) to paste into a bug report.",
            stack::row()
                .items_center()
                .gap(px(8.0))
                .child(action_button(
                    theme,
                    "about-open-log-folder",
                    t("about.open_log_folder"),
                    cx.listener(|this, _, _, cx| this.open_log_folder(cx)),
                ))
                .child(action_button(
                    theme,
                    "about-copy-diagnostics",
                    t("about.copy_diagnostics"),
                    cx.listener(|this, _, _, cx| this.copy_diagnostics(cx)),
                ))
                .into_any_element(),
        ))
        .child(group_title(theme, t("about.config_locations")))
        .child(info_row(
            theme,
            t("about.all_vaults_settings"),
            "Global preferences: theme, fonts, editor and interface settings, hotkeys.",
            &global_path,
        ))
        .child(setting_row(
            theme,
            t("about.this_vault_settings"),
            "Per-vault state: tabs, bookmarks, files & links behaviour, plugin decisions. Travels with the vault folder.",
            stack::row()
                .items_center()
                .gap(px(8.0))
                .child(
                    gpui::div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(theme::corner::radius(8.0)))
                        .bg(theme.surface_raised)
                        .border_1()
                        .border_color(theme.border_faint)
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_muted)
                        .child(vault_config),
                )
                .child(action_button(
                    theme,
                    "about-open-vault-config",
                    t("about.open_folder"),
                    cx.listener(|this, _, _, cx| this.open_vault_config_folder(cx)),
                ))
                .into_any_element(),
        ))
        .child(
            gpui::div()
                .py(px(8.0))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(
                    "Hardware acceleration is not a switch MindVault can offer: \
                     GPUI renders on the GPU where one is available and falls back \
                     to software rendering where it is not, with no setting in \
                     between. The performance overlay (General \u{2192} Developer) \
                     shows which you got.",
                ),
        )
        .into_any_element()
}

/// About → Changelog: the embedded `CHANGELOG.md` (see
/// `about.rs`), newest first, dates in the interface language.
/// Capped at the three newest releases so About stays a summary;
/// the full history ships in the repo file.
fn changelog_section(app: &NotesApp, theme: &Theme) -> AnyElement {
    let locale = app.settings().locale;
    let mut column = stack::column()
        .gap(px(10.0))
        .py(px(8.0))
        .px(px(14.0))
        .rounded(px(theme::corner::radius(10.0)))
        .bg(theme.surface_raised)
        .border_1()
        .border_color(theme.border_faint);
    for release in crate::about::releases().into_iter().take(3) {
        let heading = if release.version == "Unreleased" {
            i18n::t(locale, "about.changelog.unreleased").to_string()
        } else {
            format!("v{}", release.version)
        };
        let date = release.date.as_deref().map(|date| {
            crate::about::iso_date_parts(date)
                .map(|(year, month, day)| i18n::format_date(locale, year, month, day))
                .unwrap_or_else(|| date.to_string())
        });
        let mut block = stack::column().gap(px(4.0)).child(
            stack::row()
                .items_center()
                .gap(px(8.0))
                .child(
                    gpui::div()
                        .text_size(px(14.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(heading),
                )
                .when_some(date, |row, date| {
                    row.child(
                        gpui::div()
                            .text_size(px(12.0))
                            .text_color(theme.text_faint)
                            .child(date),
                    )
                }),
        );
        for (section, bullets) in &release.sections {
            if !section.is_empty() {
                block = block.child(
                    gpui::div()
                        .pt(px(4.0))
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_faint)
                        .child(section.to_uppercase()),
                );
            }
            for bullet in bullets {
                block = block.child(
                    stack::row()
                        .items_start()
                        .gap(px(8.0))
                        .child(
                            gpui::div()
                                .text_size(px(13.0))
                                .text_color(theme.text_faint)
                                .child("\u{2022}"),
                        )
                        .child(
                            gpui::div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(13.0))
                                .text_color(theme.text_muted)
                                .child(bullet.clone()),
                        ),
                );
            }
        }
        column = column.child(block);
    }
    column.into_any_element()
}

/// Settings -> About -> Data safety: the guarantees from
/// `crate::data_safety` (the same list `context/data-safety.md`
/// documents, each backed by named tests) plus the live snapshot /
/// crash-recovery status for the open vault.
fn data_safety_section(app: &NotesApp, theme: &Theme) -> AnyElement {
    let status = crate::data_safety::safety_status(app.vault_path());
    let snapshot_value = if app.vault_path().is_none() {
        "No vault opened".to_string()
    } else if status.snapshot_count == 0 {
        "No snapshots yet".to_string()
    } else {
        let newest = status
            .newest_snapshot_ms
            .map(|ms| {
                format!(
                    ", newest {}",
                    crate::data_safety::format_age(ms, crate::recovery::now_ms())
                )
            })
            .unwrap_or_default();
        format!(
            "{} snapshots \u{b7} {} notes \u{b7} {}{}",
            status.snapshot_count,
            status.notes_with_snapshots,
            crate::data_safety::format_bytes(status.snapshot_bytes),
            newest
        )
    };
    let recovery_value = if status.recovery_entries == 0 {
        "Nothing held".to_string()
    } else {
        format!("{} unsaved buffer(s) held", status.recovery_entries)
    };
    let mut column = stack::column()
        .gap(px(6.0))
        .child(group_title(theme, i18n::t(app.settings().locale, "about.data_safety")))
        .child(info_row(
            theme,
            "Snapshot status",
            "Previous versions kept in this vault's .mindvault/snapshots/              (plain markdown, at most 50 per note / 30 days). Restore from              a note's file-recovery dialog.",
            &snapshot_value,
        ))
        .child(info_row(
            theme,
            "Crash recovery",
            "Unsaved buffers held for this vault so a crash cannot lose              them. Empty is normal: a clean shutdown clears recovery.",
            &recovery_value,
        ));
    for guarantee in crate::data_safety::GUARANTEES {
        column = column.child(info_row(
            theme,
            guarantee.title,
            guarantee.detail,
            "Guaranteed \u{b7} test-backed",
        ));
    }
    column.into_any_element()
}

fn group_title(theme: &Theme, title: &str) -> AnyElement {
    gpui::div()
        .pt(px(14.0))
        .pb(px(4.0))
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_faint)
        .child(title.to_uppercase())
        .into_any_element()
}

/// A group heading that says where its settings live: this vault's
/// `.mindvault/state.json`, or the global config for every vault.
/// Per-vault settings UI is only honest if the scope is visible.
fn group_title_scoped(theme: &Theme, title: &str, scope: Scope) -> AnyElement {
    stack::row()
        .w_full()
        .items_center()
        .gap(px(8.0))
        .pt(px(14.0))
        .pb(px(4.0))
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_faint)
                .child(title.to_uppercase()),
        )
        .child(
            gpui::div()
                .px(px(6.0))
                .py(px(1.0))
                .rounded(px(theme::corner::radius(6.0)))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_CAPTION)
                .text_color(theme.text_muted)
                .child(scope.label()),
        )
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Vault,
    Global,
}

impl Scope {
    fn label(self) -> &'static str {
        match self {
            Self::Vault => "This vault",
            Self::Global => "All vaults",
        }
    }
}

/// A row of choice chips for a `Choice` setting: one chip per
/// option, the current one filled. `on_pick` writes through.
fn choice_control<T: Choice + 'static>(
    theme: &Theme,
    id_prefix: &'static str,
    current: T,
    cx: &mut Context<NotesApp>,
    on_pick: impl Fn(&mut NotesApp, T, &mut Context<NotesApp>) + Clone + 'static,
) -> AnyElement {
    let mut row = stack::row().gap(px(6.0)).flex_wrap();
    for choice in T::ALL {
        let choice = *choice;
        let active = choice == current;
        let hover = theme.element_hover;
        let bg = if active {
            theme.accent
        } else {
            theme.surface_raised
        };
        let on_pick = on_pick.clone();
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("{id_prefix}-{}", choice.id())))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(bg)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(if active {
                    theme.on_accent
                } else {
                    theme.text_muted
                })
                .hover(move |s| s.bg(if active { bg } else { hover }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| on_pick(this, choice, cx)))
                .child(choice.label()),
        );
    }
    row.into_any_element()
}

fn setting_row(theme: &Theme, title: &str, description: &str, control: AnyElement) -> AnyElement {
    stack::row()
        .w_full()
        .items_start()
        .flex_wrap()
        .gap(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            stack::column()
                .flex_1()
                .min_w(px(220.0))
                .gap(px(3.0))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                        .text_color(theme.text)
                        .child(title.to_string()),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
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
            .rounded(px(theme::corner::radius(8.0)))
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border_faint)
            .text_size(crate::ui_tokens::TEXT_SMALL)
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
        .child(group_title_scoped(theme, "Templates", Scope::Vault))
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
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(match template_count {
                    0 => "No templates found in that folder yet.".to_string(),
                    1 => "1 template found.".to_string(),
                    n => format!("{n} templates found."),
                }),
        );

    col = col
        .child(group_title_scoped(theme, "Dynamic templates", Scope::Vault))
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
    let busy = app.plugin_registry_busy();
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
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(
                    "Plugins live in this vault's .mindvault/plugins folder and run \
                     sandboxed (QuickJS): no filesystem or network access except \
                     through the permissions you grant. Plugins are disabled by \
                     default; enabling one grants its declared permissions except \
                     network and secrets, which always need their own toggles. JavaScript inside \
                     notes is never executed. Installing or updating a plugin never runs it.",
                ),
        );

    if app.vault_path().is_none() {
        return col
            .child(
                gpui::div()
                    .py(px(8.0))
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_faint)
                    .child("Open a vault to manage its plugins."),
            )
            .into_any_element();
    }

    // ---- registry browser -------------------------------------------------
    col = col
        .child(group_title_scoped(theme, "Browse plugins", Scope::Vault))
        .child(setting_row(
            theme,
            "Registry index URL",
            "A JSON index of plugins ({\"plugins\": [{id, name, version, download_url, \
             permissions}]}). MindVault ships no default registry yet; point this at one \
             you trust. Saved for this vault as you type.",
            gpui::div()
                .w(px(300.0))
                .child(app.plugin_registry_url_field())
                .into_any_element(),
        ))
        .child(
            stack::row()
                .gap(px(8.0))
                .py(px(4.0))
                .flex_wrap()
                .child(action_button_tip(
                    theme,
                    "plugins-registry-refresh",
                    if busy {
                        "Working…"
                    } else {
                        "Refresh registry"
                    },
                    "Fetch the registry index and check installed plugins for updates",
                    cx.listener(|this, _, _, cx| this.refresh_plugin_registry(cx)),
                ))
                .child(gpui::div().w(px(260.0)).child(app.plugin_search_field())),
        );
    let status = app.plugin_registry_status();
    if !status.is_empty() {
        col = col.child(
            gpui::div()
                .py(px(2.0))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(status.to_string()),
        );
    }
    let query = app.plugin_search_field().read(cx).content().to_string();
    let registry = crate::plugin_registry::filter_entries(app.plugin_registry_entries(), &query);
    if app.plugin_registry_entries().is_empty() {
        col = col.child(
            gpui::div()
                .py(px(4.0))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child(
                    "Nothing fetched yet. Refresh the registry, or install a plugin \
                     directly below.",
                ),
        );
    } else if registry.is_empty() {
        col = col.child(
            gpui::div()
                .py(px(4.0))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child(format!("No registry plugins match {query:?}.")),
        );
    }
    for entry in registry.into_iter().take(50) {
        col = col.child(registry_card(theme, entry, &entries, cx));
    }

    // ---- direct install ---------------------------------------------------
    col = col
        .child(group_title_scoped(theme, "Install directly", Scope::Vault))
        .child(
            stack::row()
                .gap(px(8.0))
                .py(px(4.0))
                .flex_wrap()
                .child(action_button_tip(
                    theme,
                    "plugins-install-local",
                    "Install from folder or .zip…",
                    "Pick a plugin folder (manifest.json + main.js) or a .zip package; \
                     an installed plugin with the same id is updated in place",
                    cx.listener(|this, _, _, cx| this.install_plugin_from_local(cx)),
                ))
                .child(action_button_tip(
                    theme,
                    "plugins-install-example",
                    "Install example plugin",
                    "Copy the bundled Word Count example into this vault (starts disabled)",
                    cx.listener(|this, _, _, cx| this.install_example_plugin(cx)),
                ))
                .child(action_button_tip(
                    theme,
                    "plugins-rescan",
                    "Rescan plugins",
                    "Re-discover plugin folders copied into .mindvault/plugins by hand",
                    cx.listener(|this, _, _, cx| this.rescan_plugins(cx)),
                )),
        )
        .child(
            stack::row()
                .gap(px(8.0))
                .py(px(4.0))
                .flex_wrap()
                .items_center()
                .child(
                    gpui::div()
                        .w(px(380.0))
                        .child(app.plugin_install_url_field()),
                )
                .child(action_button_tip(
                    theme,
                    "plugins-install-url",
                    "Install from URL",
                    "Download a plugin .zip over https and install it (starts disabled; \
                     an installed plugin with the same id is updated)",
                    cx.listener(|this, _, _, cx| this.install_plugin_from_url_field(cx)),
                )),
        );

    // ---- installed --------------------------------------------------------
    col = col.child(group_title_scoped(theme, "Installed plugins", Scope::Vault));
    if entries.is_empty() {
        col = col.child(
            gpui::div()
                .py(px(8.0))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child(
                    "No plugins in this vault yet. Install one above, or copy a plugin \
                     folder into .mindvault/plugins/ and rescan.",
                ),
        );
    }
    for entry in &entries {
        col = col.child(plugin_card(app, theme, entry, cx));
    }

    // Secrets: OS-keychain backend status + stored key names.
    // Values never enter the vault and are never shown; the index
    // holds names only so they can be listed and deleted here.
    col = col.child(group_title_scoped(
        theme,
        "Secrets (OS keychain)",
        Scope::Global,
    ));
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
            .text_size(crate::ui_tokens::TEXT_SMALL)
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
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child("No plugin secrets stored for this vault."),
        );
    }
    col.into_any_element()
}

/// `action_button` with a hover tooltip saying what it will do.
fn action_button_tip(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    tip: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(id.into())
        .role(gpui::Role::Button)
        .aria_label(label)
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(theme::corner::radius(8.0)))
        .bg(theme.surface_raised)
        .border_1()
        .border_color(theme.border_faint)
        .text_size(crate::ui_tokens::TEXT_BODY)
        .text_color(theme.text)
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .tooltip(move |window, cx| ui::tooltip::Tooltip::text(tip, window, cx))
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

/// Declared capabilities as chips: granted ones lit, the rest muted;
/// hovering a chip explains the capability in plain words. Shown
/// before install (registry), before enabling, and while running —
/// the same display everywhere so there is one thing to learn.
fn capability_chips(
    theme: &Theme,
    id_prefix: &str,
    permissions: &[crate::plugins::Permission],
    granted: &[crate::plugins::Permission],
    enabled: bool,
) -> AnyElement {
    if permissions.is_empty() {
        return gpui::div()
            .py(px(2.0))
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .text_color(theme.text_faint)
            .child("Declares no permissions.")
            .into_any_element();
    }
    let mut row = stack::row().gap(px(6.0)).py(px(3.0)).flex_wrap();
    for permission in permissions {
        let is_granted = enabled && granted.contains(permission);
        let tip = permission.description();
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!(
                    "capability-chip-{id_prefix}-{}-{}",
                    permission.as_str(),
                    if is_granted { "granted" } else { "off" }
                )))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(if is_granted {
                    theme.accent
                } else {
                    theme.surface_raised
                })
                .border_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(if is_granted {
                    theme.on_accent
                } else {
                    theme.text_muted
                })
                .tooltip(move |window, cx| ui::tooltip::Tooltip::text(tip, window, cx))
                .child(format!(
                    "{} {}",
                    if is_granted { "✓" } else { "○" },
                    permission.label()
                )),
        );
    }
    row.into_any_element()
}

/// One registry entry in the browser: identity, description,
/// declared capabilities, and Install / Update / Installed state
/// against what is actually in the vault.
fn registry_card(
    theme: &Theme,
    entry: &crate::plugin_registry::RegistryEntry,
    installed: &[crate::plugins::EntryInfo],
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let installed_version = installed
        .iter()
        .find(|known| known.id() == entry.id)
        .and_then(|known| known.manifest.as_ref())
        .map(|manifest| manifest.version.clone());
    let update = installed_version.as_deref().is_some_and(|version| {
        crate::plugin_registry::compare_versions(&entry.version, version)
            == std::cmp::Ordering::Greater
    });
    let author = entry.author.clone().unwrap_or_default();
    let mut card = stack::column()
        .w_full()
        .gap(px(2.0))
        .py(px(10.0))
        .px(px(12.0))
        .rounded(px(theme::corner::radius(10.0)))
        .border_1()
        .border_color(theme.border_faint)
        .bg(theme.surface_card)
        .child(
            stack::row()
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
                                .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(format!("{} {}", entry.name, entry.version)),
                        )
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_LABEL)
                                .text_color(theme.text_faint)
                                .child(match (&installed_version, author.is_empty()) {
                                    (Some(version), true) => {
                                        format!("{} · installed {version}", entry.id)
                                    }
                                    (Some(version), false) => {
                                        format!("{} · by {author} · installed {version}", entry.id)
                                    }
                                    (None, true) => entry.id.clone(),
                                    (None, false) => format!("{} · by {author}", entry.id),
                                }),
                        ),
                )
                .child(if installed_version.is_some() && !update {
                    gpui::div()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(theme::corner::radius(8.0)))
                        .bg(theme.surface_raised)
                        .border_1()
                        .border_color(theme.border_faint)
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.success)
                        .child("Installed")
                        .into_any_element()
                } else {
                    let picked = entry.clone();
                    action_button_tip(
                        theme,
                        SharedString::from(format!("registry-install-{}", entry.id)),
                        if update { "Update" } else { "Install" },
                        if update {
                            "Download the newer package and replace the installed copy; \
                             enable/grant decisions are kept (new permissions start ungranted)"
                        } else {
                            "Download this plugin package; it installs disabled so you can \
                             review its permissions first"
                        },
                        cx.listener(move |this, _, _, cx| {
                            this.install_registry_plugin(picked.clone(), cx)
                        }),
                    )
                }),
        );
    if !entry.description.is_empty() {
        card = card.child(
            gpui::div()
                .py(px(2.0))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(entry.description.clone()),
        );
    }
    card = card.child(capability_chips(
        theme,
        &entry.id,
        &entry.permissions,
        &[],
        false,
    ));
    card.into_any_element()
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
        .rounded(px(theme::corner::radius(10.0)))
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
                        .text_size(crate::ui_tokens::TEXT_SUBHEAD)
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
                        .text_size(crate::ui_tokens::TEXT_LABEL)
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
                .rounded(px(theme::corner::radius(8.0)))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_LABEL)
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
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(description),
        );
    }
    if entry
        .manifest
        .as_ref()
        .is_some_and(|manifest| manifest.obsidian_shim)
    {
        card = card.child(
            gpui::div()
                .py(px(2.0))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.warning)
                .child(
                    "Obsidian plugin, run through the compatibility shim: commands, ribbon, \
                     notices, code-block processors and saved data map onto MindVault's \
                     sandboxed API; DOM, views, editor extensions and network do not. \
                     The permissions below are the shim's surface, each revocable.",
                ),
        );
    }

    // Provenance + update/uninstall (Wave 12). Update re-fetches the
    // recorded source (or a newer registry entry); uninstall is a
    // two-click confirm that also deletes keychain secrets and every
    // persisted decision about the plugin.
    if let Some(manifest) = &entry.manifest {
        let source_line = match settings.sources.get(&plugin_id) {
            Some(source) => format!("Installed from {}: {}", source.kind, source.origin),
            None => "Copied into .mindvault/plugins by hand (no recorded source)".to_string(),
        };
        let update_available = app
            .plugin_update_available(&plugin_id, &manifest.version)
            .map(|entry| entry.version);
        card = card.child(
            gpui::div()
                .py(px(2.0))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(match &update_available {
                    Some(version) => format!("{source_line} · update {version} available"),
                    None => source_line,
                }),
        );
        card = card.child(capability_chips(
            theme,
            &plugin_id,
            &manifest.permissions,
            settings.grants(&plugin_id),
            enabled,
        ));
        let armed = app.plugin_pending_uninstall() == Some(plugin_id.as_str());
        let update_id = plugin_id.clone();
        let uninstall_id = plugin_id.clone();
        let mut actions = stack::row()
            .gap(px(8.0))
            .py(px(4.0))
            .flex_wrap()
            .child(action_button_tip(
                theme,
                SharedString::from(format!("plugin-update-{plugin_id}")),
                if update_available.is_some() {
                    "Update"
                } else {
                    "Check for update"
                },
                "Re-fetch this plugin from its recorded source (or the registry);                  enable/grant decisions are kept, new permissions start ungranted",
                cx.listener(move |this, _, _, cx| this.update_plugin(&update_id, cx)),
            ))
            .child(action_button_tip(
                theme,
                SharedString::from(format!("plugin-uninstall-{plugin_id}")),
                if armed {
                    "Click again to uninstall"
                } else {
                    "Uninstall"
                },
                "Remove the plugin folder, its keychain secrets, and its saved                  settings/decisions from this vault",
                cx.listener(move |this, _, _, cx| this.uninstall_plugin(&uninstall_id, cx)),
            ));
        if armed {
            actions = actions.child(action_button_tip(
                theme,
                SharedString::from(format!("plugin-uninstall-cancel-{plugin_id}")),
                "Keep plugin",
                "Cancel uninstalling this plugin",
                cx.listener(|this, _, _, cx| this.cancel_plugin_uninstall(cx)),
            ));
        }
        card = card.child(actions);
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
                        .text_size(crate::ui_tokens::TEXT_SMALL)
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
                    .text_size(crate::ui_tokens::TEXT_SMALL)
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
            card = card.child(
                gpui::div()
                    .py(px(2.0))
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .child(
                        "Enabling grants the declared permissions above except                          network/secrets, which always need their own toggles.",
                    ),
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
                    .text_size(crate::ui_tokens::TEXT_SMALL)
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
            .rounded(px(theme::corner::radius(8.0)))
            .bg(theme.surface_raised);
        for line in entry.log.iter().rev().take(6).rev() {
            log = log.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_muted)
                    .child(line.clone()),
            );
        }
        card = card.child(log);
    }

    card.into_any_element()
}

// ---- Files & links tab ------------------------------------------------------
//
// Obsidian's Files and links page: where new files go, how links
// are written, what deleting does. Everything here is per vault
// (`.mindvault/state.json`) except link spelling, which follows
// the writer across vaults like the editor settings do. Every
// control writes through immediately and is honoured by the code
// path it names — no decorative rows.

fn files_links_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let settings = app.settings();
    stack::column()
        .gap(px(6.0))
        .child(group_title_scoped(theme, "New files", Scope::Vault))
        .child(setting_row(
            theme,
            "Default file to open",
            "What opening this vault lands on: the tabs and note you left, or a fresh empty tab. Your tabs are still saved either way.",
            choice_control(
                theme,
                "default-file-to-open",
                settings.default_file_to_open,
                cx,
                |this, choice, cx| this.set_default_file_to_open(choice, cx),
            ),
        ))
        .child(setting_row(
            theme,
            "Always focus new tabs",
            "Tabs opened in the background (quick switcher Ctrl+Enter, Open in new tab) take focus. Off: they open behind the current tab.",
            toggle_switch(
                theme,
                settings.always_focus_new_tabs,
                "always-focus-new-tabs-toggle",
                cx.listener(|this, _, _, cx| this.toggle_always_focus_new_tabs(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Default location for new notes",
            "Where a new note's file is created when it is first saved.",
            choice_control(
                theme,
                "new-notes-location",
                settings.new_notes_location,
                cx,
                |this, choice, cx| this.set_new_notes_location(choice, cx),
            ),
        ))
        .child(setting_row(
            theme,
            "New notes folder",
            "Folder inside the vault for the \u{201c}specified folder\u{201d} choice above, relative to the vault root. Created on first use if missing.",
            gpui::div()
                .w(px(220.0))
                .child(app.new_notes_folder_field())
                .into_any_element(),
        ))
        .child(setting_row(
            theme,
            "Attachments folder",
            "Folder inside the vault where pasted and dropped images are stored, relative to the vault root. Leave empty to store them at the vault root. A path that escapes the vault falls back to \u{201c}attachments\u{201d}.",
            gpui::div()
                .w(px(220.0))
                .child(app.attachments_field())
                .into_any_element(),
        ))
        .child(setting_row(
            theme,
            "Drawings folder",
            "Folder inside the vault where new drawings (Excalidraw-compatible .excalidraw.md files) are created, relative to the vault root. Leave empty to create them at the vault root.",
            gpui::div()
                .w(px(220.0))
                .child(app.drawings_field())
                .into_any_element(),
        ))
        .child(group_title_scoped(theme, "Links", Scope::Global))
        .child(setting_row(
            theme,
            "Use [[Wikilinks]]",
            "New links from the [[ menu and explorer drags are written as [[wikilinks]]. Off: standard Markdown links, [title](path.md). Existing links are never rewritten.",
            toggle_switch(
                theme,
                settings.use_wikilinks,
                "use-wikilinks-toggle",
                cx.listener(|this, _, _, cx| this.toggle_use_wikilinks(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "New link format",
            "How much path a new link carries. Shortest uses the bare title unless another note shares it; relative is spelled from the current note's folder; absolute is the full vault path.",
            choice_control(
                theme,
                "link-path-style",
                settings.link_path_style,
                cx,
                |this, choice, cx| this.set_link_path_style(choice, cx),
            ),
        ))
        .child(group_title_scoped(theme, "Link maintenance", Scope::Vault))
        .child(setting_row(
            theme,
            "Automatically update internal links",
            "Renaming or moving a file rewrites links to it across the vault. Off: links keep the old spelling and may break.",
            toggle_switch(
                theme,
                settings.auto_update_links,
                "auto-update-links-toggle",
                cx.listener(|this, _, _, cx| this.toggle_auto_update_links(cx)),
            ),
        ))
        .child(setting_row(
            theme,
                "Show all file types",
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
            "Excluded files",
            "Comma-separated patterns for this vault, e.g. \u{201c}archive, *.tmp, drafts/**\u{201d}. Matching files and folders are hidden from the explorer and left out of the index and search. A plain name matches at any depth; * stays within one path segment, ** spans segments.",
            gpui::div()
                .w(px(220.0))
                .child(app.excluded_field())
                .into_any_element(),
        ))
        .child(group_title_scoped(theme, "Trash", Scope::Vault))
        .child(setting_row(
            theme,
            "Confirm before deleting",
            "Ask before a file or folder is moved to the trash. Off: explorer and menu deletes happen immediately (they still go to the system trash, never a permanent delete).",
            toggle_switch(
                theme,
                settings.confirm_before_delete,
                "confirm-before-delete-toggle",
                cx.listener(|this, _, _, cx| this.toggle_confirm_before_delete(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Delete attachments when deleting",
            "Attachments embedded only by the note being deleted: ask in the delete dialog, always move them to the trash with it, or always keep them. Attachments another note still uses are never touched.",
            choice_control(
                theme,
                "delete-attachments",
                settings.delete_attachments,
                cx,
                |this, choice, cx| this.set_delete_attachments(choice, cx),
            ),
        ))
        .child(info_row(
            theme,
            "Deleted files",
            "Where deleted files go. MindVault has no permanent-delete mode: recovery from the system trash is always possible.",
            "Move to system trash",
        ))
        .into_any_element()
}

// ---- Canvas tab -------------------------------------------------------------

fn canvas_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let settings = app.settings();
    let threshold = settings.canvas_zoom_threshold;
    stack::column()
        .gap(px(6.0))
        .child(group_title_scoped(theme, "Canvas", Scope::Vault))
        .child(setting_row(
            theme,
            "Default location for new canvas files",
            "Folder inside the vault where new canvases are created, relative to the vault root. Leave empty for the vault root. Creating a canvas inside a folder from its context menu still uses that folder.",
            gpui::div()
                .w(px(220.0))
                .child(app.canvas_folder_field())
                .into_any_element(),
        ))
        .child(group_title_scoped(theme, "Behaviour", Scope::Global))
        .child(setting_row(
            theme,
            "Snap to objects",
            "A dragged card catches on other cards' edges and centres. Applies to canvases opened after the change.",
            toggle_switch(
                theme,
                settings.canvas_snap_objects,
                "canvas-snap-objects-toggle",
                cx.listener(|this, _, _, cx| this.toggle_canvas_snap_objects(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Show card names",
            "The file name above a note card's content.",
            choice_control(
                theme,
                "canvas-card-names",
                settings.canvas_card_names,
                cx,
                |this, choice, cx| this.set_canvas_card_names(choice, cx),
            ),
        ))
        .child(setting_row(
            theme,
            "Zoom threshold for hiding card content",
            "Below this zoom, note cards show only their name — large boards stay fast. 0% never hides content.",
            stack::row()
                .items_center()
                .gap(px(6.0))
                .child(small_button(
                    theme,
                    SharedString::from("canvas-threshold-down"),
                    "\u{2212}",
                    threshold == 0,
                    cx.listener(|this, _, _, cx| this.step_canvas_zoom_threshold(-10, cx)),
                ))
                .child(
                    gpui::div()
                        .min_w(px(48.0))
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text)
                        .child(format!("{threshold}%")),
                )
                .child(small_button(
                    theme,
                    SharedString::from("canvas-threshold-up"),
                    "+",
                    threshold >= 100,
                    cx.listener(|this, _, _, cx| this.step_canvas_zoom_threshold(10, cx)),
                ))
                .into_any_element(),
        ))
        .child(
            gpui::div()
                .py(px(8.0))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(
                    "Mouse wheel zooms and dragging the background pans; that is the \
                     canvas engine's one gesture set, so there is no wheel/Ctrl-drag \
                     switch to offer here.",
                ),
        )
        .into_any_element()
}

// ---- Core plugins -----------------------------------------------------------
//
// The registry lives in `builtin_plugins.rs`: every ribbon option
// and built-in module is a plugin there. This tab is its list
// (icon, name, on/off) plus a settings page per plugin (gear):
// Enabled, Show in ribbon, the plugin's own schema rows, its
// dedicated tab if it has one, and its commands.

pub use crate::builtin_plugins::BUILTIN_PLUGINS as CORE_PLUGINS;
pub use crate::builtin_plugins::BuiltinPlugin as CorePlugin;

/// The built-in plugin a command belongs to, if any.
pub fn core_plugin_for_command(command_id: &str) -> Option<&'static CorePlugin> {
    crate::builtin_plugins::plugin_for_command(command_id)
}

fn core_plugins_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    if let Some(id) = app.settings().core_plugin_page {
        if let Some(plugin) = crate::builtin_plugins::by_id(id) {
            return core_plugin_page(app, theme, plugin, cx);
        }
    }
    // The list mirrors the ribbon: movable plugins in the user's
    // order (drag the grip, or use the arrows — the ribbon
    // follows live), then the pinned essential cluster, then
    // modules without a ribbon button. Turning a plugin off
    // removes its ribbon icon at once; back on, it returns to
    // this place in the order.
    let order = crate::builtin_plugins::sanitize_order(&app.settings().plugin_order);
    let col = stack::column()
        .gap(px(6.0))
        .child(group_title_scoped(theme, "Core plugins", Scope::Vault))
        .child(
            gpui::div()
                .py(px(4.0))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(
                    "Every left-panel option is a built-in plugin. Turning one off \
                     removes its icon from the left panel at once, removes its \
                     commands from the palette, closes its pane, and refuses its \
                     shortcuts with a notice — nothing is deleted, and turning it \
                     back on brings the icon back in its place below. Drag the \
                     grip (here, or the icon itself in the left panel) to change \
                     the order. The gear opens the plugin's own settings. \
                     Choices are saved per vault.",
                ),
        )
        .child(
            gpui::div()
                .id("core-plugin-order-reset")
                .flex_none()
                .self_start()
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(8.0))
                .bg(theme.surface_raised)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .hover(|s| s.bg(theme.element_hover))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.reset_plugin_order(cx)))
                .child("Reset ribbon order"),
        )
        .child(group_title(theme, "Left panel order"));

    let mut movable = stack::column().w_full();
    let mut rest = stack::column().w_full();
    let mut section = 0; // 0 movable, 1 essential, 2 modules
    for plugin in crate::builtin_plugins::settings_list_order(&app.settings().plugin_order) {
        let enabled = app.core_plugin_enabled(plugin.id);
        let id = plugin.id;
        let movable_at = order.iter().position(|kept| kept == id);
        if plugin.essential && section == 0 {
            section = 1;
            rest = rest.child(group_title(theme, "Always on — pinned at the bottom"));
        }
        if plugin.ribbon.is_none() && section < 2 {
            section = 2;
            rest = rest.child(group_title(theme, "Modules"));
        }
        let mut controls = stack::row().items_center().gap(px(4.0));
        if let Some(at) = movable_at {
            for (delta, glyph, label) in [
                (-1_isize, glyph::ChevronUp, "Move up"),
                (1_isize, glyph::ChevronDown, "Move down"),
            ] {
                let disabled = (delta < 0 && at == 0) || (delta > 0 && at + 1 >= order.len());
                controls = controls.child(
                    gpui::div()
                        .id(SharedString::from(format!(
                            "core-plugin-{id}-move-{}",
                            if delta < 0 { "up" } else { "down" }
                        )))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .opacity(if disabled { 0.3 } else { 1.0 })
                        .hover(|s| s.bg(theme.element_hover))
                        .cursor_pointer()
                        .tooltip(move |window, cx| ui::tooltip::Tooltip::text(label, window, cx))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.move_core_plugin(id, delta, cx)),
                        )
                        .child(
                            ui::icons::icon(glyph)
                                .size(crate::ui_tokens::ICON_14)
                                .text_color(theme.text_muted),
                        ),
                );
            }
        }
        controls = controls.child(
            gpui::div()
                .id(SharedString::from(format!("core-plugin-settings-{id}")))
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.0))
                .rounded(px(8.0))
                .hover(|s| s.bg(theme.element_hover))
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    ui::tooltip::Tooltip::text(format!("{} settings", plugin.name), window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_core_plugin_page(id, cx);
                }))
                .child(
                    ui::icons::icon(glyph::Settings)
                        .size(crate::ui_tokens::ICON_14)
                        .text_color(theme.text_muted),
                ),
        );
        if plugin.essential {
            controls = controls.child(
                gpui::div()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(theme.surface_raised)
                    .text_size(crate::ui_tokens::TEXT_CAPTION)
                    .text_color(theme.text_muted)
                    .child("Always on"),
            );
        } else {
            controls = controls.child(toggle_switch(
                theme,
                enabled,
                SharedString::from(format!("core-plugin-{id}-toggle")),
                cx.listener(move |this, _, _, cx| this.toggle_core_plugin(id, cx)),
            ));
        }
        // Drag grip for movable rows; a fixed-width spacer keeps
        // every other row aligned with them.
        let grip: AnyElement = if movable_at.is_some() {
            let grip = gpui::div()
                .id(SharedString::from(format!("core-plugin-{id}-grip")))
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.0))
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    ui::tooltip::Tooltip::text("Drag to reorder", window, cx)
                })
                .child(
                    ui::icons::icon(glyph::GripVertical)
                        .size(crate::ui_tokens::ICON_14)
                        .text_color(theme.text_faint),
                );
            app.settings_plugin_drag()
                .handle(id, grip)
                .into_any_element()
        } else {
            gpui::div().w(px(24.0)).into_any_element()
        };
        let row = stack::row()
            .w_full()
            .items_start()
            .gap(px(12.0))
            .py(px(12.0))
            .border_b_1()
            .border_color(theme.border_faint)
            .child(grip)
            .child(
                ui::icons::icon(plugin.icon)
                    .size(crate::ui_tokens::ICON_16)
                    .text_color(if enabled {
                        theme.text
                    } else {
                        theme.text_faint
                    }),
            )
            .child(
                stack::column()
                    .flex_1()
                    .min_w(px(220.0))
                    .gap(px(3.0))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                            .text_color(theme.text)
                            .child(plugin.name),
                    )
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(plugin.description),
                    ),
            )
            .child(controls);
        if movable_at.is_some() {
            movable = movable.child(row);
        } else {
            rest = rest.child(row);
        }
    }
    let drop_handle = cx.entity().downgrade();
    let region = app
        .settings_plugin_drag()
        .region(
            "core-plugin-order-region",
            (),
            gpui::Axis::Vertical,
            movable,
        )
        .feedback(ui::drag::Feedback::Indicator)
        .axis_locked()
        .w_full()
        .on_drop(
            move |drop: &ui::drag::Drop<(), &'static str>, _window, cx| {
                let drop = drop.clone();
                drop_handle
                    .update(cx, |this, cx| this.drop_core_plugin(&drop, cx))
                    .ok();
            },
        );
    col.child(region).child(rest).into_any_element()
}

fn core_plugin_page(
    app: &NotesApp,
    theme: &Theme,
    plugin: &'static CorePlugin,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let id = plugin.id;
    let enabled = app.core_plugin_enabled(id);
    let mut col = stack::column()
        .gap(px(6.0))
        .child(
            gpui::div()
                .id("core-plugin-back")
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(theme.text_muted)
                .hover(|s| s.text_color(theme.text))
                .on_click(cx.listener(|this, _, _, cx| this.open_core_plugin_page("", cx)))
                .child(
                    ui::icons::icon(glyph::ChevronLeft)
                        .size(crate::ui_tokens::ICON_14)
                        .text_color(theme.text_muted),
                )
                .child("Core plugins"),
        )
        .child(group_title_scoped(theme, plugin.name, Scope::Vault))
        .child(
            gpui::div()
                .py(px(4.0))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(plugin.description),
        );
    if plugin.essential {
        col = col.child(setting_row(
            theme,
            "Enabled",
            "Always on, so Settings, Help and the vault switcher can never lock you out.",
            gpui::div()
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(theme.surface_raised)
                .text_size(crate::ui_tokens::TEXT_CAPTION)
                .text_color(theme.text_muted)
                .child("Always on")
                .into_any_element(),
        ));
    } else {
        col = col.child(setting_row(
            theme,
            "Enabled",
            "Off hides the ribbon button, closes its pane and refuses its commands.",
            toggle_switch(
                theme,
                enabled,
                SharedString::from(format!("core-plugin-{id}-enabled-toggle")),
                cx.listener(move |this, _, _, cx| this.toggle_core_plugin(id, cx)),
            ),
        ));
    }
    if plugin.ribbon.is_some() && !plugin.essential {
        let visible = crate::builtin_plugins::ribbon_visible(&app.settings().plugin_settings, id);
        col = col.child(setting_row(
            theme,
            "Show in ribbon",
            "Keep the plugin on but hide its ribbon button; its commands still work.",
            toggle_switch(
                theme,
                visible,
                SharedString::from(format!("core-plugin-{id}-ribbon-toggle")),
                cx.listener(move |this, _, _, cx| this.toggle_plugin_ribbon(id, cx)),
            ),
        ));
    }
    for setting in plugin.settings {
        let key = setting.key;
        col = col.child(setting_row(
            theme,
            setting.title,
            setting.description,
            toggle_switch(
                theme,
                app.plugin_setting(id, setting.binding),
                SharedString::from(format!("core-plugin-{id}-{key}-toggle")),
                cx.listener(move |this, _, _, cx| this.toggle_plugin_setting(id, key, cx)),
            ),
        ));
    }
    // Exact-section deep link: plugins whose settings live in a
    // shared tab embed that section here, so the gear never lands
    // on a tab top (Git used to open General). Plugins with their
    // own tab embed it too; the rest are fully described by the
    // schema rows above.
    match id {
        "git" => col = col.child(git_settings_section(app, theme, cx)),
        "linter" => col = col.child(crate::linter::settings_section(app, theme, cx)),
        "canvas" => col = col.child(canvas_tab(app, theme, cx)),
        "templates" | "daily-notes" | "calendar" => col = col.child(templates_tab(app, theme, cx)),
        "ai" => col = col.child(crate::app::render_ai_settings(app, theme, cx)),
        "drawings" => {
            col = col.child(setting_row(
                theme,
                "Drawings folder",
                "Folder inside the vault where new drawings (Excalidraw-compatible .excalidraw.md files) are created, relative to the vault root. Leave empty to create them at the vault root.",
                gpui::div()
                    .w(px(220.0))
                    .child(app.drawings_field())
                    .into_any_element(),
            ));
        }
        "command-palette" => {
            col =
                col.child(setting_row(
                    theme,
                    "Hotkeys",
                    "Rebind the palette and every other command.",
                    gpui::div()
                        .id("core-plugin-command-palette-tab")
                        .px(px(12.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .bg(theme.surface_raised)
                        .border_1()
                        .border_color(theme.border_faint)
                        .cursor_pointer()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .text_color(theme.text)
                        .hover(|s| s.bg(theme.element_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.jump_to_setting(SettingsTab::Hotkeys, cx)
                        }))
                        .child("Hotkeys")
                        .into_any_element(),
                ));
        }
        _ => {}
    }
    if !plugin.commands.is_empty() {
        col = col.child(group_title(theme, "Commands"));
        for command_id in plugin.commands {
            if let Some(command) = crate::commands::command(command_id) {
                let chord = crate::commands::effective_chord(command, app.hotkey_overrides())
                    .map(|chord| chord.display())
                    .unwrap_or_default();
                col = col.child(info_row(theme, command.title, command.description, &chord));
            }
        }
    }
    col.into_any_element()
}

// ---- Settings search registry -----------------------------------------------
//
// One entry per real row, so search can find every setting by the
// words a user would type. The tests below pin the invariants:
// every tab is represented, titles are unique per tab, and every
// core plugin is findable. Adding a row without an entry is the
// failure this registry exists to prevent — add both together.

pub struct SettingEntry {
    pub tab: SettingsTab,
    pub group: &'static str,
    pub title: &'static str,
    pub keywords: &'static str,
    /// Built-in plugin whose settings page this entry opens.
    pub plugin: Option<&'static str>,
}

const fn entry(
    tab: SettingsTab,
    group: &'static str,
    title: &'static str,
    keywords: &'static str,
) -> SettingEntry {
    SettingEntry {
        tab,
        group,
        title,
        keywords,
        plugin: None,
    }
}

pub const SEARCH_ENTRIES: &[SettingEntry] = &[
    // AI
    entry(
        SettingsTab::Ai,
        "AI chat",
        "Enable AI chat",
        "ai chat llm enable byo key",
    ),
    entry(
        SettingsTab::Ai,
        "AI chat",
        "Endpoint",
        "ai endpoint openai ollama url base",
    ),
    entry(SettingsTab::Ai, "AI chat", "Model", "ai model gpt llama"),
    entry(
        SettingsTab::Ai,
        "AI chat",
        "API key",
        "ai api key keychain secret token",
    ),
    entry(
        SettingsTab::Ai,
        "Semantic search",
        "Semantic search",
        "semantic search embeddings related offline local",
    ),
    // General
    entry(
        SettingsTab::General,
        "Language",
        "Language",
        "language locale i18n translation english bengali bangla spanish german interface",
    ),
    entry(SettingsTab::General, "Vault", "Vault name", "vault"),
    entry(
        SettingsTab::General,
        "Vault",
        "Vault path",
        "vault folder location",
    ),
    entry(
        SettingsTab::General,
        "Vault",
        "Per-vault settings",
        "config .mindvault state scope",
    ),
    entry(
        SettingsTab::General,
        "Recent vaults",
        "Recent vaults",
        "switch vault open",
    ),
    entry(
        SettingsTab::General,
        "Recent vaults",
        "Open another vault",
        "switch vault add",
    ),
    entry(
        SettingsTab::General,
        "MCP server",
        "Enable MCP server for this vault",
        "mcp agent claude",
    ),
    entry(
        SettingsTab::General,
        "MCP server",
        "Allow MCP clients to write",
        "mcp agent write",
    ),
    entry(
        SettingsTab::General,
        "Search",
        "Show search context",
        "search snippet",
    ),
    entry(
        SettingsTab::General,
        "Search",
        "Sort search results by title",
        "search sort",
    ),
    entry(
        SettingsTab::General,
        "Local AI",
        "Related notes (on-device)",
        "ai embeddings related semantic offline local",
    ),
    entry(
        SettingsTab::General,
        "File explorer",
        "Explorer mode",
        "explorer mode tree navigator presentation layout",
    ),
    entry(
        SettingsTab::General,
        "File explorer",
        "Sort order",
        "explorer sort manual",
    ),
    entry(
        SettingsTab::General,
        "File explorer",
        "Auto-reveal active file",
        "explorer reveal",
    ),
    entry(SettingsTab::General, "Saving", "Autosave", "save automatic"),
    entry(
        SettingsTab::General,
        "Print & export",
        "Embed images in HTML export",
        "export html images",
    ),
    entry(
        SettingsTab::General,
        "Print & export",
        "Include note title in exports",
        "export title",
    ),
    entry(
        SettingsTab::General,
        "Print & export",
        "Open exported site",
        "export site browser",
    ),
    entry(
        SettingsTab::General,
        "Developer",
        "Developer mode",
        "fps cpu gpu memory stats perf developer overlay",
    ),
    entry(
        SettingsTab::General,
        "Advanced",
        "Notify when startup is slow",
        "startup slow performance launch",
    ),
    entry(
        SettingsTab::General,
        "Advanced",
        "Check for updates automatically",
        "update upgrade version release download",
    ),
    entry(
        SettingsTab::General,
        "Git integration",
        "Enable Git integration",
        "git",
    ),
    entry(
        SettingsTab::General,
        "Git integration",
        "Git auto-commit (this vault)",
        "git commit automatic",
    ),
    entry(
        SettingsTab::General,
        "Git integration",
        "Auto-commit interval",
        "git commit minutes",
    ),
    // Appearance
    entry(
        SettingsTab::Appearance,
        "Color scheme",
        "Base color scheme",
        "dark light mode",
    ),
    entry(
        SettingsTab::Appearance,
        "Glass opacity",
        "Glass intensity",
        "glass translucent opacity blur",
    ),
    entry(
        SettingsTab::Appearance,
        "Platform",
        "Use system accent colour",
        "accent system os kde gnome macos windows colour color",
    ),
    entry(
        SettingsTab::Appearance,
        "Platform",
        "Custom app icon",
        "icon app launcher taskbar desktop native menu translucent",
    ),
    entry(
        SettingsTab::Appearance,
        "Platform",
        "Settings in its own window",
        "settings window pop out separate dialog modal",
    ),
    entry(
        SettingsTab::Appearance,
        "Platform",
        "Window frame style",
        "window frame native decorations titlebar chrome border",
    ),
    entry(
        SettingsTab::Appearance,
        "Corners",
        "Corner curve",
        "corner curve g0 g1 g2 g3 squircle roundness radius",
    ),
    entry(
        SettingsTab::Appearance,
        "User themes",
        "User themes",
        "theme file install browser json",
    ),
    entry(
        SettingsTab::Appearance,
        "CSS snippets",
        "CSS snippets",
        "css snippet style override",
    ),
    entry(SettingsTab::Appearance, "Themes", "Themes", "theme family"),
    entry(
        SettingsTab::Appearance,
        "Fonts",
        "Editor font",
        "font family size source",
    ),
    entry(
        SettingsTab::Appearance,
        "Fonts",
        "Reading font",
        "font family size live preview",
    ),
    entry(
        SettingsTab::Appearance,
        "Fonts",
        "Monospace font",
        "font mono code",
    ),
    entry(
        SettingsTab::Appearance,
        "Fonts",
        "Zoom",
        "zoom font size ctrl icon",
    ),
    entry(
        SettingsTab::Appearance,
        "Fonts",
        "Icon size",
        "icon size scale glyph ribbon toolbar bigger smaller",
    ),
    entry(
        SettingsTab::Appearance,
        "Custom theme",
        "Custom theme",
        "accent colour color tint radius",
    ),
    entry(
        SettingsTab::Appearance,
        "Custom theme",
        "Accent hue",
        "accent colour color",
    ),
    entry(
        SettingsTab::Appearance,
        "Custom theme",
        "Accent strength",
        "accent saturation",
    ),
    entry(
        SettingsTab::Appearance,
        "Custom theme",
        "Corner radius",
        "radius rounded corners",
    ),
    entry(
        SettingsTab::Appearance,
        "Interface",
        "Show ribbon",
        "ribbon sidebar icons",
    ),
    entry(
        SettingsTab::Appearance,
        "Interface",
        "Show breadcrumb bar",
        "breadcrumb title bar header note path view header back forward",
    ),
    // Editor
    entry(
        SettingsTab::Editor,
        "Editor",
        "Default view for new tabs",
        "reading editing view default",
    ),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Default editing mode",
        "live preview source default",
    ),
    entry(
        SettingsTab::Editor,
        "Display",
        "Inline title",
        "title filename heading",
    ),
    entry(
        SettingsTab::Editor,
        "Display",
        "Properties in document",
        "frontmatter properties yaml",
    ),
    entry(
        SettingsTab::Editor,
        "Display",
        "Show editing mode in status bar",
        "status bar mode",
    ),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Readable line length",
        "line width readable",
    ),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Typewriter / focus mode",
        "focus typewriter caret",
    ),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Show line numbers",
        "line numbers gutter",
    ),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Render math",
        "math latex tex",
    ),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Indent using tabs",
        "indent tabs spaces",
    ),
    entry(SettingsTab::Editor, "Editor", "Tab size", "indent width"),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Auto pair brackets and markdown syntax",
        "auto pair brackets quotes",
    ),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Strict line breaks",
        "line breaks markdown",
    ),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Fold heading",
        "fold collapse heading",
    ),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Fold indent",
        "fold collapse list",
    ),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Show indentation guides",
        "indent guides lines",
    ),
    entry(
        SettingsTab::Editor,
        "Editor",
        "Vim key bindings",
        "vim modal",
    ),
    entry(
        SettingsTab::Editor,
        "Links",
        "Page preview",
        "hover preview wikilink",
    ),
    entry(
        SettingsTab::Editor,
        "Links",
        "Require Ctrl for page preview",
        "hover ctrl preview",
    ),
    entry(
        SettingsTab::Editor,
        "Links",
        "Page preview delay",
        "hover delay preview",
    ),
    entry(
        SettingsTab::Editor,
        "Links",
        "Ctrl+click opens web viewer",
        "web link browser",
    ),
    entry(
        SettingsTab::Editor,
        "Links",
        "Fetch link previews",
        "link preview card favicon",
    ),
    entry(
        SettingsTab::Editor,
        "Links",
        "Backlinks in document",
        "backlinks footer mentions",
    ),
    entry(
        SettingsTab::Editor,
        "Writing",
        "Word count goal",
        "words goal",
    ),
    entry(
        SettingsTab::Editor,
        "Writing",
        "Date format",
        "insert date format",
    ),
    entry(
        SettingsTab::Editor,
        "Writing",
        "Time format",
        "insert time format",
    ),
    entry(
        SettingsTab::Editor,
        "Writing",
        "Date and time format",
        "insert datetime format",
    ),
    entry(
        SettingsTab::Editor,
        "Writing",
        "Emoji picker",
        "emoji shortcode",
    ),
    entry(
        SettingsTab::Editor,
        "Spellcheck",
        "Spellcheck",
        "spelling underline",
    ),
    entry(
        SettingsTab::Editor,
        "Spellcheck",
        "Dictionary",
        "spellcheck language dictionary",
    ),
    // Files & links
    entry(
        SettingsTab::FilesLinks,
        "New files",
        "Default file to open",
        "startup open last tab",
    ),
    entry(
        SettingsTab::FilesLinks,
        "New files",
        "Always focus new tabs",
        "focus tab background",
    ),
    entry(
        SettingsTab::FilesLinks,
        "New files",
        "Default location for new notes",
        "new note folder location",
    ),
    entry(
        SettingsTab::FilesLinks,
        "New files",
        "New notes folder",
        "new note folder",
    ),
    entry(
        SettingsTab::FilesLinks,
        "New files",
        "Attachments folder",
        "attachments images paste folder",
    ),
    entry(
        SettingsTab::FilesLinks,
        "New files",
        "Drawings folder",
        "excalidraw drawings folder",
    ),
    entry(
        SettingsTab::FilesLinks,
        "Links",
        "Use [[Wikilinks]]",
        "wikilink markdown link format",
    ),
    entry(
        SettingsTab::FilesLinks,
        "Links",
        "New link format",
        "link path shortest relative absolute",
    ),
    entry(
        SettingsTab::FilesLinks,
        "Link maintenance",
        "Automatically update internal links",
        "rename move update links",
    ),
    entry(
        SettingsTab::FilesLinks,
        "Link maintenance",
        "Show all file types",
        "unsupported files extensions explorer",
    ),
    entry(
        SettingsTab::FilesLinks,
        "Link maintenance",
        "Excluded files",
        "excluded ignore patterns hide",
    ),
    entry(
        SettingsTab::FilesLinks,
        "Trash",
        "Confirm before deleting",
        "delete confirm trash",
    ),
    entry(
        SettingsTab::FilesLinks,
        "Trash",
        "Delete attachments when deleting",
        "delete attachments trash orphan",
    ),
    entry(
        SettingsTab::FilesLinks,
        "Trash",
        "Deleted files",
        "trash delete system",
    ),
    // Hotkeys
    entry(
        SettingsTab::Hotkeys,
        "Hotkeys",
        "Hotkeys",
        "keyboard shortcut binding chord conflicts",
    ),
    entry(
        SettingsTab::Hotkeys,
        "Hotkeys",
        "Reset all hotkeys",
        "hotkey reset defaults",
    ),
    // Migration
    entry(
        SettingsTab::Migration,
        "Obsidian import",
        "Import Obsidian configuration",
        "obsidian import migrate .obsidian settings hotkeys bookmarks plugins",
    ),
    entry(
        SettingsTab::Migration,
        "Hotkey profiles",
        "Hotkey profiles",
        "hotkey profile switch export import named bindings",
    ),
    entry(
        SettingsTab::Migration,
        "Hotkey profiles",
        "Export hotkey profile",
        "export profile obsidian hotkeys.json",
    ),
    // Templates
    entry(
        SettingsTab::Templates,
        "Templates",
        "Templates folder",
        "templates folder",
    ),
    entry(
        SettingsTab::Templates,
        "Dynamic templates",
        "Allow system commands in templates",
        "templater shell command",
    ),
    entry(
        SettingsTab::Templates,
        "Daily notes",
        "Enable daily notes",
        "daily periodic calendar",
    ),
    entry(
        SettingsTab::Templates,
        "Daily notes",
        "Filename format",
        "daily date format filename",
    ),
    entry(
        SettingsTab::Templates,
        "Weekly notes",
        "Weekly notes",
        "weekly periodic",
    ),
    entry(
        SettingsTab::Templates,
        "Monthly notes",
        "Monthly notes",
        "monthly periodic",
    ),
    entry(
        SettingsTab::Templates,
        "Quarterly notes",
        "Quarterly notes",
        "quarterly periodic",
    ),
    entry(
        SettingsTab::Templates,
        "Yearly notes",
        "Yearly notes",
        "yearly annual periodic",
    ),
    // Canvas
    entry(
        SettingsTab::Canvas,
        "Canvas",
        "Default location for new canvas files",
        "canvas folder location",
    ),
    entry(
        SettingsTab::Canvas,
        "Behaviour",
        "Snap to objects",
        "canvas snap grid",
    ),
    entry(
        SettingsTab::Canvas,
        "Behaviour",
        "Show card names",
        "canvas card names title",
    ),
    entry(
        SettingsTab::Canvas,
        "Behaviour",
        "Zoom threshold for hiding card content",
        "canvas zoom hide content performance",
    ),
    // Linter
    entry(
        SettingsTab::Linter,
        "Linter",
        "Format on save",
        "linter format save",
    ),
    entry(
        SettingsTab::Linter,
        "YAML frontmatter",
        "YAML title",
        "linter yaml title",
    ),
    entry(
        SettingsTab::Linter,
        "Headings",
        "Heading spacing",
        "linter heading",
    ),
    entry(
        SettingsTab::Linter,
        "Spacing",
        "Trailing spaces",
        "linter whitespace",
    ),
    entry(
        SettingsTab::Linter,
        "YAML frontmatter",
        "YAML date",
        "linter yaml date",
    ),
    entry(
        SettingsTab::Linter,
        "YAML frontmatter",
        "YAML tags",
        "linter yaml tags",
    ),
    entry(
        SettingsTab::Linter,
        "Headings",
        "Blank lines around headings",
        "linter heading blank",
    ),
    entry(
        SettingsTab::Linter,
        "Headings",
        "Heading capitalization",
        "linter heading case",
    ),
    entry(
        SettingsTab::Linter,
        "Headings",
        "Capitalization style",
        "linter title sentence case",
    ),
    entry(
        SettingsTab::Linter,
        "Headings",
        "File name and first heading",
        "linter filename heading sync",
    ),
    entry(
        SettingsTab::Linter,
        "Spacing",
        "Blank lines around lists",
        "linter list blank",
    ),
    entry(
        SettingsTab::Linter,
        "Spacing",
        "Blank lines around code blocks",
        "linter code blank",
    ),
    entry(
        SettingsTab::Linter,
        "Spacing",
        "Multiple blank lines",
        "linter blank collapse",
    ),
    entry(
        SettingsTab::Linter,
        "Spacing",
        "Maximum blank lines",
        "linter blank maximum",
    ),
    entry(
        SettingsTab::Linter,
        "Lists and emphasis",
        "Ordered list renumbering",
        "linter ordered renumber",
    ),
    entry(
        SettingsTab::Linter,
        "Lists and emphasis",
        "Emphasis style",
        "linter italic bold",
    ),
    entry(
        SettingsTab::Linter,
        "Lists and emphasis",
        "Emphasis delimiters",
        "linter asterisk underscore",
    ),
    // Plugins
    entry(
        SettingsTab::Plugins,
        "Plugin safety",
        "Safe mode",
        "plugin safe restricted",
    ),
    entry(
        SettingsTab::Plugins,
        "Browse plugins",
        "Registry index URL",
        "plugin registry browse discover download update",
    ),
    entry(
        SettingsTab::Plugins,
        "Install directly",
        "Install from folder or .zip",
        "plugin install zip folder url local",
    ),
    entry(
        SettingsTab::Plugins,
        "Installed plugins",
        "Installed plugins",
        "plugin install enable disable uninstall update permissions",
    ),
    entry(
        SettingsTab::Plugins,
        "Secrets (OS keychain)",
        "Secrets (OS keychain)",
        "secrets api keys keychain",
    ),
    // About
    entry(SettingsTab::About, "App", "Version", "version about update"),
    entry(
        SettingsTab::About,
        "Updates",
        "Check for updates",
        "update upgrade version release download changelog whats new",
    ),
    entry(
        SettingsTab::About,
        "Updates",
        "Changelog",
        "changelog release notes whats new version history",
    ),
    entry(
        SettingsTab::About,
        "App",
        "Config locations",
        "config path state.json",
    ),
    entry(
        SettingsTab::About,
        "Data safety",
        "Data safety guarantees",
        "data safety atomic save snapshot recovery trash conflict frontmatter backup guarantees",
    ),
    entry(
        SettingsTab::About,
        "Data safety",
        "Snapshot status",
        "snapshot status recovery file history versions",
    ),
    entry(
        SettingsTab::About,
        "Diagnostics",
        "Log file",
        "log diagnostics error tracing folder",
    ),
    entry(
        SettingsTab::About,
        "Diagnostics",
        "Copy diagnostics",
        "diagnostics bug report copy support",
    ),
    entry(
        SettingsTab::General,
        "Advanced",
        "Crash reporting (local only)",
        "crash panic report diagnostics log opt-in",
    ),
];

/// Settings matching `query`: every whitespace-separated word must
/// appear in the title, group, tab name or keywords. Core plugins
/// are searchable by name too. Empty query matches nothing (the
/// caller shows the tab instead).
pub fn search_entries(query: &str) -> Vec<&'static SettingEntry> {
    let words: Vec<String> = query
        .split_whitespace()
        .map(|word| word.to_lowercase())
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let matches = |haystack: &str| {
        let haystack = haystack.to_lowercase();
        words.iter().all(|word| haystack.contains(word.as_str()))
    };
    let mut results: Vec<&'static SettingEntry> = SEARCH_ENTRIES
        .iter()
        .filter(|entry| {
            matches(&format!(
                "{} {} {} {}",
                entry.title,
                entry.group,
                entry.tab.name(),
                entry.keywords
            ))
        })
        .collect();
    // Core plugins surface as their own entries, built once.
    for entry in core_plugin_entries() {
        if matches(&format!(
            "{} {} {} {}",
            entry.title,
            entry.group,
            entry.tab.name(),
            entry.keywords
        )) {
            results.push(entry);
        }
    }
    results.sort_by_key(|entry| (entry.tab.id(), entry.title));
    results
}

fn core_plugin_entries() -> &'static [SettingEntry] {
    use std::sync::OnceLock;
    static ENTRIES: OnceLock<Vec<SettingEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let mut entries = Vec::new();
        for plugin in CORE_PLUGINS {
            entries.push(SettingEntry {
                tab: SettingsTab::CorePlugins,
                group: "Core plugins",
                // Names are &'static str in the registry; leak the
                // formatted title once, like theme family names do.
                title: Box::leak(format!("{} (core plugin)", plugin.name).into_boxed_str()),
                keywords: Box::leak(
                    format!(
                        "{} {} plugin ribbon toggle enable disable",
                        plugin.id, plugin.description
                    )
                    .into_boxed_str(),
                ),
                plugin: Some(plugin.id),
            });
            for setting in plugin.settings {
                entries.push(SettingEntry {
                    tab: SettingsTab::CorePlugins,
                    group: plugin.name,
                    title: setting.title,
                    keywords: Box::leak(
                        format!("{} {} {}", plugin.name, plugin.id, setting.description)
                            .into_boxed_str(),
                    ),
                    plugin: Some(plugin.id),
                });
            }
        }
        entries
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_tab_has_search_entries_and_titles_are_unique_per_tab() {
        let mut seen = HashSet::new();
        for entry in SEARCH_ENTRIES {
            assert!(
                seen.insert((entry.tab.id(), entry.title)),
                "duplicate search entry {} / {}",
                entry.tab.id(),
                entry.title
            );
            assert!(
                !entry.keywords.is_empty(),
                "{} has no keywords",
                entry.title
            );
        }
        for tab in SettingsTab::ALL {
            assert!(
                SEARCH_ENTRIES.iter().any(|entry| entry.tab == tab)
                    || tab == SettingsTab::CorePlugins,
                "{} has no search entries",
                tab.name()
            );
        }
    }

    #[test]
    fn search_finds_rows_across_tabs() {
        let delete = search_entries("delete attachments");
        assert!(
            delete
                .iter()
                .any(|entry| entry.title == "Delete attachments when deleting"),
            "delete-attachments row must be findable"
        );
        let font = search_entries("font");
        assert!(font.len() >= 3, "font rows: {}", font.len());
        assert!(search_entries("").is_empty());
        assert!(search_entries("zzz-no-such-setting").is_empty());
        let graph = search_entries("graph view");
        let stats = search_entries("vault statistics");
        assert!(
            stats
                .iter()
                .any(|entry| entry.plugin == Some("vault-statistics")),
            "ribbon plugins are searchable to their page"
        );
        assert!(
            graph
                .iter()
                .any(|entry| entry.tab == SettingsTab::CorePlugins),
            "core plugins are searchable"
        );
    }

    #[test]
    fn core_plugin_commands_exist_and_belong_to_one_plugin() {
        let mut seen = HashSet::new();
        for plugin in CORE_PLUGINS {
            for command in plugin.commands {
                assert!(
                    crate::commands::COMMANDS
                        .iter()
                        .any(|registered| registered.id == *command),
                    "{} names unknown command {command}",
                    plugin.id
                );
                assert!(seen.insert(*command), "{command} in two core plugins");
                assert_eq!(
                    core_plugin_for_command(command).map(|p| p.id),
                    Some(plugin.id)
                );
            }
        }
        let mut ids = HashSet::new();
        for plugin in CORE_PLUGINS {
            assert!(ids.insert(plugin.id), "duplicate core plugin {}", plugin.id);
        }
    }

    #[test]
    fn choice_ids_round_trip_and_unknown_falls_back() {
        assert_eq!(
            DeleteAttachments::from_id("always"),
            DeleteAttachments::Always
        );
        assert_eq!(DeleteAttachments::from_id("bogus"), DeleteAttachments::Ask);
        assert_eq!(LinkPathStyle::from_id("relative"), LinkPathStyle::Relative);
        for tab in SettingsTab::ALL {
            assert_eq!(SettingsTab::from_id(tab.id()), Some(tab));
        }
        // Every tab is in exactly one nav group.
        let grouped: Vec<SettingsTab> = SettingsTab::GROUPS
            .iter()
            .flat_map(|(_, tabs)| tabs.iter().copied())
            .collect();
        assert_eq!(grouped.len(), SettingsTab::ALL.len());
        for tab in SettingsTab::ALL {
            assert!(grouped.contains(&tab), "{} missing from nav", tab.name());
        }
    }
}
