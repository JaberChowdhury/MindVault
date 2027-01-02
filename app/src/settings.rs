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
    Updates,
    Sync,
    About,
}

impl SettingsTab {
    pub const ALL: [Self; 15] = [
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
        Self::Updates,
        Self::Sync,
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
                Self::Updates,
                Self::Sync,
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
            Self::Updates => "updates",
            Self::Sync => "sync",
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
            Self::Updates => "Updates",
            Self::Sync => "Sync",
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
            Self::Updates => glyph::RefreshCw,
            Self::Sync => glyph::ArrowRightLeft,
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
            Self::CorePlugins => "Turn built-in tools on or off. Disabled tools disappear cleanly.",
            Self::Templates => "Templates folder and periodic (daily/weekly/…) notes.",
            Self::Canvas => "Canvas behaviour: snapping, card names and where new canvases go.",
            Self::Linter => "Format-on-save and per-rule formatting for this vault.",
            Self::Ai => {
                "Search by meaning, entirely on your device. AI chat is optional and off until you enable it."
            }
            Self::Plugins => "Sandboxed JavaScript plugins for this vault, capability-gated.",
            Self::Updates => "Version, update source, automatic checks and release notes.",
            Self::Sync => {
                "Sync with your other devices over your own Wi-Fi. Direct, encrypted, no account."
            }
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
                Self::Updates => "settings.tab.updates",
                Self::Sync => "settings.tab.sync",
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
                Self::Updates => "settings.tab.updates.desc",
                Self::Sync => "settings.tab.sync.desc",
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
    UpdateSource,
    (GitHub, "github", "GitHub (default)"),
    (Custom, "custom", "Custom URL"),
);

/// Background update-check frequency (Settings -> Updates).
/// Manual order so the 6-hour default is not first in the chips.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UpdateFrequency {
    Hourly,
    #[default]
    Every6Hours,
    Daily,
    Weekly,
}

impl UpdateFrequency {
    pub fn interval(self) -> std::time::Duration {
        match self {
            Self::Hourly => std::time::Duration::from_secs(60 * 60),
            Self::Every6Hours => crate::update::CHECK_INTERVAL,
            Self::Daily => std::time::Duration::from_secs(24 * 60 * 60),
            Self::Weekly => std::time::Duration::from_secs(7 * 24 * 60 * 60),
        }
    }
}

impl Choice for UpdateFrequency {
    const ALL: &'static [Self] = &[Self::Hourly, Self::Every6Hours, Self::Daily, Self::Weekly];
    fn id(self) -> &'static str {
        match self {
            Self::Hourly => "hourly",
            Self::Every6Hours => "6h",
            Self::Daily => "daily",
            Self::Weekly => "weekly",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Hourly => "Every hour",
            Self::Every6Hours => "Every 6 hours",
            Self::Daily => "Daily",
            Self::Weekly => "Weekly",
        }
    }
    fn from_id(id: &str) -> Self {
        Self::ALL
            .iter()
            .copied()
            .find(|choice| choice.id() == id)
            .unwrap_or_default()
    }
}

choice_enum!(
    DefaultView,
    (Editing, "editing", "Editing view"),
    (Reading, "reading", "Reading view"),
);
/// The editing face new tabs open in (and leaving reading
/// returns to). Hand-written rather than `choice_enum!` because
/// of the legacy id: before the block/live split the blocks face
/// was persisted as `live-preview`, so that stored id must keep
/// meaning the block editor, while true Live preview persists
/// under the new id `live` (see `reading.rs` module docs). An
/// Obsidian import writes `live` for Obsidian's Live Preview.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DefaultEditingMode {
    #[default]
    Blocks,
    LivePreview,
    Source,
}
impl Choice for DefaultEditingMode {
    const ALL: &'static [Self] = &[Self::Blocks, Self::LivePreview, Self::Source];
    fn id(self) -> &'static str {
        match self {
            Self::Blocks => "blocks",
            Self::LivePreview => "live",
            Self::Source => "source",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Blocks => "Block editor",
            Self::LivePreview => "Live preview",
            Self::Source => "Source mode",
        }
    }
    fn from_id(id: &str) -> Self {
        match id {
            // Legacy: `live-preview` in a pre-split state file
            // named the blocks face, not true Live preview.
            "live-preview" => Self::Blocks,
            _ => Self::ALL
                .iter()
                .copied()
                .find(|choice| choice.id() == id)
                .unwrap_or(Self::Blocks),
        }
    }
}
choice_enum!(
    EditorAlignment,
    (Left, "left", "Left"),
    (Centered, "centered", "Centered"),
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
    /// LAN sync for the open vault (per-vault, off by default;
    /// see `lan_sync.rs` / Settings → Sync). Enabling serves this
    /// vault to paired devices on the local network only.
    pub lan_sync_enabled: bool,
    /// Name this device shows to sync peers (global; defaults to
    /// the hostname, see `lan_sync::default_device_name`).
    pub lan_device_name: String,
    pub mcp_enabled: bool,
    /// MCP write capability for the open vault; only takes effect
    /// while `mcp_enabled` is on.
    pub mcp_allow_write: bool,
    /// MCP destructive tier (delete/rename/git commit) for the open vault.
    pub mcp_allow_destructive: bool,
    /// MCP admin tier (settings write, command execution, update check).
    pub mcp_allow_admin: bool,
    /// SHA-256 of the optional MCP access token (plaintext shown once
    /// on generate, never stored).
    pub mcp_token_hash: Option<String>,
    /// Transient: freshly generated token to display once in Settings.
    pub mcp_token_shown: Option<String>,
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
    /// Ghost-text suggestions (built-in plugin `suggestions`;
    /// global, write-through; see `suggest.rs`). The on/off
    /// switch is the plugin itself; these are its tweaks.
    pub suggest_min_chars: u8,
    /// Ghost opacity percent of the muted text token.
    pub suggest_opacity: u8,
    pub suggest_source_vault: bool,
    pub suggest_source_dictionary: bool,
    pub suggest_source_next_word: bool,
    pub suggest_source_spell: bool,
    /// Typewriter/focus mode (global, write-through; off by
    /// default). Applied to every open editor on toggle.
    pub focus_mode: bool,
    /// Editor column alignment (global, write-through; Left by
    /// default, MD 2026-12-23).
    pub editor_alignment: EditorAlignment,
    /// Line numbers (global, write-through; off by default).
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
    /// Update feed source (Settings -> Updates, global).
    pub update_source: UpdateSource,
    /// Custom feed URL, used when `update_source` is Custom.
    /// Validated https-only before any check uses it.
    pub update_custom_url: String,
    /// Background check frequency (Settings -> Updates, global).
    pub update_frequency: UpdateFrequency,
    /// Last completed check, unix seconds (0 = never), and its
    /// one-line result. Persisted so Updates can report honestly
    /// across restarts.
    pub update_last_checked: i64,
    pub update_last_result: String,
    /// ETag + cached body of the last feed fetch (revalidation).
    pub update_etag: String,
    pub update_cached_feed: String,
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
    /// Settings disclosure groups expanded by id (session only,
    /// never persisted): advanced/text-heavy blocks start folded.
    pub disclosures_open: std::collections::BTreeSet<String>,
    /// Row a settings-search jump landed on (tab + title),
    /// highlighted briefly so the eye finds it. Session only.
    pub highlight: Option<(SettingsTab, String)>,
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
            lan_sync_enabled: false,
            lan_device_name: crate::lan_sync::default_device_name(),
            mcp_enabled: false,
            mcp_allow_write: false,
            mcp_allow_destructive: false,
            mcp_allow_admin: false,
            mcp_token_hash: None,
            mcp_token_shown: None,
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
            suggest_min_chars: 3,
            suggest_opacity: 45,
            suggest_source_vault: true,
            suggest_source_dictionary: true,
            suggest_source_next_word: true,
            suggest_source_spell: true,
            focus_mode: false,
            editor_alignment: EditorAlignment::default(),
            line_numbers: false,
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
            update_source: UpdateSource::GitHub,
            update_custom_url: String::new(),
            update_frequency: UpdateFrequency::default(),
            update_last_checked: 0,
            update_last_result: String::new(),
            update_etag: String::new(),
            update_cached_feed: String::new(),
            ai: crate::ai::AiSettings::default(),
            crash_reporting: false,
            locale: Locale::System,
            show_changelog: false,
            disclosures_open: std::collections::BTreeSet::new(),
            highlight: None,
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
        false => 1080.0_f32.min((f32::from(viewport.width) - 32.0).max(320.0)),
    };
    // Narrow windows: the nav collapses to an icon rail so the
    // content keeps a usable measure instead of being crushed
    // beside a fixed 240px nav.
    let narrow = card_w < 900.0;
    let query = app.settings_search_query(cx);
    let searching = !query.trim().is_empty();

    let mut nav = stack::column()
        .flex_none()
        .w(px(if narrow { 64.0 } else { 264.0 }))
        .h_full()
        .bg(theme.sidebar_bg())
        .border_r_1()
        .border_color(theme.border_faint)
        .p(px(if narrow { 8.0 } else { 16.0 }))
        .gap(px(theme::layout::space_10()));
    if !narrow {
        nav = nav.child(app.settings_search_field());
    }
    let nav_scroll = {
        let mut col = stack::column().gap(px(theme::layout::space_2()));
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

    set_row_anchor(
        app.settings()
            .highlight
            .as_ref()
            .filter(|(tab, _)| *tab == active && !searching)
            .map(|(_, title)| title.clone()),
        app.settings_scroll_handle(),
        app.settings_anchor_pending(),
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
                .px(px(theme::layout::space_16()))
                .pt(px(theme::layout::space_14()))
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
                .track_scroll(&app.settings_scroll_handle())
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
        .gap(px(theme::layout::space_4()))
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
        .gap(px(theme::layout::space_0()))
        .items_stretch()
        .child(nav)
        .child(content);

    if in_window {
        // Fill the window: the frame (Bezel `ui::window::frame`
        // in the settings window's root) owns corners/border.
        return stack::column()
            .size_full()
            .gap(px(theme::layout::space_0()))
            .bg(theme.modal_bg())
            .text_color(theme.text)
            .key_context(crate::app::SETTINGS_CONTEXT)
            .child(topbar)
            .child(body)
            .into_any_element();
    }

    // Cap the card to the window: a fixed card clipped its close
    // affordances and content in small windows (scenario audit).
    // 1080x760 gives the grouped cards room to breathe (HIG pass).
    let card = modal::card(theme)
        .w(px(card_w))
        .max_w(px(theme::layout::WIDTH_1080))
        .h(px(
            760.0_f32.min((f32::from(viewport.height) - 32.0).max(320.0))
        ))
        .max_h(px(theme::layout::HEIGHT_760))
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
    let mut col = stack::column().w_full().gap(px(theme::layout::space_0()));
    if results.is_empty() {
        col = col.child(
            gpui::div()
                .pt(px(theme::layout::space_28()))
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(theme.text_muted)
                .child(format!(
                    "No settings match \u{201c}{}\u{201d}. Try a shorter word, like \u{201c}font\u{201d} or \u{201c}delete\u{201d}.",
                    query.trim()
                )),
        );
        return centred_content(col.into_any_element());
    }
    // One grouped card per tab, rows separated by inset hairlines —
    // the same shape as the tab bodies the results jump to.
    let mut index = 0;
    while index < results.len() {
        let tab = results[index].tab;
        let mut rows: Vec<AnyElement> = Vec::new();
        while index < results.len() && results[index].tab == tab {
            let entry = results[index];
            let hover = theme.element_hover;
            rows.push(
                stack::row()
                    .id(SharedString::from(format!(
                        "settings-search-{}-{}",
                        tab.id(),
                        entry.title
                    )))
                    .w_full()
                    .min_h(px(theme::layout::HEIGHT_52))
                    .items_center()
                    .gap(px(theme::layout::space_12()))
                    .py(px(theme::layout::space_10()))
                    .px(px(theme::layout::space_16()))
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| match entry.plugin {
                        Some(id) => this.open_core_plugin_page(id, cx),
                        None => this.jump_to_setting_row(tab, entry.title, cx),
                    }))
                    .child(
                        ui::icons::icon(tab.icon())
                            .size(crate::ui_tokens::icon_15())
                            .text_color(theme.text_muted),
                    )
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(theme::layout::space_2()))
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                                    .font_weight(gpui::FontWeight::MEDIUM)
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
                    )
                    .into_any_element(),
            );
            index += 1;
        }
        col = col.child(group_section(theme, tab.name(), None, None, rows));
    }
    centred_content(col.into_any_element())
}

fn search_header(theme: &Theme, query: &str, locale: Locale) -> AnyElement {
    settings_header(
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
}

/// Tab title + one-line description, aligned with the centred
/// content measure below it (the shared modal header is full-width,
/// which would leave the title stranded left of the cards).
fn settings_header(theme: &Theme, title: &str, description: &str) -> AnyElement {
    stack::column()
        .flex_none()
        .w_full()
        .items_center()
        .px(px(theme::layout::space_36()))
        .pt(px(theme::layout::space_30()))
        .child(
            stack::column()
                .w_full()
                .max_w(px(CONTENT_MAX_W))
                .gap(px(theme::layout::space_5()))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_TITLE_XL)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(title.to_string()),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .text_color(theme.text_muted)
                        .child(description.to_string()),
                ),
        )
        .into_any_element()
}

/// The readable measure every tab body sits in: cards never stretch
/// the full pane, so labels and controls stay within one glance.
const CONTENT_MAX_W: f32 = 680.0;

fn centred_content(body: AnyElement) -> AnyElement {
    stack::column()
        .w_full()
        .items_center()
        .px(px(theme::layout::space_36()))
        .pb(px(theme::layout::space_48()))
        .child(gpui::div().w_full().max_w(px(CONTENT_MAX_W)).child(body))
        .into_any_element()
}

fn section_label(theme: &Theme, label: &str) -> AnyElement {
    gpui::div()
        .px(px(theme::layout::space_10()))
        .pt(px(theme::layout::space_18()))
        .pb(px(theme::layout::space_6()))
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(label.to_string())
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
        .gap(px(theme::layout::space_10()))
        .h(px(theme::layout::HEIGHT_36))
        .px(px(theme::layout::space_10()))
        .rounded(px(theme::layout::RADIUS_9))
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
                .size(crate::ui_tokens::icon_15())
                .text_color(icon_color),
        );
    if !narrow {
        item = item.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .font_weight(if active {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::NORMAL
                })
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
    settings_header(
        theme,
        &tab.name_localized(locale),
        &tab.description_localized(locale),
    )
}

fn content_body(
    app: &NotesApp,
    theme: &Theme,
    tab: SettingsTab,
    window: &mut Window,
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
        SettingsTab::Updates => updates_tab(app, theme, window, cx),
        SettingsTab::Sync => crate::app::render_sync_settings(app, theme, cx),
        SettingsTab::About => about_tab(app, theme, window, cx),
    };
    centred_content(body)
}

fn appearance_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use ui::widgets::{Controls as _, SliderDrag, slider_fraction};

    let mut col = stack::column().gap(px(theme::layout::space_0()));

    col = col
        .child(group_section(
            theme,
            "Accessibility",
            None,
            None,
            [
                setting_row(
                    theme,
                    "Reduce motion",
                    "Animations snap to their end state, hover fades and the caret blink hold still.",
                    toggle_switch(
                        theme,
                        app.settings().reduce_motion,
                        "reduce-motion-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_reduce_motion(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Shortcut hints while holding Ctrl",
                    "Hold Ctrl (Cmd on macOS) alone for a moment to see shortcut hints. Any key or Esc dismisses them.",
                    toggle_switch(
                        theme,
                        app.settings().whichkey_hints,
                        "whichkey-hints-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_whichkey_hints(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Wrap long lines in diffs",
                    "Version history and Git diffs soft-wrap long lines instead of cutting them off.",
                    toggle_switch(
                        theme,
                        app.settings().diff_wrap,
                        "diff-wrap-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_diff_wrap(cx)),
                    ),
                ),
            ],
        ));
    col = col.child(group_section(
        theme,
        "Color scheme",
        Some(Scope::Global),
        None,
        [setting_row(
            theme,
            "Base color scheme",
            "Choose how the app follows light or dark appearance.",
            mode_control(theme, cx),
        )],
    ));

    // User theme files + snippets sit with the other theme
    // choices, before the glass slider that modifies them.
    col = col.child(user_themes_section(app, theme, cx));
    col = col.child(snippets_section(app, theme, cx));

    // Glass opacity slider
    let selected_is_glass = themes::find_def(app.theme_name()).is_some_and(|def| def.glass);
    let opacity = app.settings().glass_opacity as f32 / 100.0;
    let slider_id: gpui::ElementId = "glass-opacity-slider".into();
    let mut slider = theme
        .slider(opacity)
        .id(slider_id.clone())
        .w(px(theme::layout::WIDTH_220));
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
        .gap(px(theme::layout::space_12()))
        .child(slider)
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(format!("{}%", app.settings().glass_opacity)),
        );

    col = col
        .child(group_section(
            theme,
            "Glass opacity",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Glass intensity",
                    if selected_is_glass {
                        "0 = solid, 100 = most transparent. The editor stays more opaque than the sidebar so text keeps its contrast."
                    } else {
                        "Select a Glass theme to enable this slider."
                    },
                    slider_row.into_any_element(),
                ),
            ],
        ));

    col = col.child(group_section(
        theme,
        "Corners",
        Some(Scope::Global),
        None,
        [setting_row(
            theme,
            "Corner curve",
            "How rounded buttons, cards and menus look. Applies immediately.",
            corner_curve_control(app, theme, cx),
        )],
    ));

    // System accent + custom icon (Wave 14 platform chrome).
    let detected_accent = crate::platform::system_accent();
    col = col
        .child(group_section(
            theme,
            "Platform",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Use system accent colour",
                    &match &detected_accent {
                        Some(hex) => format!("Follow the OS accent colour ({hex}) instead of the theme accent."),
                        None => "Follow the OS accent colour instead of the theme accent. None detected on this desktop right now.".to_string(),
                    },
                    toggle_switch(
                        theme,
                        app.settings().use_system_accent,
                        "system-accent-toggle",
                        cx.listener(|this, _, window, cx| this.toggle_system_accent(window, cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Custom app icon",
                    &if app.settings().custom_icon.is_empty() {
                        "Use your own app icon image.".to_string()
                    } else {
                        format!("Current: {}. Linux desktop-entry override; restart may be needed.", app.settings().custom_icon)
                    },
                    stack::row()
                        .items_center()
                        .gap(px(theme::layout::space_8()))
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
                ),
                setting_row(
                    theme,
                    "Settings in its own window",
                    "Open Settings as a separate window you can move and resize, instead of a dialog over the vault.",
                    toggle_switch(
                        theme,
                        app.settings().settings_in_window,
                        "settings-in-window-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_settings_in_window(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Window frame style",
                    "Choose MindVault's own window frame or your system's. Applies to new windows.",
                    choice_control(
                        theme,
                        "window-frame-style",
                        app.settings().window_frame,
                        cx,
                        |this, choice, cx| this.set_window_frame_style(choice, cx),
                    ),
                ),
            ],
        ));

    col = col.child(group_header(
        theme,
        "Themes",
        Some(Scope::Global),
        Some("MindVault Default, Coral and more — each in normal and glass variants."),
    ));

    // 2-column grid: normal | glass
    let mut grid = gpui::div()
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_10()));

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
        let mut row = gpui::div()
            .flex()
            .gap(px(theme::layout::space_8()))
            .w_full();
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
        .child(group_section(
            theme,
            "Interface",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Show ribbon",
                    "The icon rail at the far left. Turning it off keeps every command reachable from the palette and hotkeys.",
                    toggle_switch(
                        theme,
                        app.settings().show_ribbon,
                        "show-ribbon-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_show_ribbon(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Show breadcrumb bar",
                    "The header above each pane: navigation arrows, location and view controls.",
                    toggle_switch(
                        theme,
                        app.settings().show_tab_title_bar,
                        "show-tab-title-bar-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_show_tab_title_bar(cx)),
                    ),
                ),
            ],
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
    let mut rows: Vec<AnyElement> = Vec::new();
    for slot in FontSlot::ALL {
        rows.push(font_slot_row(app, theme, slot, &fonts, cx));
    }

    // Zoom: the same adjustment Ctrl/Cmd +/-/0 moves, as a stepper.
    let zoom_label = if fonts.zoom.abs() < f32::EPSILON {
        format!("{}% (configured sizes)", fonts.zoom_percent())
    } else {
        format!("{}% ({:+.0}pt)", fonts.zoom_percent(), fonts.zoom)
    };
    rows.push(setting_row(
        theme,
        "Zoom",
        "Document zoom over the sizes above, 25% to 500% in 10% steps. \
         Ctrl/Cmd + and Ctrl/Cmd - step it, Ctrl/Cmd+0 resets it; \
         the level is remembered across restarts.",
        stack::row()
            .items_center()
            .gap(px(theme::layout::space_6()))
            .child(small_button(
                theme,
                SharedString::from("font-zoom-out"),
                "\u{2212}",
                false,
                cx.listener(|this, _, _, cx| this.step_zoom(-1.0, cx)),
            ))
            .child(
                gpui::div()
                    .min_w(px(theme::layout::WIDTH_120))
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
    ));
    // Central-registry numeric settings (line height, spacing,
    // icon size): rows generated from config_registry so label,
    // description, range and default have one source.
    for setting in crate::config_registry::NUMERIC_SETTINGS {
        let value = (setting.get)(&fonts);
        rows.push(setting_row(
            theme,
            setting.label,
            setting.description,
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_6()))
                .child(small_button(
                    theme,
                    SharedString::from(format!("{}-down", setting.id)),
                    "\u{2212}",
                    value <= setting.range.0 + f32::EPSILON,
                    cx.listener(move |this, _, _, cx| {
                        this.update_fonts(cx, |fonts| {
                            let v = (setting.get)(fonts) - setting.step;
                            (setting.set)(fonts, v);
                        });
                    }),
                ))
                .child(
                    gpui::div()
                        .min_w(px(theme::layout::WIDTH_120))
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text)
                        .child(setting.format(value)),
                )
                .child(small_button(
                    theme,
                    SharedString::from(format!("{}-up", setting.id)),
                    "+",
                    value >= setting.range.1 - f32::EPSILON,
                    cx.listener(move |this, _, _, cx| {
                        this.update_fonts(cx, |fonts| {
                            let v = (setting.get)(fonts) + setting.step;
                            (setting.set)(fonts, v);
                        });
                    }),
                ))
                .child(small_button(
                    theme,
                    SharedString::from(format!("{}-reset", setting.id)),
                    "Reset",
                    (value - setting.default).abs() < f32::EPSILON,
                    cx.listener(move |this, _, _, cx| {
                        this.update_fonts(cx, |fonts| (setting.set)(fonts, setting.default));
                    }),
                ))
                .into_any_element(),
        ));
    }
    rows.push(
        stack::row()
            .px(px(theme::layout::space_16()))
            .py(px(theme::layout::space_12()))
            .child(small_button(
                theme,
                SharedString::from("fonts-reset"),
                "Reset all fonts",
                false,
                cx.listener(|this, _, _, cx| {
                    this.update_fonts(cx, |fonts| {
                        *fonts = crate::fonts::FontSettings::default();
                    });
                }),
            ))
            .into_any_element(),
    );
    group_section(
        theme,
        "Fonts",
        Some(Scope::Global),
        Some(
            "Editor is source mode, reading is live preview, monospace is code. Every change previews live and is saved immediately.",
        ),
        rows,
    )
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
        .relative()
        .gap(px(theme::layout::space_6()))
        .px(px(theme::layout::space_16()))
        .py(px(theme::layout::space_14()))
        .when(row_highlighted(slot.label()), |col| col.bg(theme.selection))
        .child(row_anchor(slot.label()))
        .child(
            stack::row()
                .items_start()
                .gap(px(theme::layout::space_16()))
                .child(
                    stack::row()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(theme::layout::space_10()))
                        .child(row_icon_tile(theme, slot.label()))
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                                .text_color(theme.text)
                                .child(slot.label()),
                        )
                        .child(help_icon(theme, help_id(slot.label()), slot.description())),
                )
                .child(
                    gpui::div()
                        .id(SharedString::from(format!("font-picker-{}", slot.id())))
                        .min_w(px(theme::layout::WIDTH_200))
                        .px(px(theme::layout::space_12()))
                        .py(px(theme::layout::space_7()))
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
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_8()))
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

    let mut list = stack::column().gap(px(theme::layout::space_2()));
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
                .px(px(theme::layout::space_8()))
                .py(px(theme::layout::space_6()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child(format!("No font family matches \u{201c}{query}\u{201d}.")),
        );
    }

    stack::column()
        .gap(px(theme::layout::space_6()))
        .p(px(theme::layout::space_8()))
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
                .max_h(px(theme::layout::HEIGHT_240))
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
        .gap(px(theme::layout::space_8()))
        .px(px(theme::layout::space_8()))
        .py(px(theme::layout::space_6()))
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
    let mut col = stack::column().gap(px(theme::layout::space_0()));
    col = col
        .child(group_header(
            theme,
            "User themes",
            Some(Scope::Vault),
            Some("Your own themes, applied as you edit them."),
        ))
        .child(group_card(
            theme,
            [group_actions_row(
                theme,
                [
                    action_button(
                        theme,
                        "user-theme-install",
                        "Install from file\u{2026}",
                        cx.listener(|this, _, _, cx| this.install_user_theme_from_file(cx)),
                    ),
                    action_button(
                        theme,
                        "user-theme-folder",
                        "Themes folder",
                        cx.listener(|this, _, _, cx| this.open_style_folder("themes", cx)),
                    ),
                    action_button(
                        theme,
                        "style-reload",
                        "Reload",
                        cx.listener(|this, _, _, cx| this.reload_styles_now(cx)),
                    ),
                ],
            )],
        ))
        .child(group_footnote(
            theme,
            "Themes in this vault take priority over shared ones.",
        ));
    if app.active_user_theme().is_some() {
        col = col.child(group_card(
            theme,
            [group_actions_row(
                theme,
                [action_button(
                    theme,
                    "user-theme-disable",
                    "Disable file theme",
                    cx.listener(|this, _, _, cx| this.disable_user_theme(cx)),
                )],
            )],
        ));
    }
    col = col.child(gpui::div().h(px(theme::layout::HEIGHT_8)));
    if catalog.themes.is_empty() {
        col = col.child(group_card(
            theme,
            [group_text_row(
                theme,
                "No custom themes yet. Install one from a file.",
            )],
        ));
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
                .w(px(theme::layout::WIDTH_22))
                .h(px(theme::layout::HEIGHT_22))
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
                .gap(px(theme::layout::space_10()))
                .py(px(theme::layout::space_10()))
                .px(px(theme::layout::space_16()))
                .mb(px(theme::layout::space_8()))
                .rounded(px(theme::layout::RADIUS_12))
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
    let mut col = stack::column().gap(px(theme::layout::space_0()));
    col = col
        .child(group_header(
            theme,
            "CSS snippets",
            Some(Scope::Vault),
            Some("Your own style tweaks, applied as you edit them."),
        ))
        .child(group_card(
            theme,
            [group_actions_row(
                theme,
                [action_button(
                    theme,
                    "snippet-folder",
                    "Snippets folder",
                    cx.listener(|this, _, _, cx| this.open_style_folder("snippets", cx)),
                )],
            )],
        ))
        .child(group_footnote(
            theme,
            "Style tweaks apply immediately; anything unsupported is listed.",
        ))
        .child(gpui::div().h(px(theme::layout::HEIGHT_8)));
    if catalog.snippets.is_empty() {
        col = col.child(group_card(
            theme,
            [group_text_row(
                theme,
                "No snippets yet. Drop a .css file into the snippets folder.",
            )],
        ));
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
                .gap(px(theme::layout::space_10()))
                .py(px(theme::layout::space_10()))
                .px(px(theme::layout::space_16()))
                .mb(px(theme::layout::space_8()))
                .rounded(px(theme::layout::RADIUS_12))
                .bg(theme.surface_card)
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
    let status = match app.active_custom_theme() {
        Some(name) => format!(
            "\u{201c}{name}\u{201d} on {}. Every change previews live and is saved immediately.",
            app.theme_name()
        ),
        None if custom.is_default() => format!(
            "{} family default. Every change previews live and is saved immediately.",
            app.theme_name()
        ),
        None => format!(
            "Unsaved overrides on {}. Every change previews live and is saved immediately.",
            app.theme_name()
        ),
    };
    let mut col = stack::column().gap(px(theme::layout::space_0()));
    col = col.child(group_header(
        theme,
        "Custom theme",
        Some(Scope::Global),
        Some(&status),
    ));

    // Save under a name.
    col = col.child(group_card(
        theme,
        [group_actions_row(
            theme,
            [
                gpui::div()
                    .w(px(theme::layout::WIDTH_240))
                    .child(app.theme_name_field())
                    .into_any_element(),
                action_button(
                    theme,
                    "theme-save",
                    "Save theme",
                    cx.listener(|this, _, _, cx| this.save_custom_theme(cx)),
                ),
                action_button(
                    theme,
                    "theme-export",
                    "Export JSON\u{2026}",
                    cx.listener(|this, _, _, cx| this.export_custom_theme(cx)),
                ),
                action_button(
                    theme,
                    "theme-import",
                    "Import JSON\u{2026}",
                    cx.listener(|this, _, _, cx| this.import_custom_theme(cx)),
                ),
                action_button(
                    theme,
                    "theme-reset",
                    "Reset to family default",
                    cx.listener(|this, _, _, cx| this.reset_custom_theme(cx)),
                ),
            ],
        )],
    ));
    col = col.child(gpui::div().h(px(theme::layout::HEIGHT_8)));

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
                .w(px(theme::layout::WIDTH_16))
                .h(px(theme::layout::HEIGHT_16))
                .rounded(px(theme::corner::radius(4.0)))
                .bg(color)
                .border_1()
                .border_color(theme.border_faint)
        };
        col = col.child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .py(px(theme::layout::space_10()))
                .px(px(theme::layout::space_16()))
                .mb(px(theme::layout::space_8()))
                .rounded(px(theme::layout::RADIUS_12))
                .bg(theme.surface_card)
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
        col = col.child(group_footnote(theme, message));
    }

    // Fine-tune disclosure: presets, sliders and exact colours are
    // power-user controls; a family default never needs them open.
    let fine_open = !custom.is_default()
        || app.active_custom_theme().is_some()
        || app.theme_open_slot().is_some()
        || disclosure_open(app, "theme-fine-tune");
    let mut fine = stack::column().w_full().gap(px(theme::layout::space_0()));

    // Brand base-colour presets (theme::BASE_COLORS).
    let mut presets = stack::row()
        .w_full()
        .items_center()
        .flex_wrap()
        .gap(px(theme::layout::space_6()))
        .px(px(theme::layout::space_16()))
        .py(px(theme::layout::space_12()))
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_180))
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
    fine = fine.child(presets);

    fine = fine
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
        fine = fine.child(color_row(app, theme, slot, cx));
    }

    fine = fine
        .child(theme_slider(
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
                    c.line_width = ((range::LINE_WIDTH.0
                        + f * (range::LINE_WIDTH.1 - range::LINE_WIDTH.0))
                        / 10.0)
                        .round()
                        * 10.0
                })
            },
        ));
    let mut fine_rows: Vec<AnyElement> = vec![disclosure_row(
        theme,
        "theme-fine-tune-toggle",
        "Fine-tune",
        "Base colour, tint and accent sliders, exact colours, radius and sizes.",
        fine_open,
        cx.listener(|this, _, _, cx| this.toggle_disclosure("theme-fine-tune", cx)),
    )];
    if fine_open {
        fine_rows.push(fine.into_any_element());
    }
    col.child(group_card(theme, fine_rows))
        .child(group_footnote(
            theme,
            "Line width caps the editor column while Readable line length is on (Editor tab). An exact colour wins over its hue/strength sliders.",
        ))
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
        .w(px(theme::layout::WIDTH_220))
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
        .w_full()
        .min_h(px(theme::layout::HEIGHT_52))
        .items_center()
        .flex_wrap()
        .gap(px(theme::layout::space_12()))
        .px(px(theme::layout::space_16()))
        .py(px(theme::layout::space_10()))
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_180))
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
    let mut col = stack::column().gap(px(theme::layout::space_6())).child(
        stack::row()
            .w_full()
            .min_h(px(theme::layout::HEIGHT_52))
            .items_center()
            .flex_wrap()
            .gap(px(theme::layout::space_12()))
            .px(px(theme::layout::space_16()))
            .py(px(theme::layout::space_10()))
            .child(
                gpui::div()
                    .w(px(theme::layout::WIDTH_180))
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.text)
                    .child(slot.label()),
            )
            .child(
                gpui::div()
                    .id(SharedString::from(format!("theme-color-{}", slot.id())))
                    .w(px(theme::layout::WIDTH_44))
                    .h(px(theme::layout::HEIGHT_24))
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
                .w(px(theme::layout::WIDTH_320))
                .p(px(theme::layout::space_12()))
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
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_5()))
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
        .gap(px(theme::layout::space_4()))
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_18))
                .h(px(theme::layout::HEIGHT_18))
                .rounded(px(theme::corner::radius(4.0)))
                .bg(preview.bg)
                .border_1()
                .border_color(preview.border_faint),
        )
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_18))
                .h(px(theme::layout::HEIGHT_18))
                .rounded(px(theme::corner::radius(4.0)))
                .bg(preview.sidebar_bg())
                .border_1()
                .border_color(preview.border_faint),
        )
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_18))
                .h(px(theme::layout::HEIGHT_18))
                .rounded(px(theme::corner::radius(4.0)))
                .bg(preview.accent)
                .border_1()
                .border_color(preview.border_faint),
        )
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_18))
                .h(px(theme::layout::HEIGHT_18))
                .rounded(px(theme::corner::radius(4.0)))
                .bg(preview.text)
                .border_1()
                .border_color(preview.border_faint),
        );

    gpui::div()
        .id(SharedString::from(format!("settings-theme-{name}")))
        .flex_1()
        .min_w(px(theme::layout::WIDTH_0))
        .flex()
        .items_center()
        .justify_between()
        .h(px(theme::layout::HEIGHT_52))
        .px(px(theme::layout::space_12()))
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
                .gap(px(theme::layout::space_2()))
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
    let mut row = stack::row().gap(px(theme::layout::space_6()));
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
                let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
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
        .w(px(theme::layout::WIDTH_28))
        .h(px(theme::layout::HEIGHT_28));
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("corner-curve-{}", curve.id())))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(theme::layout::space_2()))
                .px(px(theme::layout::space_8()))
                .py(px(theme::layout::space_6()))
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
    segmented(
        theme,
        vec![
            mode_button(theme, "Dark", is_dark, Appearance::Dark, cx),
            mode_button(theme, "Light", !is_dark, Appearance::Light, cx),
        ],
    )
}

fn mode_button(
    theme: &Theme,
    label: &'static str,
    active: bool,
    appearance: Appearance,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    // Through the theme itself (same family, other appearance),
    // so the choice is written through to the persisted theme
    // name and survives restart — flipping only the session
    // appearance mode did not.
    segment(
        theme,
        SharedString::from(format!("mode-{label}")),
        label,
        active,
        cx.listener(move |this, _, window, cx| {
            this.apply_appearance(appearance, window, cx);
        }),
    )
}

/// Explorer sort mode as a segmented control, like the tab-width picker.
fn explorer_sort_picker(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use crate::explorer_ops::SortMode;
    let current = app.explorer_sort();
    segmented(
        theme,
        [
            (SortMode::NameAsc, "A\u{2192}Z"),
            (SortMode::NameDesc, "Z\u{2192}A"),
            (SortMode::Manual, "Manual"),
        ]
        .into_iter()
        .map(|(mode, label)| {
            segment(
                theme,
                SharedString::from(format!("explorer-sort-{}", mode.id())),
                label,
                mode == current,
                cx.listener(move |this, _, _, cx| this.set_explorer_sort(mode, cx)),
            )
        })
        .collect(),
    )
}

/// Explorer presentation (tree / navigator) as a segmented control, like the
/// sort picker. Writes through per vault via `set_explorer_mode`.
fn explorer_mode_picker(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    use crate::explorer_ops::ExplorerMode;
    let current = app.explorer_mode();
    segmented(
        theme,
        [
            (ExplorerMode::Tree, "Tree"),
            (ExplorerMode::Navigator, "Navigator"),
        ]
        .into_iter()
        .map(|(mode, label)| {
            segment(
                theme,
                SharedString::from(format!("explorer-mode-{}", mode.id())),
                label,
                mode == current,
                cx.listener(move |this, _, _, cx| this.set_explorer_mode(mode, cx)),
            )
        })
        .collect(),
    )
}

/// Language segments: System (localised) + each language's own name.
/// Picking one repaints the chrome immediately and persists.
fn locale_picker(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let current = app.settings().locale;
    segmented(
        theme,
        Locale::ALL
            .iter()
            .map(|choice| {
                let choice = *choice;
                let label = if choice == Locale::System {
                    i18n::t(current, "general.language.system")
                } else {
                    choice.label()
                };
                segment(
                    theme,
                    SharedString::from(format!("locale-{}", choice.id())),
                    label,
                    choice == current,
                    cx.listener(move |this, _, _, cx| this.set_locale(choice, cx)),
                )
            })
            .collect(),
    )
}

fn general_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let vault_path = app
        .vault_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "No vault opened".to_string());
    let autosave_enabled = app.settings().autosave_enabled;
    let locale = app.settings().locale;
    let (translated, total) = i18n::coverage(locale);
    // Coverage + a formatted example go in the group footnote, not
    // the row: the row description stays one plain sentence.
    let language_footnote = format!(
        "{} {}",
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
        .gap(px(theme::layout::space_0()))
        .child(group_section(
            theme,
            i18n::t(locale, "general.language"),
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    i18n::t(locale, "general.language"),
                    i18n::t(locale, "general.language.desc"),
                    locale_picker(app, theme, cx),
                ),
            ],
        ))
        .child(group_footnote(theme, &language_footnote))
        .child(group_section(
            theme,
            "Vault",
            Some(Scope::Vault),
            None,
            [
                info_row(theme, "Vault name", "The name of this vault.", app.vault_name()),
                info_row(theme, "Vault path", "The folder this vault is loaded from.", &vault_path),
                setting_row(
                    theme,
                    "Per-vault settings",
                    "\u{201c}This vault\u{201d} settings travel with the folder; \u{201c}All vaults\u{201d} settings live in the global config. Changes save immediately.",
                    action_button(
                        theme,
                        "open-vault-config-folder",
                        "Open .mindvault\u{2026}",
                        cx.listener(|this, _, _, cx| this.open_vault_config_folder(cx)),
                    ),
                ),
            ],
        ))
        .child(group_section(
            theme,
            "MCP server",
            None,
            None,
            [
                setting_row(
                    theme,
                    "Enable MCP server for this vault",
                    "Let AI assistants search and read this vault. Off by default; turning it off revokes access immediately.",
                    toggle_switch(
                        theme,
                        app.settings().mcp_enabled,
                        "mcp-enabled-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_mcp_enabled(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Allow MCP clients to write",
                    "Also let assistants create and update notes. Leave off for read-only access.",
                    toggle_switch(
                        theme,
                        app.settings().mcp_allow_write,
                        "mcp-allow-write-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_mcp_allow_write(cx)),
                    ),
                ),
                setting_row(
                theme,
                "Allow destructive MCP actions",
                "Also let assistants delete and rename notes. Leave off unless they should be able to remove things.",
                toggle_switch(
                    theme,
                    app.settings().mcp_allow_destructive,
                    "mcp-allow-destructive-toggle",
                    cx.listener(|this, _, _, cx| this.toggle_mcp_allow_destructive(cx)),
                ),
                        ),
                setting_row(
                theme,
                "Allow MCP admin control",
                "Full control: change settings and run app commands. These permissions themselves can never be changed by an assistant.",
                toggle_switch(
                    theme,
                    app.settings().mcp_allow_admin,
                    "mcp-allow-admin-toggle",
                    cx.listener(|this, _, _, cx| this.toggle_mcp_allow_admin(cx)),
                ),
                        ),
                setting_row(
                theme,
                "MCP activity log",
                "A live record of every assistant action in this vault.",
                action_button(
                    theme,
                    "mcp-view-log",
                    "View log\u{2026}",
                    cx.listener(|this, _, _, cx| this.open_mcp_log(cx)),
                ),
                        ),
                setting_row(
                theme,
                "Access token",
                if app.settings().mcp_token_hash.is_some() {
                    "A token is required: clients must set MINDVAULT_MCP_TOKEN in their server config. Generate a new one to rotate it (shown once, copied to clipboard), or clear it to stop requiring one."
                } else {
                    "Optional: require clients to present a token (MINDVAULT_MCP_TOKEN in their server config). Only the token's hash is stored."
                },
                action_button(
                    theme,
                    "mcp-generate-token",
                    if app.settings().mcp_token_hash.is_some() {
                        "Rotate token"
                    } else {
                        "Generate token"
                    },
                    cx.listener(|this, _, _, cx| this.generate_mcp_token(cx)),
                ),
                        ),
            ],
        ))
        .child(group_footnote(
            theme,
            &format!(
                "Client setup: point your MCP client at the mindvault-mcp binary with this vault as its argument \u{2014} {{\"command\": \"mindvault-mcp\", \"args\": [\"{vault_path}\"]}} \u{2014} see docs/mcp.md for Claude Desktop/Code examples, the full tool list, resources and prompts."
            ),
        ))
        .when(app.settings().mcp_token_hash.is_some(), |col| {
            col.child(group_card(
                theme,
                [setting_row(
                    theme,
                    "Remove token requirement",
                    "Clients will no longer need MINDVAULT_MCP_TOKEN for this vault.",
                    action_button(
                        theme,
                        "mcp-clear-token",
                        "Clear token",
                        cx.listener(|this, _, _, cx| this.clear_mcp_token(cx)),
                    ),
                )],
            ))
        })
        .when_some(app.settings().mcp_token_shown.clone(), |col, token| {
            col.child(group_footnote(
                theme,
                &format!(
                    "Token (shown once, copied): {token} \u{2014} put it in your client config as MINDVAULT_MCP_TOKEN."
                ),
            ))
        })
        .child(group_header(
            theme,
            "Recent vaults",
            Some(Scope::Global),
            Some(
                "Switch between vaults. Each keeps its own tabs, bookmarks and layout; switching saves unsaved notes first.",
            ),
        ));
    let mut vault_rows: Vec<AnyElement> = Vec::new();
    if app.recent_vaults().is_empty() {
        vault_rows.push(
            gpui::div()
                .px(px(theme::layout::space_16()))
                .py(px(theme::layout::space_14()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child("No recent vaults yet.")
                .into_any_element(),
        );
    }
    for path in app.recent_vaults() {
        vault_rows.push(vault_row(app, theme, path, cx));
    }
    vault_rows.push(setting_row(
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
    col = col.child(group_card(theme, vault_rows));
    col
        .child(group_section(
            theme,
            "Search",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Show search context",
                    "Show the matching line under each search result.",
                    toggle_switch(
                        theme,
                        app.settings().search_show_context,
                        "search-context-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_search_context(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Sort search results by title",
                    "Off: ranked by relevance. On: alphabetical by title.",
                    toggle_switch(
                        theme,
                        app.settings().search_sort_title,
                        "search-sort-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_search_sort(cx)),
                    ),
                ),
            ],
        ))
        .child(group_section(
            theme,
            "Local AI",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Related notes (on-device)",
                    "Show notes related to the one you are reading. Works entirely offline.",
                    toggle_switch(
                        theme,
                        app.settings().local_ai_enabled,
                        "local-ai-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_local_ai(cx)),
                    ),
                ),
            ],
        ))
        .child(group_section(
            theme,
            "File explorer",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Explorer mode",
                    "Choose how your files are listed: a classic tree, or folders with note previews.",
                    explorer_mode_picker(app, theme, cx),
                ),
                setting_row(
                    theme,
                    "Sort order",
                    "How files and folders are ordered. In Manual order, drag files to rearrange them.",
                    explorer_sort_picker(app, theme, cx),
                ),
                setting_row(
                    theme,
                    "Auto-reveal active file",
                    "When you switch notes, expand the explorer to the active note and scroll it into view.",
                    toggle_switch(
                        theme,
                        app.auto_reveal_active_file(),
                        "auto-reveal-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_auto_reveal_active_file(cx)),
                    ),
                ),
            ],
        ))
        .child(group_section(
            theme,
            "Saving",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Autosave",
                    "Save notes automatically after a short pause in typing. Closing a tab or window saves first, too.",
                    toggle_switch(
                        theme,
                        autosave_enabled,
                        "autosave-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_autosave(cx)),
                    ),
                ),
            ],
        ))
        .child(group_section(
            theme,
            "Print & export",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Embed images in HTML export",
                    "Inline local images so an HTML export is one self-contained file. Off: image files are copied alongside.",
                    toggle_switch(
                        theme,
                        app.settings().export_embed_images,
                        "export-embed-images-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_export_embed_images(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Include note title in exports",
                    "Add the note title as a heading when the note does not start with one (HTML, plain text and site pages).",
                    toggle_switch(
                        theme,
                        app.settings().export_include_title,
                        "export-include-title-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_export_include_title(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Open exported site",
                    "Open the site index in your browser after exporting the vault as a static site.",
                    toggle_switch(
                        theme,
                        app.settings().export_open_site,
                        "export-open-site-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_export_open_site(cx)),
                    ),
                ),
            ],
        ))
        .child(group_section(
            theme,
            "Publish",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Published site theme",
                    "Colour scheme of the published site. Auto follows each reader's system preference. Click to cycle.",
                    gpui::div()
                        .id("publish-theme-setting")
                        .px(px(theme::layout::space_12()))
                        .py(px(theme::layout::space_6()))
                        .rounded(px(theme::layout::RADIUS_8))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_raised)
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text)
                        .cursor_pointer()
                        .child(app.settings().publish_theme.label())
                        .on_click(cx.listener(|this, _, _, cx| this.cycle_publish_theme(cx)))
                        .into_any_element(),
                ),
                setting_row(
                    theme,
                    "Publish scope",
                    "Which notes Publish includes by default. Notes with publish: false are always excluded. Click to cycle.",
                    gpui::div()
                        .id("publish-scope-setting")
                        .px(px(theme::layout::space_12()))
                        .py(px(theme::layout::space_6()))
                        .rounded(px(theme::layout::RADIUS_8))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface_raised)
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text)
                        .cursor_pointer()
                        .child(app.settings().publish_scope.label())
                        .on_click(cx.listener(|this, _, _, cx| this.cycle_publish_scope(cx)))
                        .into_any_element(),
                ),
                setting_row(
                    theme,
                    "Preview after publish",
                    "Preview your published site in the browser right away.",
                    toggle_switch(
                        theme,
                        app.settings().publish_open_preview,
                        "publish-open-preview-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_publish_open_preview(cx)),
                    ),
                ),
            ],
        ))
        .child(group_section(
            theme,
            "Advanced",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Notify when startup is slow",
                    "Let you know if startup is unusually slow.",
                    toggle_switch(
                        theme,
                        app.settings().notify_slow_startup,
                        "notify-slow-startup-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_notify_slow_startup(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Check for updates automatically",
                    "Check for updates automatically. Nothing installs without your click.",
                    toggle_switch(
                        theme,
                        app.settings().auto_update_check,
                        "auto-update-check-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_auto_update_check(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Crash reporting (local only)",
                    "While on, a crash is written to a local log file. Nothing is uploaded or sent anywhere.",
                    toggle_switch(
                        theme,
                        app.settings().crash_reporting,
                        "crash-reporting-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_crash_reporting(cx)),
                    ),
                ),
            ],
        ))
        .child(group_section(
            theme,
            "Developer",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Developer mode",
                    "Show the FPS / frame time / CPU / GPU / memory overlay in the bottom-right corner (60 s sparklines; click it for renderer, 1% low and copy diagnostics). GPU reads \u{2014} where the platform does not measure it. Also available as the Toggle developer mode command.",
                    toggle_switch(
                        theme,
                        app.settings().show_stats,
                        "show-stats-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_stats(cx)),
                    ),
                ),
            ],
        ))
        .child(git_settings_section(app, theme, cx))
        .into_any_element()
}

/// Git integration + Sync: the exact section the Git plugin's
/// settings page embeds, so its gear never lands on General.
fn git_settings_section(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let git_enabled = app.settings().git_integration_enabled;
    stack::column()
        .gap(px(theme::layout::space_0()))
        .child(group_section(
            theme,
            "Git integration",
            None,
            None,
            [
                setting_row(
                    theme,
                    "Enable Git integration",
                    "Show version history and changed files in colour.",
                    toggle_switch(
                        theme,
                        git_enabled,
                        "git-integration-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_git_integration(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Git auto-commit (this vault)",
                    "Save a version automatically as you work.",
                    auto_commit_mode_control(app, theme, cx),
                ),
                setting_row(
                    theme,
                    "Auto-commit interval",
                    "Minutes between interval auto-commits. Only applies in Interval mode.",
                    auto_commit_interval_control(app, theme, cx),
                ),
            ],
        ))
        .child(group_section(
            theme,
            "Sync",
            Some(Scope::Vault),
            None,
            [
                setting_row(
                    theme,
                    "Git sync (this vault)",
                    "Keep this vault in step with its remote copy automatically.",
                    sync_git_control(app, theme, cx),
                ),
                setting_row(
                    theme,
                    "Remote sync — WebDAV / S3 (this vault)",
                    "Back up this vault to your own server or storage, with a preview first.",
                    action_button(
                        theme,
                        "open-sync-dialog",
                        "Open Sync dialog…",
                        cx.listener(|this, _, _, cx| this.open_sync_dialog(cx)),
                    ),
                ),
            ],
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
    segmented(
        theme,
        [
            AutoCommitMode::Off,
            AutoCommitMode::OnSave,
            AutoCommitMode::Interval,
        ]
        .into_iter()
        .map(|mode| {
            segment(
                theme,
                SharedString::from(format!("git-auto-commit-{}", mode.label())),
                mode.label(),
                current == mode,
                cx.listener(move |this, _, _, cx| this.set_git_auto_commit_mode(mode, cx)),
            )
        })
        .collect(),
    )
}

fn auto_commit_interval_control(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let current = app.settings().git_auto_commit.interval_minutes;
    segmented(
        theme,
        [5_u32, 15, 30, 60]
            .into_iter()
            .map(|minutes| {
                segment(
                    theme,
                    SharedString::from(format!("git-auto-commit-interval-{minutes}")),
                    format!("{minutes} min"),
                    current == minutes,
                    cx.listener(move |this, _, _, cx| {
                        this.set_git_auto_commit_interval(minutes, cx)
                    }),
                )
            })
            .collect(),
    )
}

/// Git-sync on/off + interval segments (Settings → General → Sync;
/// the same setters the Sync dialog uses, write-through).
fn sync_git_control(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let git = &app.settings().sync.git;
    let on_off = segmented(
        theme,
        [("Off", false), ("On", true)]
            .into_iter()
            .map(|(label, enabled)| {
                segment(
                    theme,
                    SharedString::from(format!("sync-git-{label}")),
                    label,
                    git.enabled == enabled,
                    cx.listener(move |this, _, _, cx| this.set_git_sync_enabled(enabled, cx)),
                )
            })
            .collect(),
    );
    let intervals = segmented(
        theme,
        [5_u32, 15, 30, 60]
            .into_iter()
            .map(|minutes| {
                segment(
                    theme,
                    SharedString::from(format!("sync-git-interval-{minutes}")),
                    format!("{minutes} min"),
                    git.interval_minutes == minutes,
                    cx.listener(move |this, _, _, cx| this.set_git_sync_interval(minutes, cx)),
                )
            })
            .collect(),
    );
    stack::row()
        .gap(px(theme::layout::space_8()))
        .flex_wrap()
        .child(on_off)
        .child(intervals)
        .into_any_element()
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
        .gap(px(theme::layout::space_12()))
        .py(px(theme::layout::space_12()))
        .px(px(theme::layout::space_16()))
        .child(
            // Folder, not the Lucide vault glyph: at 16px its
            // corner bolts read as a missing-image X box on Linux.
            ui::icons::icon(glyph::FolderOpen)
                .size(crate::ui_tokens::icon_19())
                .text_color(theme.text_muted),
        )
        .child(
            stack::column()
                .flex_1()
                .min_w_0()
                .gap(px(theme::layout::space_2()))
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
                .px(px(theme::layout::space_10()))
                .py(px(theme::layout::space_5()))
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
                .px(px(theme::layout::space_6()))
                .py(px(theme::layout::space_5()))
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
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_6()))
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

/// Tab size as three segments — 2, 4, 8 — the sizes Obsidian offers.
fn tab_width_picker(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let current = app.settings().indent_tab_width;
    segmented(
        theme,
        [2u8, 4, 8]
            .into_iter()
            .map(|width| {
                segment(
                    theme,
                    SharedString::from(format!("indent-tab-width-{width}")),
                    width.to_string(),
                    width == current,
                    cx.listener(move |this, _, _, cx| this.set_indent_tab_width(width, cx)),
                )
            })
            .collect(),
    )
}

fn editor_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let settings = app.settings();
    stack::column()
        .gap(px(theme::layout::space_0()))
        .child(group_section(
            theme,
            "Editor",
            Some(Scope::Global),
            None,
            [
                setting_row(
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
                ),
                setting_row(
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
                ),
                setting_row(
                    theme,
                    "Show editing mode in status bar",
                    "Name the current face (Block editor, Live preview, Source, Reading) at the right of the status bar. Clicking it cycles through all four.",
                    toggle_switch(
                        theme,
                        settings.show_editing_mode_status,
                        "show-editing-mode-status-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_show_editing_mode_status(cx)),
                    ),
                ),
            ],
        ))
        .child(group_section(
            theme,
            "Display",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Inline title",
                    "Show the file name as an editable title at the top of the document. Clicking it renames the file (links update as usual).",
                    toggle_switch(
                        theme,
                        settings.inline_title,
                        "inline-title-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_inline_title(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Properties in document",
                    "Note details at the top of the document: as a list, as text, or hidden.",
                    choice_control(
                        theme,
                        "properties-in-document",
                        settings.properties_in_document,
                        cx,
                        |this, choice, cx| this.set_properties_in_document(choice, cx),
                    ),
                ),
                setting_row(
                    theme,
                    "Readable line length",
                    "Limit the editor to a readable maximum line length.",
                    toggle_switch(
                        theme,
                        app.readable_line_length(),
                        "readable-line-length-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_readable_line_length(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Editor alignment",
                    "Start the readable column at the left (default), or centre it in the pane. Applies to Block, Live Preview and Reading; Source always starts left.",
                    choice_control(
                        theme,
                        "editor-alignment",
                        app.editor_alignment(),
                        cx,
                        |this, choice, cx| this.set_editor_alignment(choice, cx),
                    ),
                ),
                setting_row(
                    theme,
                    "Formatting toolbar",
                    "Bold, headings, lists and more above the editor. Also in the note menu and command palette.",
                    toggle_switch(
                        theme,
                        app.formatting_toolbar(),
                        "formatting-toolbar-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_formatting_toolbar(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Typewriter / focus mode",
                    "Keep the caret line centred while you write and dim the paragraphs around it.",
                    toggle_switch(
                        theme,
                        app.focus_mode(),
                        "focus-mode-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_focus_mode(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Show line numbers",
                    "Number the lines in the editor gutter. Off by default.",
                    toggle_switch(
                        theme,
                        app.line_numbers(),
                        "line-numbers-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_line_numbers(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Render math",
                    "Render maths beautifully. Off shows the source instead.",
                    toggle_switch(
                        theme,
                        app.render_math(),
                        "render-math-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_render_math(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Indent using tabs",
                    "Tab indents with a tab character. Off indents with spaces, tab size at a time. In live preview Tab nests list items either way.",
                    toggle_switch(
                        theme,
                        app.settings().indent_use_tabs,
                        "indent-use-tabs-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_indent_use_tabs(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Tab size",
                    "Spaces per indent level when indenting with spaces, and what Shift-Tab takes back.",
                    tab_width_picker(app, theme, cx),
                ),
                setting_row(
                    theme,
                    "Auto pair brackets and markdown syntax",
                    "Typing (, [, {, quotes, **, [[, ==, $ and friends inserts the closing half; typing over it steps over it, typing one over a selection wraps it, and backspace in an empty pair takes both halves.",
                    toggle_switch(
                        theme,
                        app.settings().auto_pair,
                        "auto-pair-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_auto_pair(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Strict line breaks",
                    "A single newline is a space, as in standard Markdown; a line break needs a blank line, two trailing spaces, or a trailing backslash. Off, a single newline breaks the line, as in Obsidian by default.",
                    toggle_switch(
                        theme,
                        app.settings().strict_line_breaks,
                        "strict-line-breaks-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_strict_line_breaks(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Fold heading",
                    "Fold all content under a heading by selecting the collapse icon next to it.",
                    toggle_switch(
                        theme,
                        app.settings().fold_heading,
                        "fold-heading-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_fold_heading(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Fold indent",
                    "Fold part of an indentation, such as lists, by selecting the collapse icon.",
                    toggle_switch(
                        theme,
                        app.settings().fold_indent,
                        "fold-indent-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_fold_indent(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Show indentation guides",
                    "Show vertical relationship lines between list items.",
                    toggle_switch(
                        theme,
                        app.settings().show_indent_guides,
                        "indent-guides-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_indent_guides(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Vim key bindings",
                    "Modal editing in the editor: normal, insert and visual modes (hjkl, w/b/e, gg/G, dd/yy/p, counts, u and Ctrl+R). Esc returns to normal mode; the current mode shows in the status bar.",
                    toggle_switch(
                        theme,
                        app.vim_enabled(),
                        "vim-mode-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_vim_mode(cx)),
                    ),
                ),
            ],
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
    let delays = segmented(
        theme,
        crate::link_intel::PREVIEW_DELAYS_MS
            .iter()
            .map(|delay_ms| {
                let delay_ms = *delay_ms;
                segment(
                    theme,
                    SharedString::from(format!("page-preview-delay-{delay_ms}")),
                    format!("{:.1}s", delay_ms as f32 / 1000.0),
                    crate::link_intel::preview_delay_choice(settings.page_preview_delay_ms)
                        == delay_ms,
                    cx.listener(move |this, _, _, cx| {
                        this.set_page_preview_delay(delay_ms, cx);
                    }),
                )
            })
            .collect(),
    );
    stack::column()
        .gap(px(theme::layout::space_0()))
        .child(group_section(
            theme,
            "Links",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Page preview",
                    "Hover a wikilink to preview the note it names, without opening it.",
                    toggle_switch(
                        theme,
                        settings.page_preview_enabled,
                        "page-preview-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_page_preview(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Require Ctrl for page preview",
                    "Only preview while Ctrl is held (Cmd on macOS), as in Obsidian.",
                    toggle_switch(
                        theme,
                        settings.page_preview_require_ctrl,
                        "page-preview-require-ctrl-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_page_preview_require_ctrl(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Page preview delay",
                    "How long the pointer rests on a link before its preview opens.",
                    delays,
                ),
                setting_row(
                    theme,
                    "Ctrl+click opens web viewer",
                    "Ctrl+click (Cmd on macOS) a web link to read it in the reader-mode viewer instead of your browser.",
                    toggle_switch(
                        theme,
                        settings.web_ctrl_click_viewer,
                        "web-ctrl-click-viewer-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_web_ctrl_click_viewer(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Fetch link previews",
                    "Fetch title, description and favicon for bookmark cards and web-link hovers, cached for offline use.",
                    toggle_switch(
                        theme,
                        settings.link_previews_enabled,
                        "link-previews-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_link_previews(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Backlinks in document",
                    "Show linked and unlinked mentions in a section at the end of every note.",
                    toggle_switch(
                        theme,
                        settings.backlinks_in_document,
                        "backlinks-in-document-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_backlinks_in_document(cx)),
                    ),
                ),
            ],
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
        .gap(px(theme::layout::space_0()))
        .child(group_section(
            theme,
            "Writing",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Word count goal",
                    "Default goal for every note, shown as progress in the status bar. Empty or 0 turns it off.",
                    gpui::div()
                        .w(px(theme::layout::WIDTH_120))
                        .child(app.word_goal_field())
                        .into_any_element(),
                ),
                setting_row(
                    theme,
                    "Date format",
                    &format!(
                        "Insert date command, moment-style. Now: {}",
                        preview(&settings.date_format, crate::writing::DEFAULT_DATE_FORMAT)
                    ),
                    gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(app.date_format_field())
                        .into_any_element(),
                ),
                setting_row(
                    theme,
                    "Time format",
                    &format!(
                        "Insert time command, moment-style. Now: {}",
                        preview(&settings.time_format, crate::writing::DEFAULT_TIME_FORMAT)
                    ),
                    gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(app.time_format_field())
                        .into_any_element(),
                ),
                setting_row(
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
                        .w(px(theme::layout::WIDTH_220))
                        .child(app.datetime_format_field())
                        .into_any_element(),
                ),
                setting_row(
                    theme,
                    "Emoji picker",
                    "Typing : opens shortcode autocomplete (:rocket: and friends) in the editor.",
                    toggle_switch(
                        theme,
                        settings.emoji_picker_enabled,
                        "emoji-picker-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_emoji_picker(cx)),
                    ),
                ),
            ],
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
    let dictionaries = segmented(
        theme,
        DictionaryKind::ALL
            .iter()
            .map(|kind| {
                let kind = *kind;
                segment(
                    theme,
                    SharedString::from(format!("spellcheck-dictionary-{}", kind.id())),
                    kind.label(),
                    kind == current,
                    cx.listener(move |this, _, _, cx| {
                        this.set_spellcheck_dictionary(kind, cx);
                    }),
                )
            })
            .collect(),
    );
    let mut col = stack::column().gap(px(theme::layout::space_0())).child(group_section(
        theme,
        "Spellcheck",
        Some(Scope::Global),
        None,
        [
            setting_row(
                theme,
                "Spellcheck",
                "Underline misspelled words in live preview. Right-click a word for suggestions or to ignore it in this vault.",
                toggle_switch(
                    theme,
                    enabled,
                    "spellcheck-toggle",
                    cx.listener(|this, _, _, cx| this.toggle_spellcheck(cx)),
                ),
            ),
            setting_row(
                theme,
                "Dictionary",
                "Bundled English dictionaries, fully offline. Other languages are not bundled yet.",
                dictionaries,
            ),
        ],
    ));

    let ignored = app.spellcheck_ignored();
    col = col.child(group_header(
        theme,
        &format!("Ignored in this vault ({})", ignored.len()),
        Some(Scope::Vault),
        None,
    ));
    if ignored.is_empty() {
        col = col.child(group_card(
            theme,
            [
                gpui::div()
                    .px(px(theme::layout::space_16()))
                    .py(px(theme::layout::space_14()))
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .child("No ignored words yet. Right-click a misspelled word and choose Ignore to add one.")
                    .into_any_element(),
            ],
        ));
    } else {
        // Bounded display; the full list still applies.
        const SHOWN: usize = 50;
        let hover = theme.element_hover;
        let mut chips = gpui::div()
            .flex()
            .flex_wrap()
            .gap(px(theme::layout::space_6()));
        for word in ignored.iter().take(SHOWN) {
            let remove = word.clone();
            chips = chips.child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_4()))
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
        col = col.child(group_card(
            theme,
            [gpui::div()
                .px(px(theme::layout::space_16()))
                .py(px(theme::layout::space_14()))
                .child(chips)
                .into_any_element()],
        ));
        if ignored.len() > SHOWN {
            col = col.child(group_footnote(
                theme,
                &format!(
                    "Showing the first {SHOWN} of {} ignored words.",
                    ignored.len()
                ),
            ));
        }
    }
    col.into_any_element()
}

/// Settings -> Updates: version/channel/platform, check now,
/// automatic-check toggle + frequency, last check + result,
/// download/restart state, What's new, release notes, update
/// source (GitHub default or a validated custom https feed),
/// test connection / reset, and diagnostics copy.
fn updates_tab(
    app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let settings = app.settings();
    let version = format!("v{}", crate::update::current_version());
    let last_checked = if settings.update_last_checked > 0 {
        chrono::DateTime::from_timestamp(settings.update_last_checked, 0)
            .map(|when| {
                when.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|| "Unknown".to_string())
    } else {
        "Never".to_string()
    };
    let last_result = if settings.update_last_result.trim().is_empty() {
        "No check has completed yet.".to_string()
    } else {
        settings.update_last_result.clone()
    };
    let custom = settings.update_source == UpdateSource::Custom;
    let custom_error = custom
        .then(|| crate::update::validate_custom_feed_url(&settings.update_custom_url).err())
        .flatten();
    let (testing, test_result) = app.update_feed_test();
    let show_changelog = settings.show_changelog;

    let mut column = stack::column()
        .gap(px(theme::layout::space_6()))
        .child(group_header(theme, "Updates", Some(Scope::Global), None))
        .child(info_row(
            theme,
            "Current version",
            "The version running now. Updates install only after your click and are verified against SHA256SUMS.",
            &version,
        ))
        .child(info_row(
            theme,
            "Channel",
            "Stable releases only; prereleases are never offered. Development builds do not update.",
            crate::update::channel(),
        ))
        .child(info_row(
            theme,
            "Platform",
            "Release archive this install updates from.",
            &crate::update::platform_label(),
        ))
        .child(setting_row(
            theme,
            "Update status",
            &app.update_status_text(),
            action_button(
                theme,
                "updates-check-now",
                if app.update_busy() {
                    "Checking\u{2026}"
                } else {
                    "Check now"
                },
                cx.listener(|this, _, _, cx| this.check_for_updates(cx)),
            ),
        ))
        .child(info_row(theme, "Last checked", &last_result, &last_checked));

    if let Some(action) = app.update_primary_action_label() {
        column = column.child(setting_row(
            theme,
            "Pending update",
            "Download installs after verification and then asks before restarting; MindVault never restarts on its own.",
            action_button(
                theme,
                "updates-primary-action",
                action,
                cx.listener(|this, _, _, cx| this.update_primary_action(cx)),
            ),
        ));
    }

    column = column.child(setting_row(
        theme,
        "What's new",
        "Release notes for the pending update, or the changelog bundled with this build.",
        stack::row()
            .items_center()
            .gap(px(theme::layout::space_8()))
            .child(action_button(
                theme,
                "updates-toggle-whats-new",
                if show_changelog { "Hide" } else { "Show" },
                cx.listener(|this, _, _, cx| this.toggle_changelog(cx)),
            ))
            .child(action_button(
                theme,
                "updates-release-notes",
                "Release notes \u{2197}",
                cx.listener(|this, _, _, cx| this.open_update_release_notes(cx)),
            ))
            .into_any_element(),
    ));
    if show_changelog {
        let notes = app.update_pending_notes();
        if notes.trim().is_empty() {
            column = column.child(changelog_section(app, theme, window, cx));
        } else {
            let panel = stack::column()
                .id("updates-notes-panel")
                .max_h(px(theme::layout::HEIGHT_320))
                .overflow_y_scroll()
                .p(px(theme::layout::space_12()))
                .rounded(px(theme::layout::RADIUS_10))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_faint)
                .child(crate::app::render_notes_markdown(&notes, window, cx));
            column = column.child(panel);
        }
    }

    column = column
        .child(group_header(theme, "Automatic checks", Some(Scope::Global), None))
        .child(setting_row(
            theme,
            "Check for updates automatically",
            "Check on startup and at the frequency below. Checking never downloads or installs anything.",
            toggle_switch(
                theme,
                settings.auto_update_check,
                "updates-auto-check-toggle",
                cx.listener(|this, _, _, cx| this.toggle_auto_update_check(cx)),
            ),
        ))
        .child(setting_row(
            theme,
            "Check frequency",
            "How often the background check repeats while MindVault stays open. A change applies from the next cycle.",
            choice_control(
                theme,
                "update-frequency",
                settings.update_frequency,
                cx,
                |this, choice, cx| this.set_update_frequency(choice, cx),
            ),
        ))
        .child(group_header(theme, "Update source", Some(Scope::Global), None))
        .child(setting_row(
            theme,
            "Source",
            "GitHub Releases is the default. A custom source must serve the same release JSON shape over https; downloads from it are https-only and still checksum-verified.",
            choice_control(
                theme,
                "update-source",
                settings.update_source,
                cx,
                |this, choice, cx| this.set_update_source(choice, cx),
            ),
        ));

    if custom {
        let hint = match (&custom_error, &test_result) {
            (Some(error), _) => error.clone(),
            (None, Some(result)) => result.clone(),
            (None, None) => {
                "Example: https://example.com/mindvault/releases/latest.json".to_string()
            }
        };
        column = column
            .child(setting_row(
                theme,
                "Custom update URL",
                &hint,
                gpui::div()
                    .w(px(theme::layout::WIDTH_340))
                    .child(app.update_custom_url_field())
                    .into_any_element(),
            ))
            .child(setting_row(
                theme,
                "Custom source actions",
                "Serve the same static manifest format as update.json (docs/release.md). Test fetches and parses it without installing anything. Reset returns to GitHub and clears the custom URL.",
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_8()))
                    .child(action_button(
                        theme,
                        "updates-test-connection",
                        if testing {
                            "Testing\u{2026}"
                        } else {
                            "Test connection"
                        },
                        cx.listener(|this, _, _, cx| this.test_update_feed(cx)),
                    ))
                    .child(action_button(
                        theme,
                        "updates-reset-source",
                        "Reset to GitHub",
                        cx.listener(|this, _, _, cx| this.reset_update_source(cx)),
                    ))
                    .into_any_element(),
            ));
    } else {
        column = column.child(info_row(
            theme,
            "Feed",
            "Static update manifest on GitHub (no API, ETag-cached; falls back to the releases/latest redirect).",
            crate::update::DEFAULT_FEED,
        ));
    }

    column
        .child(group_header(theme, "Diagnostics", None, None))
        .child(setting_row(
            theme,
            "Copy diagnostics",
            "Version, platform, log locations and recent log lines \u{2014} no note names or contents. For bug reports you choose to file.",
            action_button(
                theme,
                "updates-copy-diagnostics",
                "Copy diagnostics",
                cx.listener(|this, _, _, cx| this.copy_diagnostics(cx)),
            ),
        ))
        .into_any_element()
}

fn about_tab(
    app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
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
        .gap(px(theme::layout::space_0()))
        .child(group_header(theme, t("about.app"), None, None))
        .child(group_card(theme, [
        info_row(
            theme,
            t("about.name"),
            t("about.name.desc"),
            "MindVault",
        ),
        info_row(
            theme,
            t("about.version"),
            t("about.version.desc"),
            &version,
        ),
        info_row(
            theme,
            t("about.engine"),
            t("about.engine.desc"),
            "GPUI + Bezel",
        ),
        info_row(
            theme,
            t("about.last_startup"),
            t("about.last_startup.desc"),
            &if startup == 0 {
                t("about.measuring").to_string()
            } else {
                format!("{} ms", i18n::format_integer(locale, startup as i64))
            },
        ),
        info_row(
            theme,
            "Startup breakdown",
            "Where this session's startup time went, slowest first.",
            &crate::diagnostics::startup_breakdown_line(&app.settings().startup_breakdown),
        ),
        ]))
        .child(group_footnote(
            theme,
            "No hardware-acceleration toggle by design: GPUI picks the GPU with software fallback. The performance overlay (General \u{2192} Developer) shows the live GPU/CPU split.",
        ))
        .child(group_header(theme, t("about.updates"), None, None))
        .child(group_card(theme, [
        setting_row(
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
        ),
        setting_row(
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
        ),
        ]));
    if show_changelog {
        column = column.child(changelog_section(app, theme, window, cx));
    }
    column
        .child(data_safety_section(app, theme))
        .child(group_header(theme, t("about.diagnostics"), None, None))
        .child(group_card(theme, [
        info_row(
            theme,
            t("about.log_file"),
            "Errors and warnings are logged here, rotated at 2 MB.",
            &crate::diagnostics::log_file()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| format!("{} (no config directory)", t("about.unavailable"))),
        ),
        info_row(
            theme,
            t("about.crash_log"),
            "Written only while crash reporting is on (General \u{2192} Advanced). Local only; never uploaded.",
            &crate::diagnostics::crash_file()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| format!("{} (no config directory)", t("about.unavailable"))),
        ),
        info_row(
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
        ),
        setting_row(
            theme,
            t("about.diagnostics_actions"),
            "Open the log folder, or copy a summary to paste into a bug report. No note names or contents.",
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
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
        ),
        ]))
        .child(group_header(theme, t("about.config_locations"), None, None))
        .child(group_card(theme, [
        info_row(
            theme,
            t("about.all_vaults_settings"),
            "Global preferences: theme, fonts, editor and interface settings, hotkeys.",
            &global_path,
        ),
        setting_row(
            theme,
            t("about.this_vault_settings"),
            "Per-vault state: tabs, bookmarks, files & links behaviour, plugin decisions. Travels with the vault folder.",
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(
                    gpui::div()
                        .px(px(theme::layout::space_10()))
                        .py(px(theme::layout::space_6()))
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
        ),
        ]))
        .child(group_footnote(
            theme,
            "Hardware acceleration is not a switch MindVault can offer: GPUI renders on the GPU where one is available and falls back to software rendering where it is not. The performance overlay (General \u{2192} Developer) shows which you got.",
        ))
        .into_any_element()
}

/// About → Changelog: the embedded `CHANGELOG.md` (see
/// `about.rs`), newest first, dates in the interface language.
/// Capped at the three newest releases so About stays a summary;
/// the full history ships in the repo file.
fn changelog_section(
    _app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    // Bundled CHANGELOG.md rendered as markdown (newest three
    // releases), same renderer + sanitiser as What's new.
    stack::column()
        .id("changelog-panel")
        .max_h(px(theme::layout::HEIGHT_420))
        .overflow_y_scroll()
        .py(px(theme::layout::space_8()))
        .px(px(theme::layout::space_14()))
        .rounded(px(theme::layout::RADIUS_10))
        .bg(theme.surface_raised)
        .border_1()
        .border_color(theme.border_faint)
        .child(crate::app::render_notes_markdown(
            &crate::about::changelog_markdown(3),
            window,
            cx,
        ))
        .into_any_element()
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
    let mut rows: Vec<AnyElement> = vec![
        info_row(
            theme,
            "Snapshot status",
            "Previous versions in .mindvault/snapshots/ (at most 50 per note / 30 days). Restore from a note's file-recovery dialog.",
            &snapshot_value,
        ),
        info_row(
            theme,
            "Crash recovery",
            "Unsaved buffers held so a crash cannot lose them. Empty is normal.",
            &recovery_value,
        ),
    ];
    for guarantee in crate::data_safety::GUARANTEES {
        rows.push(info_row(
            theme,
            guarantee.title,
            guarantee.detail,
            "Guaranteed \u{b7} test-backed",
        ));
    }
    stack::column()
        .gap(px(theme::layout::space_0()))
        .child(group_header(
            theme,
            i18n::t(app.settings().locale, "about.data_safety"),
            None,
            None,
        ))
        .child(group_card(theme, rows))
        .into_any_element()
}

// ---- grouped settings primitives (Apple HIG pass) ---------------------------
//
// Every tab is a stack of groups: a sentence-case header (with an
// optional scope pill and one plain-language description line), one
// inset card whose rows are separated by hairlines inset to the text,
// and an optional footnote under the card for the detail that used to
// bloat row descriptions. `setting_row` is the card row: label and a
// short description on the left, the control on the right.

/// Group header: sentence-case semibold title, optional scope pill
/// (where the settings live), optional description under it.
/// Generous space above separates one group from the last.
pub(crate) fn group_header(
    theme: &Theme,
    title: &str,
    scope: Option<Scope>,
    description: Option<&str>,
) -> AnyElement {
    let mut col = stack::column()
        .w_full()
        .gap(px(theme::layout::space_4()))
        .pt(px(theme::layout::space_28()))
        .pb(px(theme::layout::space_10()));
    let mut title_row = stack::row()
        .w_full()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_HEADLINE)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title.to_string()),
        );
    if let Some(scope) = scope {
        title_row = title_row.child(
            gpui::div()
                .px(px(theme::layout::space_7()))
                .py(px(theme::layout::space_2()))
                .rounded(px(theme::layout::RADIUS_PILL))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_CAPTION)
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(scope.label()),
        );
    }
    if let Some(description) = description {
        title_row = title_row.child(help_icon(theme, help_id(title), description));
    }
    col = col.child(title_row);
    col.into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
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

/// The inset grouped card: rounded surface, faint border, rows
/// separated by hairlines inset to the row text (16px), never a
/// border under the last row.
pub(crate) fn group_card(theme: &Theme, rows: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    let mut card = stack::column()
        .w_full()
        .gap(px(theme::layout::space_0()))
        .rounded(px(theme::layout::RADIUS_12))
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.border_faint)
        .overflow_hidden();
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            card = card.child(
                gpui::div()
                    .ml(px(theme::layout::space_16()))
                    .h(px(theme::layout::HEIGHT_1))
                    .bg(theme.border_faint)
                    .flex_none(),
            );
        }
        card = card.child(row);
    }
    card.into_any_element()
}

/// Header + card: the shape most groups take.
pub(crate) fn group_section(
    theme: &Theme,
    title: &str,
    scope: Option<Scope>,
    description: Option<&str>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    stack::column()
        .w_full()
        .gap(px(theme::layout::space_0()))
        .child(group_header(theme, title, scope, description))
        .child(group_card(theme, rows))
        .into_any_element()
}

/// Small muted text under a group card: token lists, file locations,
/// the caveat that does not belong in a row description.
pub(crate) fn group_footnote(theme: &Theme, text: &str) -> AnyElement {
    gpui::div()
        .w_full()
        .px(px(theme::layout::space_16()))
        .pt(px(theme::layout::space_8()))
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .text_color(theme.text_muted)
        .child(text.to_string())
        .into_any_element()
}

/// A disclosure row inside a group card: label + short description
/// and a chevron; the caller renders the revealed rows after it in
/// the same card when `open`. Session-only state lives in
/// `SettingsState::disclosures_open` (see `toggle_disclosure`).
pub(crate) fn disclosure_row(
    theme: &Theme,
    id: &'static str,
    title: &str,
    description: &str,
    open: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    let highlighted = row_highlighted(title);
    stack::row()
        .relative()
        .id(id)
        .w_full()
        .min_h(px(theme::layout::HEIGHT_52))
        .items_center()
        .gap(px(theme::layout::space_12()))
        .px(px(theme::layout::space_16()))
        .py(px(theme::layout::space_12()))
        .when(highlighted, |row| row.bg(theme.selection))
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .on_click(on_click)
        .child(row_anchor(title))
        .child(
            stack::row()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(theme::layout::space_10()))
                .child(row_icon_tile(theme, title))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(title.to_string()),
                )
                .child(help_icon(theme, help_id(title), description)),
        )
        .child(
            ui::icons::icon(if open {
                glyph::ChevronDown
            } else {
                glyph::ChevronRight
            })
            .size(crate::ui_tokens::icon_14())
            .text_color(theme.text_faint),
        )
        .into_any_element()
}

/// Whether a named settings disclosure is expanded this session.
pub(crate) fn disclosure_open(app: &NotesApp, id: &str) -> bool {
    app.settings().disclosures_open.contains(id)
}

/// A padded, wrapping row of controls inside a group card (button
/// rows, field+button rows) — the card-row counterpart of a bare
/// button strip.
pub(crate) fn group_actions_row(
    _theme: &Theme,
    children: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    let mut row = stack::row()
        .w_full()
        .items_center()
        .flex_wrap()
        .gap(px(theme::layout::space_8()))
        .px(px(theme::layout::space_16()))
        .py(px(theme::layout::space_12()));
    for child in children {
        row = row.child(child);
    }
    row.into_any_element()
}

/// A padded muted text row inside a group card: empty states and
/// status lines that belong to the group.
pub(crate) fn group_text_row(theme: &Theme, text: impl Into<SharedString>) -> AnyElement {
    gpui::div()
        .w_full()
        .px(px(theme::layout::space_16()))
        .py(px(theme::layout::space_12()))
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .text_color(theme.text_muted)
        .child(text.into())
        .into_any_element()
}

/// Segmented control track: one joined container the segments sit
/// in, instead of a row of separate chips.
pub(crate) fn segmented(theme: &Theme, segments: Vec<AnyElement>) -> AnyElement {
    let mut track = stack::row()
        .gap(px(theme::layout::space_2()))
        .flex_wrap()
        .p(px(theme::layout::space_3()))
        .rounded(px(theme::layout::RADIUS_10))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border_faint);
    for segment in segments {
        track = track.child(segment);
    }
    track.into_any_element()
}

/// One segment of a segmented control: the selected one is raised
/// on the accent, the rest sit flat on the track.
pub(crate) fn segment(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let label = label.into();
    let hover = theme.element_hover;
    let bg = if active {
        theme.accent
    } else {
        gpui::transparent_black()
    };
    gpui::div()
        .id(id.into())
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_5()))
        .rounded(px(theme::layout::RADIUS_7))
        .bg(bg)
        .text_size(crate::ui_tokens::TEXT_SMALL_PLUS)
        .font_weight(if active {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::NORMAL
        })
        .text_color(if active {
            theme.on_accent
        } else {
            theme.text_muted
        })
        .hover(move |s| s.bg(if active { bg } else { hover }))
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

/// A segmented control for a `Choice` setting: one segment per
/// option, the current one selected. `on_pick` writes through.
fn choice_control<T: Choice + 'static>(
    theme: &Theme,
    id_prefix: &'static str,
    current: T,
    cx: &mut Context<NotesApp>,
    on_pick: impl Fn(&mut NotesApp, T, &mut Context<NotesApp>) + Clone + 'static,
) -> AnyElement {
    let segments = T::ALL
        .iter()
        .map(|choice| {
            let choice = *choice;
            let on_pick = on_pick.clone();
            segment(
                theme,
                SharedString::from(format!("{id_prefix}-{}", choice.id())),
                choice.label(),
                choice == current,
                cx.listener(move |this, _, _, cx| on_pick(this, choice, cx)),
            )
        })
        .collect();
    segmented(theme, segments)
}

thread_local! {
    /// Title of the row a search jump is highlighting, set by the
    /// settings render for the duration of one frame's row build.
    static HIGHLIGHT_TITLE: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
    /// Scroll handle of the settings content pane + whether the
    /// highlighted row still owes a scroll-into-view.
    static ANCHOR_SCROLL: std::cell::RefCell<Option<gpui::ScrollHandle>> =
        const { std::cell::RefCell::new(None) };
    static ANCHOR_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Called by the settings render each frame: which row (if any)
/// is highlighted, and the content pane's scroll handle.
pub(crate) fn set_row_anchor(highlight: Option<String>, scroll: gpui::ScrollHandle, pending: bool) {
    HIGHLIGHT_TITLE.with(|cell| *cell.borrow_mut() = highlight);
    ANCHOR_SCROLL.with(|cell| *cell.borrow_mut() = Some(scroll));
    if pending {
        ANCHOR_PENDING.with(|cell| cell.set(true));
    }
}

fn row_highlighted(title: &str) -> bool {
    HIGHLIGHT_TITLE.with(|cell| cell.borrow().as_deref() == Some(title))
}

/// Invisible anchor over a row: when a search jump is pending and
/// this is the highlighted row, scroll it into view once painted
/// (bounds are real then, whatever tab/section it lives in).
fn row_anchor(title: &str) -> AnyElement {
    if !row_highlighted(title) {
        return gpui::div().into_any_element();
    }
    gpui::canvas(
        |_, _, _| (),
        |bounds, _, _, _| {
            if ANCHOR_PENDING.with(|cell| cell.get()) {
                ANCHOR_SCROLL.with(|cell| {
                    if let Some(handle) = cell.borrow().as_ref() {
                        let target = handle.offset().y
                            - (bounds.top() - handle.bounds().top() - px(theme::layout::LENGTH_72));
                        let clamped =
                            target.clamp(-handle.max_offset().y, px(theme::layout::LENGTH_0));
                        handle.set_offset(gpui::point(handle.offset().x, clamped));
                    }
                });
                ANCHOR_PENDING.with(|cell| cell.set(false));
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// The dedicated ? help icon (MD 2026-12-26): descriptions live
/// here, not as inline row text, so rows stay clean. Hover (or
/// focus) shows the full description in a tooltip.
pub(crate) fn help_icon(theme: &Theme, id: String, description: &str) -> AnyElement {
    if description.is_empty() {
        return gpui::div().into_any_element();
    }
    let tip = description.to_string();
    let hover = theme.element_hover;
    gpui::div()
        .id(SharedString::from(format!("setting-help-{id}")))
        .flex_none()
        .w(px(theme::layout::WIDTH_18))
        .h(px(theme::layout::HEIGHT_18))
        .rounded(px(theme::layout::RADIUS_PILL))
        .border_1()
        .border_color(theme.border_faint)
        .text_size(crate::ui_tokens::TEXT_CAPTION)
        .text_color(theme.text_faint)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .tooltip(move |window, cx| ui::tooltip::Tooltip::text(tip.clone(), window, cx))
        .child(
            ui::icons::icon(glyph::CircleQuestionMark)
                .size(crate::ui_tokens::icon_14())
                .text_color(theme.text_faint),
        )
        .into_any_element()
}

fn help_id(title: &str) -> String {
    title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

/// Leading icon for a settings row, picked from its title so all
/// ~150 rows get one from this single helper instead of 150 call
/// sites. Keyword rules, specific before generic ("vault path"
/// before "vault", "tab size" before "tab"); anything unmatched
/// (plugin/feature rows with dynamic titles) gets the sliders.
fn row_icon(title: &str) -> &'static [u8] {
    const RULES: &[(&str, &[u8])] = &[
        ("language", glyph::Languages),
        ("locale", glyph::Languages),
        ("vault path", glyph::FolderOpen),
        ("vault name", glyph::Archive),
        ("mcp activity", glyph::ClipboardList),
        ("destructive", glyph::ShieldAlert),
        ("mcp", glyph::Server),
        ("api key", glyph::KeyRound),
        ("token", glyph::KeyRound),
        ("permission", glyph::ShieldCheck),
        ("safe mode", glyph::ShieldCheck),
        ("recovery", glyph::RotateCcw),
        ("crash", glyph::TriangleAlert),
        ("diagnostics", glyph::ClipboardCheck),
        ("developer", glyph::SquareTerminal),
        ("system commands", glyph::SquareTerminal),
        ("click", glyph::MousePointer2),
        ("hotkey", glyph::Keyboard),
        ("shortcut", glyph::Keyboard),
        ("vim", glyph::Keyboard),
        ("ctrl", glyph::Keyboard),
        ("emoji", glyph::Sticker),
        ("what's new", glyph::Sparkles),
        ("changelog", glyph::Newspaper),
        ("current version", glyph::Info),
        ("version", glyph::Info),
        ("platform", glyph::Cpu),
        ("last checked", glyph::Clock),
        ("pending update", glyph::Download),
        ("channel", glyph::Rss),
        ("feed", glyph::Rss),
        ("interval", glyph::Timer),
        ("frequency", glyph::Timer),
        ("delay", glyph::Timer),
        ("auto-commit", glyph::GitCommitHorizontal),
        ("git", glyph::GitBranch),
        ("local network", glyph::Network),
        ("remote", glyph::Cloud),
        ("webdav", glyph::Cloud),
        ("pair", glyph::Smartphone),
        ("device", glyph::Monitor),
        ("sync", glyph::ArrowRightLeft),
        ("registry", glyph::Database),
        ("endpoint", glyph::Globe),
        ("ai chat", glyph::Bot),
        ("model", glyph::Bot),
        ("tesseract", glyph::ScanText),
        ("ocr", glyph::ScanText),
        ("voice", glyph::Mic),
        ("mic", glyph::Mic),
        ("reminder", glyph::Bell),
        ("notify", glyph::Bell),
        ("notification", glyph::Bell),
        ("startup", glyph::Gauge),
        ("motion", glyph::Wind),
        ("base color", glyph::SwatchBook),
        ("app icon", glyph::Image),
        ("glass", glyph::Layers),
        ("corner", glyph::Shapes),
        ("window", glyph::AppWindow),
        ("theme", glyph::Palette),
        ("colour", glyph::Palette),
        ("color", glyph::Palette),
        ("accent", glyph::Palette),
        ("alignment", glyph::TextAlignStart),
        ("line length", glyph::Ruler),
        ("line numbers", glyph::ListOrdered),
        ("indent", glyph::ListIndentIncrease),
        ("tab size", glyph::MoveHorizontal),
        ("wrap", glyph::TextWrap),
        ("line breaks", glyph::Pilcrow),
        ("blank lines", glyph::Rows3),
        ("inline title", glyph::Heading1),
        ("in exports", glyph::FileText),
        ("properties", glyph::ClipboardList),
        ("backlinks", glyph::Link2),
        ("brackets", glyph::Brackets),
        ("emphasis", glyph::Italic),
        ("capitalization", glyph::CaseSensitive),
        ("dictionary", glyph::BookA),
        ("spellcheck", glyph::SpellCheck),
        ("ghost", glyph::Ghost),
        ("learned", glyph::Ban),
        ("related", glyph::Network),
        ("math", glyph::Sigma),
        ("font", glyph::Type),
        ("minimum characters", glyph::Type),
        ("word count", glyph::Hash),
        ("goal", glyph::Target),
        ("confirm before deleting", glyph::TriangleAlert),
        ("delete", glyph::Trash),
        ("attachments", glyph::Paperclip),
        ("drawings", glyph::PenLine),
        ("template", glyph::LayoutTemplate),
        ("new notes folder", glyph::FolderPlus),
        ("location", glyph::FolderPlus),
        ("folder", glyph::Folder),
        ("fold", glyph::ChevronsDownUp),
        ("excluded", glyph::FileX),
        ("file types", glyph::Files),
        ("file name", glyph::FileText),
        ("filename", glyph::FileText),
        ("default file", glyph::FileText),
        ("explorer", glyph::PanelLeft),
        ("reveal", glyph::Focus),
        ("sort", glyph::ArrowUpDown),
        ("search", glyph::Search),
        ("link", glyph::Link2),
        ("url", glyph::Link2),
        ("update", glyph::RefreshCw),
        ("autosave", glyph::Save),
        ("save", glyph::Save),
        ("zoom", glyph::ZoomIn),
        ("snap", glyph::Magnet),
        ("card", glyph::SquareKanban),
        ("canvas", glyph::Frame),
        ("ribbon", glyph::Ribbon),
        ("breadcrumb", glyph::ListTree),
        ("status bar", glyph::PanelBottom),
        ("publish", glyph::Globe),
        ("site", glyph::Globe),
        ("web", glyph::Globe),
        ("image", glyph::Image),
        ("export", glyph::FileDown),
        ("preview", glyph::Eye),
        ("date and time", glyph::CalendarClock),
        ("date", glyph::CalendarDays),
        ("time", glyph::Clock),
        ("calendar", glyph::CalendarDays),
        ("typewriter", glyph::Focus),
        ("focus", glyph::Focus),
        ("toolbar", glyph::Wrench),
        ("actions", glyph::Zap),
        ("source", glyph::Blocks),
        ("plugin", glyph::Blocks),
        ("editing mode", glyph::SquarePen),
        ("new tabs", glyph::LayoutGrid),
        ("tab", glyph::LayoutGrid),
        ("per-vault", glyph::Settings2),
        ("vault", glyph::Archive),
        ("snapshot", glyph::Archive),
        ("backup", glyph::Archive),
        ("copy", glyph::Copy),
        ("share", glyph::Share2),
        ("duplicate", glyph::Copy),
        ("clipper", glyph::Scissors),
        ("citation", glyph::Quote),
        ("study", glyph::BookOpen),
        ("flashcard", glyph::Layers),
        ("task", glyph::ListChecks),
        ("todo", glyph::ListChecks),
        ("graph", glyph::Network),
        ("table", glyph::Table),
        ("tag", glyph::Tag),
        ("bookmark", glyph::Bookmark),
        ("outline", glyph::ListTree),
        ("heading", glyph::Heading1),
        ("title", glyph::Heading1),
        ("css", glyph::Code),
        ("snippet", glyph::Code),
        ("line height", glyph::MoveVertical),
        ("spacing", glyph::Rows3),
        ("icon size", glyph::Shapes),
        ("import", glyph::Import),
        ("weekly", glyph::CalendarRange),
        ("monthly", glyph::CalendarRange),
        ("quarterly", glyph::CalendarRange),
        ("yearly", glyph::CalendarRange),
        ("daily", glyph::CalendarRange),
        ("periodic", glyph::CalendarRange),
        ("spaces", glyph::Pilcrow),
        ("ordered list", glyph::ListOrdered),
        ("secret", glyph::KeyRound),
        ("keychain", glyph::KeyRound),
        ("safety", glyph::ShieldCheck),
        ("connection", glyph::Plug),
        ("pinned", glyph::Pin),
        ("macro", glyph::Zap),
        ("rebind", glyph::Keyboard),
        ("command", glyph::Command),
        ("list", glyph::List),
        ("enabled", glyph::Power),
        ("enable", glyph::Power),
        ("status", glyph::Info),
        ("format", glyph::Type),
        ("view", glyph::Eye),
        ("show", glyph::Eye),
        ("open", glyph::FolderOpen),
        ("file", glyph::FileText),
        ("text", glyph::Type),
    ];
    let title = title.to_lowercase();
    RULES
        .iter()
        .find(|(keyword, _)| title.contains(keyword))
        .map_or(glyph::SlidersHorizontal, |(_, icon)| *icon)
}

/// The 30px rounded tile a row's leading icon sits in.
fn row_icon_tile(theme: &Theme, title: &str) -> AnyElement {
    gpui::div()
        .flex_none()
        .w(px(theme::layout::WIDTH_30))
        .h(px(theme::layout::HEIGHT_30))
        .rounded(px(theme::corner::radius(9.0)))
        .bg(theme.surface_raised)
        .border_1()
        .border_color(theme.border_faint)
        .flex()
        .items_center()
        .justify_center()
        .child(
            ui::icons::icon(row_icon(title))
                .size(crate::ui_tokens::icon_16())
                .text_color(theme.text_muted),
        )
        .into_any_element()
}

/// One settings row inside a group card: leading icon tile +
/// clean label + ? help icon on the left, control on the right
/// (MD 2026-12-26 — descriptions moved into the ? tooltip).
pub(crate) fn setting_row(
    theme: &Theme,
    title: &str,
    description: &str,
    control: AnyElement,
) -> AnyElement {
    let highlighted = row_highlighted(title);
    stack::row()
        .relative()
        .w_full()
        .min_h(px(theme::layout::HEIGHT_52))
        .items_center()
        .flex_wrap()
        .gap(px(theme::layout::space_24()))
        .px(px(theme::layout::space_16()))
        .py(px(theme::layout::space_12()))
        .when(highlighted, |row| row.bg(theme.selection))
        .child(row_anchor(title))
        .child(
            stack::row()
                .flex_1()
                .min_w(px(theme::layout::WIDTH_220))
                .items_center()
                .gap(px(theme::layout::space_10()))
                .child(row_icon_tile(theme, title))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(title.to_string()),
                )
                .child(help_icon(theme, help_id(title), description)),
        )
        .child(gpui::div().flex_none().ml_auto().child(control))
        .into_any_element()
}

fn info_row(theme: &Theme, title: &str, description: &str, value: &str) -> AnyElement {
    setting_row(
        theme,
        title,
        description,
        gpui::div()
            .px(px(theme::layout::space_10()))
            .py(px(theme::layout::space_6()))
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
        .gap(px(theme::layout::space_0()))
        .child(group_section(
            theme,
            "Templates",
            Some(Scope::Vault),
            None,
            [
                setting_row(
                    theme,
                    "Templates folder",
                    "Folder holding template notes, relative to the vault root. Insert one from the ribbon or the editor menu.",
                    gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(app.templates_field())
                        .into_any_element(),
                ),
                group_text_row(
                    theme,
                    match template_count {
                        0 => "No templates found in that folder yet.".to_string(),
                        1 => "1 template found.".to_string(),
                        n => format!("{n} templates found."),
                    },
                ),
            ],
        ))
        .child(group_footnote(
            theme,
            "Placeholders expanded on insert: {{title}}, {{date}}, {{time}}, {{date:FORMAT}}, {{time:FORMAT}} and {{cursor}}, plus dynamic <% tp.* %> blocks (tp.file, tp.date, tp.frontmatter, tp.system.prompt/suggester, tp.file.cursor).",
        ))
        .child(group_section(
            theme,
            "Dynamic templates",
            Some(Scope::Vault),
            None,
            [setting_row(
                theme,
                "Allow system commands in templates",
                "Let tp.system.command run shell commands from templates in this vault. Only enable it for templates you trust.",
                toggle_switch(
                    theme,
                    app.templater_allow_execution(),
                    "templater-allow-execution-toggle",
                    cx.listener(|this, _, _, cx| this.toggle_templater_execution(cx)),
                ),
            )],
        ))
        .child(group_footnote(
            theme,
            "Off by default. Dynamic templates (<% tp.* %>) never run arbitrary code; this only adds shell commands.",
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
        col = col.child(group_section(
            theme,
            &format!("{} notes", period.label()),
            None,
            None,
            [
                setting_row(
                    theme,
                    &format!("Enable {} notes", period.noun()),
                    "Disabled periods are hidden from the calendar shortcuts.",
                    toggle_switch(
                        theme,
                        config.enabled,
                        toggle_id,
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_period_enabled(period, cx)
                        }),
                    ),
                ),
                setting_row(
                    theme,
                    "Folder",
                    if period == Period::Daily {
                        "Where daily notes live, relative to the vault root. Empty: the Daily folder if the vault has one, else the root."
                    } else {
                        "Where these notes live, relative to the vault root. Empty is the root."
                    },
                    gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(app.periodic_field(period, PeriodField::Folder))
                        .into_any_element(),
                ),
                setting_row(
                    theme,
                    "Filename format",
                    &format!(
                        "Moment-style format; empty uses {}. May contain / for subfolders.",
                        period.default_format()
                    ),
                    gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(app.periodic_field(period, PeriodField::Format))
                        .into_any_element(),
                ),
                setting_row(
                    theme,
                    "Template",
                    "Template for new notes of this period. (none) starts from a plain heading.",
                    gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(app.periodic_template_combobox(period))
                        .into_any_element(),
                ),
                setting_row(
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
                ),
            ],
        ));
        if period == Period::Daily {
            col = col.child(group_footnote(
                theme,
                "Daily notes stay reachable from the ribbon and the calendar grid even when disabled here.",
            ));
        }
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
    let mut col = stack::column().gap(px(theme::layout::space_0()));

    col = col
        .child(group_section(
            theme,
            "Plugin safety",
            None,
            None,
            [setting_row(
                theme,
                "Safe mode",
                "Run no plugin code at all in this vault, whatever is enabled below.",
                toggle_switch(
                    theme,
                    settings.safe_mode,
                    "plugins-safe-mode-toggle",
                    cx.listener(|this, _, _, cx| this.toggle_plugin_safe_mode(cx)),
                ),
            )],
        ))
        .child(group_footnote(
            theme,
            "The escape hatch for a misbehaving plugin: turn it on, then re-enable plugins one at a time. Plugins live in .mindvault/plugins and run sandboxed (QuickJS) with no filesystem or network access except through permissions you grant. They are disabled by default; enabling grants declared permissions except network and secrets. JavaScript inside notes is never executed, and installing or updating a plugin never runs it.",
        ));

    if app.vault_path().is_none() {
        return col
            .child(group_header(theme, "Plugins", Some(Scope::Vault), None))
            .child(group_card(
                theme,
                [group_text_row(theme, "Open a vault to manage its plugins.")],
            ))
            .into_any_element();
    }

    // ---- registry browser -------------------------------------------------
    let registry_open = disclosure_open(app, "plugins-registry");
    let mut browse_rows: Vec<AnyElement> = vec![
        group_actions_row(
            theme,
            [
                action_button_tip(
                    theme,
                    "plugins-registry-refresh",
                    if busy {
                        "Working…"
                    } else {
                        "Refresh registry"
                    },
                    "Fetch the registry index and check installed plugins for updates",
                    cx.listener(|this, _, _, cx| this.refresh_plugin_registry(cx)),
                ),
                gpui::div()
                    .w(px(theme::layout::WIDTH_260))
                    .child(app.plugin_search_field())
                    .into_any_element(),
            ],
        ),
        disclosure_row(
            theme,
            "plugins-registry-toggle",
            "Registry index",
            "Where the plugin list above comes from.",
            registry_open,
            cx.listener(|this, _, _, cx| this.toggle_disclosure("plugins-registry", cx)),
        ),
    ];
    if registry_open {
        browse_rows.push(setting_row(
            theme,
            "Registry index URL",
            "A JSON index of plugins. MindVault ships no default registry yet; point this at one you trust.",
            gpui::div()
                .w(px(theme::layout::WIDTH_300))
                .child(app.plugin_registry_url_field())
                .into_any_element(),
        ));
    }
    col = col
        .child(group_header(
            theme,
            "Browse plugins",
            Some(Scope::Vault),
            Some("Search the registry, then install. Installed plugins start disabled."),
        ))
        .child(group_card(theme, browse_rows))
        .child(group_footnote(
            theme,
            "Registry format: {\"plugins\": [{id, name, version, download_url, permissions}]}. The URL is saved for this vault as you type.",
        ));
    let status = app.plugin_registry_status();
    if !status.is_empty() {
        col = col.child(group_footnote(theme, status));
    }
    let query = app.plugin_search_field().read(cx).content().to_string();
    let registry = crate::plugin_registry::filter_entries(app.plugin_registry_entries(), &query);
    if app.plugin_registry_entries().is_empty() {
        col = col.child(group_card(
            theme,
            [group_text_row(
                theme,
                "Nothing fetched yet. Refresh the registry, or install a plugin directly below.",
            )],
        ));
    } else if registry.is_empty() {
        col = col.child(group_card(
            theme,
            [group_text_row(
                theme,
                format!("No registry plugins match {query:?}."),
            )],
        ));
    }
    let registry_cards: Vec<AnyElement> = registry
        .into_iter()
        .take(50)
        .map(|entry| registry_card(theme, entry, &entries, cx))
        .collect();
    if !registry_cards.is_empty() {
        col = col.child(
            stack::column()
                .w_full()
                .gap(px(theme::layout::space_8()))
                .pt(px(theme::layout::space_8()))
                .children(registry_cards),
        );
    }

    // ---- direct install ---------------------------------------------------
    col = col
        .child(group_header(
            theme,
            "Install directly",
            Some(Scope::Vault),
            None,
        ))
        .child(group_card(
            theme,
            [
                group_actions_row(
                    theme,
                    [
                        action_button_tip(
                            theme,
                            "plugins-install-local",
                            "Install from folder or .zip…",
                            "Pick a plugin folder (manifest.json + main.js) or a .zip package; \
                     an installed plugin with the same id is updated in place",
                            cx.listener(|this, _, _, cx| this.install_plugin_from_local(cx)),
                        ),
                        action_button_tip(
                            theme,
                            "plugins-install-example",
                            "Install example plugin",
                            "Copy the bundled Word Count example into this vault (starts disabled)",
                            cx.listener(|this, _, _, cx| this.install_example_plugin(cx)),
                        ),
                        action_button_tip(
                            theme,
                            "plugins-rescan",
                            "Rescan plugins",
                            "Re-discover plugin folders copied into .mindvault/plugins by hand",
                            cx.listener(|this, _, _, cx| this.rescan_plugins(cx)),
                        ),
                    ],
                ),
                group_actions_row(
                    theme,
                    [
                        gpui::div()
                            .w(px(theme::layout::WIDTH_380))
                            .child(app.plugin_install_url_field())
                            .into_any_element(),
                        action_button_tip(
                            theme,
                            "plugins-install-url",
                            "Install from URL",
                            "Download a plugin .zip over https and install it (starts disabled; \
                     an installed plugin with the same id is updated)",
                            cx.listener(|this, _, _, cx| this.install_plugin_from_url_field(cx)),
                        ),
                    ],
                ),
            ],
        ));

    // ---- installed --------------------------------------------------------
    col = col.child(group_header(
        theme,
        "Installed plugins",
        Some(Scope::Vault),
        None,
    ));
    if entries.is_empty() {
        col = col.child(group_card(theme, [group_text_row(
            theme,
            "No plugins in this vault yet. Install one above, or copy a plugin folder into .mindvault/plugins/ and rescan.",
        )]));
    } else {
        col = col.child(
            stack::column()
                .w_full()
                .gap(px(theme::layout::space_8()))
                .children(
                    entries
                        .iter()
                        .map(|entry| plugin_card(app, theme, entry, cx))
                        .collect::<Vec<_>>(),
                ),
        );
    }

    // Secrets: OS-keychain backend status + stored key names.
    // Values never enter the vault and are never shown; the index
    // holds names only so they can be listed and deleted here.
    col = col.child(group_header(
        theme,
        "Secrets (OS keychain)",
        Some(Scope::Global),
        None,
    ));
    let (status_text, status_color) = match app.plugin_secrets_status() {
        Ok(()) => (
            "OS keychain available. Secrets are namespaced per plugin and vault \u{2014} never stored in the vault. The secrets permission is never granted automatically."
                .to_string(),
            theme.text_muted,
        ),
        Err(error) => (
            format!(
                "OS keychain unavailable ({error}). Plugins cannot store secrets until a credential store is available; there is no plain-file fallback."
            ),
            theme.warning,
        ),
    };
    let secrets_open = disclosure_open(app, "plugins-secrets");
    let mut secret_rows: Vec<AnyElement> = vec![disclosure_row(
        theme,
        "plugins-secrets-toggle",
        "Stored secrets",
        "API keys and tokens plugins saved in the OS keychain.",
        secrets_open,
        cx.listener(|this, _, _, cx| this.toggle_disclosure("plugins-secrets", cx)),
    )];
    if secrets_open {
        secret_rows.push(
            gpui::div()
                .w_full()
                .px(px(theme::layout::space_16()))
                .py(px(theme::layout::space_12()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(status_color)
                .child(status_text)
                .into_any_element(),
        );
    }
    let mut any_secrets = false;
    for (plugin_id, keys) in &settings.secret_keys {
        for key in keys {
            any_secrets = true;
            let (pid, key_name) = (plugin_id.clone(), key.clone());
            if secrets_open {
                secret_rows.push(setting_row(
                    theme,
                    &format!("{plugin_id}: {key}"),
                    "Stored in the OS keychain. Deleting removes the value.",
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
    }
    if secrets_open && !any_secrets {
        secret_rows.push(group_text_row(
            theme,
            "No plugin secrets stored for this vault.",
        ));
    }
    col = col.child(group_card(theme, secret_rows));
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
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_6()))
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
            .py(px(theme::layout::space_2()))
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .text_color(theme.text_faint)
            .child("Declares no permissions.")
            .into_any_element();
    }
    let mut row = stack::row()
        .gap(px(theme::layout::space_6()))
        .py(px(theme::layout::space_3()))
        .flex_wrap();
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
                .px(px(theme::layout::space_8()))
                .py(px(theme::layout::space_3()))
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
        .gap(px(theme::layout::space_2()))
        .py(px(theme::layout::space_12()))
        .px(px(theme::layout::space_16()))
        .rounded(px(theme::layout::RADIUS_12))
        .border_1()
        .border_color(theme.border_faint)
        .bg(theme.surface_card)
        .child(
            stack::row()
                .w_full()
                .items_center()
                .gap(px(theme::layout::space_10()))
                .child(
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(theme::layout::space_2()))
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
                        .px(px(theme::layout::space_8()))
                        .py(px(theme::layout::space_4()))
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
                .py(px(theme::layout::space_2()))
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
        .gap(px(theme::layout::space_2()))
        .py(px(theme::layout::space_12()))
        .px(px(theme::layout::space_16()))
        .rounded(px(theme::layout::RADIUS_12))
        .border_1()
        .border_color(theme.border_faint)
        .bg(theme.surface_card);

    // Header: name + version, status chip, enable toggle.
    let mut header = stack::row()
        .w_full()
        .items_center()
        .gap(px(theme::layout::space_10()))
        .child(
            stack::column()
                .flex_1()
                .min_w_0()
                .gap(px(theme::layout::space_2()))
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
                .px(px(theme::layout::space_8()))
                .py(px(theme::layout::space_4()))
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
                .py(px(theme::layout::space_2()))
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
                .py(px(theme::layout::space_2()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.warning)
                .child(
                    "Obsidian plugin, run through the compatibility shim: commands \
                     (including editor commands), ribbon, notices, code-block processors \
                     and saved data map onto MindVault's sandboxed API; DOM, views, \
                     CodeMirror editor extensions and network do not. \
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
                .py(px(theme::layout::space_2()))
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
            .gap(px(theme::layout::space_8()))
            .py(px(theme::layout::space_4()))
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
                    Some(field) => gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(field)
                        .into_any_element(),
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
                    .py(px(theme::layout::space_2()))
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
                    .py(px(theme::layout::space_2()))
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
                    .py(px(theme::layout::space_2()))
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_faint)
                    .child(registered.join("  ·  ")),
            );
        }
    }

    // Recent log lines (console.* and host errors).
    if !entry.log.is_empty() {
        let mut log = stack::column()
            .gap(px(theme::layout::space_1()))
            .py(px(theme::layout::space_4()))
            .px(px(theme::layout::space_8()))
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
        .gap(px(theme::layout::space_0()))
        .child(group_section(
            theme,
            "New files",
            Some(Scope::Vault),
            None,
            [
                setting_row(
                    theme,
                    "Default file to open",
                    "What opening this vault lands on. Your tabs are saved either way.",
                    choice_control(
                        theme,
                        "default-file-to-open",
                        settings.default_file_to_open,
                        cx,
                        |this, choice, cx| this.set_default_file_to_open(choice, cx),
                    ),
                ),
                setting_row(
                    theme,
                    "Always focus new tabs",
                    "Background tabs (quick switcher Ctrl+Enter, Open in new tab) take focus instead of opening behind the current tab.",
                    toggle_switch(
                        theme,
                        settings.always_focus_new_tabs,
                        "always-focus-new-tabs-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_always_focus_new_tabs(cx)),
                    ),
                ),
                setting_row(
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
                ),
                setting_row(
                    theme,
                    "New notes folder",
                    "Folder for the \u{201c}specified folder\u{201d} choice above, relative to the vault root. Created on first use.",
                    gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(app.new_notes_folder_field())
                        .into_any_element(),
                ),
                setting_row(
                    theme,
                    "Attachments folder",
                    "Where pasted and dropped images are stored, relative to the vault root. Empty means the vault root.",
                    gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(app.attachments_field())
                        .into_any_element(),
                ),
                setting_row(
                    theme,
                    "Drawings folder",
                    "Where new drawings (.excalidraw.md files) are created, relative to the vault root. Empty means the vault root.",
                    gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(app.drawings_field())
                        .into_any_element(),
                ),
            ],
        ))
        .child(group_footnote(
            theme,
            "Folder paths that escape the vault fall back to a safe folder inside it (attachments use \u{201c}attachments\u{201d}).",
        ))
        .child(group_section(
            theme,
            "Links",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Use [[Wikilinks]]",
                    "New links are written as [[wikilinks]]. Off: standard Markdown links, [title](path.md).",
                    toggle_switch(
                        theme,
                        settings.use_wikilinks,
                        "use-wikilinks-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_use_wikilinks(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "New link format",
                    "How much path a new link carries: bare title, relative to the current note, or the full vault path.",
                    choice_control(
                        theme,
                        "link-path-style",
                        settings.link_path_style,
                        cx,
                        |this, choice, cx| this.set_link_path_style(choice, cx),
                    ),
                ),
            ],
        ))
        .child(group_footnote(
            theme,
            "Existing links are never rewritten. The shortest format uses the bare title unless another note shares it.",
        ))
        .child(group_section(
            theme,
            "Link maintenance",
            Some(Scope::Vault),
            None,
            [
                setting_row(
                    theme,
                    "Automatically update internal links",
                    "Renaming or moving a file rewrites links to it across the vault.",
                    toggle_switch(
                        theme,
                        settings.auto_update_links,
                        "auto-update-links-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_auto_update_links(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Show all file types",
                    "Show files MindVault cannot open itself in the explorer; clicking one opens your system's default app.",
                    toggle_switch(
                        theme,
                        app.show_unsupported_files(),
                        "show-unsupported-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_show_unsupported_files(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Excluded files",
                    "Comma-separated patterns, e.g. \u{201c}archive, *.tmp, drafts/**\u{201d}. Matches are hidden and left out of search.",
                    gpui::div()
                        .w(px(theme::layout::WIDTH_220))
                        .child(app.excluded_field())
                        .into_any_element(),
                ),
            ],
        ))
        .child(group_footnote(
            theme,
            "With link updating off, links keep the old spelling and may break. Notes, canvases, bases, images, PDFs, audio and video always show. In excluded patterns a plain name matches at any depth; * stays within one path segment, ** spans segments.",
        ))
        .child(group_section(
            theme,
            "Trash",
            Some(Scope::Vault),
            None,
            [
                setting_row(
                    theme,
                    "Confirm before deleting",
                    "Ask before a file or folder is moved to the trash.",
                    toggle_switch(
                        theme,
                        settings.confirm_before_delete,
                        "confirm-before-delete-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_confirm_before_delete(cx)),
                    ),
                ),
                setting_row(
                    theme,
                    "Delete attachments when deleting",
                    "What happens to attachments only the deleted note used: ask, trash them with it, or keep them.",
                    choice_control(
                        theme,
                        "delete-attachments",
                        settings.delete_attachments,
                        cx,
                        |this, choice, cx| this.set_delete_attachments(choice, cx),
                    ),
                ),
                info_row(
                    theme,
                    "Deleted files",
                    "Where deleted files go. There is no permanent-delete mode.",
                    "Move to system trash",
                ),
            ],
        ))
        .child(group_footnote(
            theme,
            "Deletes always go to the system trash, so recovery is always possible. Attachments another note still uses are never touched.",
        ))
        .into_any_element()
}

// ---- Canvas tab -------------------------------------------------------------

fn canvas_tab(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let settings = app.settings();
    let threshold = settings.canvas_zoom_threshold;
    stack::column()
        .gap(px(theme::layout::space_0()))
        .child(group_section(
            theme,
            "Canvas",
            Some(Scope::Vault),
            None,
            [setting_row(
                theme,
                "Default location for new canvas files",
                "Folder where new canvases are created, relative to the vault root. Empty means the vault root.",
                gpui::div()
                    .w(px(theme::layout::WIDTH_220))
                    .child(app.canvas_folder_field())
                    .into_any_element(),
            )],
        ))
        .child(group_footnote(
            theme,
            "Creating a canvas inside a folder from its context menu still uses that folder.",
        ))
        .child(group_section(
            theme,
            "Behaviour",
            Some(Scope::Global),
            None,
            [
                setting_row(
                    theme,
                    "Snap to objects",
                    "A dragged card catches on other cards' edges and centres.",
                    toggle_switch(
                        theme,
                        settings.canvas_snap_objects,
                        "canvas-snap-objects-toggle",
                        cx.listener(|this, _, _, cx| this.toggle_canvas_snap_objects(cx)),
                    ),
                ),
                setting_row(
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
                ),
                setting_row(
                    theme,
                    "Zoom threshold for hiding card content",
                    "Below this zoom, note cards show only their name. 0% never hides content.",
                    stack::row()
                        .items_center()
                        .gap(px(theme::layout::space_6()))
                        .child(small_button(
                            theme,
                            SharedString::from("canvas-threshold-down"),
                            "\u{2212}",
                            threshold == 0,
                            cx.listener(|this, _, _, cx| {
                                this.step_canvas_zoom_threshold(-10, cx)
                            }),
                        ))
                        .child(
                            gpui::div()
                                .min_w(px(theme::layout::WIDTH_48))
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text)
                                .child(format!("{threshold}%")),
                        )
                        .child(small_button(
                            theme,
                            SharedString::from("canvas-threshold-up"),
                            "+",
                            threshold >= 100,
                            cx.listener(|this, _, _, cx| {
                                this.step_canvas_zoom_threshold(10, cx)
                            }),
                        ))
                        .into_any_element(),
                ),
            ],
        ))
        .child(group_footnote(
            theme,
            "Snap applies to canvases opened after the change. Mouse wheel zooms and dragging the background pans; that is the canvas engine's one gesture set, so there is no wheel/Ctrl-drag switch to offer here.",
        ))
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
    // this place in the order. The gear opens the plugin's own
    // settings page.
    let order = crate::builtin_plugins::sanitize_order(&app.settings().plugin_order);
    let col = stack::column()
        .gap(px(theme::layout::space_0()))
        .child(group_header(
            theme,
            "Core plugins",
            Some(Scope::Vault),
            Some(
                "Every left-panel option is a built-in plugin. Drag the grip (here, or the icon itself in the left panel) to change the order. The gear opens the plugin's own settings. Choices are saved per vault.",
            ),
        ))
        .child(group_card(
            theme,
            [group_actions_row(
                theme,
                [gpui::div()
                    .id("core-plugin-order-reset")
                    .flex_none()
                    .px(px(theme::layout::space_12()))
                    .py(px(theme::layout::space_6()))
                    .rounded(px(theme::layout::RADIUS_8))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border_faint)
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .hover(|s| s.bg(theme.element_hover))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.reset_plugin_order(cx)))
                    .child("Reset ribbon order")
                    .into_any_element()],
            )],
        ))
        .child(group_header(theme, "Left panel order", None, None));

    let mut movable_rows: Vec<AnyElement> = Vec::new();
    let mut essential_rows: Vec<AnyElement> = Vec::new();
    let mut module_rows: Vec<AnyElement> = Vec::new();
    for plugin in crate::builtin_plugins::settings_list_order(&app.settings().plugin_order) {
        let enabled = app.core_plugin_enabled(plugin.id);
        let id = plugin.id;
        let movable_at = order.iter().position(|kept| kept == id);
        let mut controls = stack::row()
            .items_center()
            .gap(px(theme::layout::space_4()));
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
                        .size(px(theme::layout::SIZE_24))
                        .rounded(px(theme::layout::RADIUS_6))
                        .opacity(if disabled { 0.3 } else { 1.0 })
                        .hover(|s| s.bg(theme.element_hover))
                        .cursor_pointer()
                        .tooltip(move |window, cx| ui::tooltip::Tooltip::text(label, window, cx))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.move_core_plugin(id, delta, cx)),
                        )
                        .child(
                            ui::icons::icon(glyph)
                                .size(crate::ui_tokens::icon_14())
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
                .size(px(theme::layout::SIZE_28))
                .rounded(px(theme::layout::RADIUS_8))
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
                        .size(crate::ui_tokens::icon_14())
                        .text_color(theme.text_muted),
                ),
        );
        if plugin.essential {
            controls = controls.child(
                gpui::div()
                    .px(px(theme::layout::space_8()))
                    .py(px(theme::layout::space_3()))
                    .rounded(px(theme::layout::RADIUS_6))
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
                .size(px(theme::layout::SIZE_24))
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    ui::tooltip::Tooltip::text("Drag to reorder", window, cx)
                })
                .child(
                    ui::icons::icon(glyph::GripVertical)
                        .size(crate::ui_tokens::icon_14())
                        .text_color(theme.text_faint),
                );
            app.settings_plugin_drag()
                .handle(id, grip)
                .into_any_element()
        } else {
            gpui::div()
                .w(px(theme::layout::WIDTH_24))
                .into_any_element()
        };
        let row = stack::row()
            .w_full()
            .items_start()
            .gap(px(theme::layout::space_12()))
            .px(px(theme::layout::space_16()))
            .py(px(theme::layout::space_12()))
            // Movable rows sit in one drag region, so they carry
            // their own separator; essential/module rows get the
            // group card's inset hairlines instead.
            .when(movable_at.is_some(), |row| {
                row.border_b_1().border_color(theme.border_faint)
            })
            .child(grip)
            .child(
                ui::icons::icon(plugin.icon)
                    .size(crate::ui_tokens::icon_16())
                    .text_color(if enabled {
                        theme.text
                    } else {
                        theme.text_faint
                    }),
            )
            .child(
                stack::column()
                    .flex_1()
                    .min_w(px(theme::layout::WIDTH_220))
                    .gap(px(theme::layout::space_3()))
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
            movable_rows.push(row.into_any_element());
        } else if plugin.essential {
            essential_rows.push(row.into_any_element());
        } else {
            module_rows.push(row.into_any_element());
        }
    }
    let mut movable = stack::column().w_full();
    for row in movable_rows {
        movable = movable.child(row);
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
    col.child(group_card(theme, [region.into_any_element()]))
        .child(group_section(
            theme,
            "Always on \u{2014} pinned at the bottom",
            None,
            None,
            essential_rows,
        ))
        .child(group_section(theme, "Modules", None, None, module_rows))
        .child(group_footnote(
            theme,
            "Turning a plugin off removes its icon from the left panel at once, removes its commands from the palette, closes its pane, and refuses its shortcuts with a notice \u{2014} nothing is deleted, and turning it back on brings the icon back in its place above.",
        ))
        .into_any_element()
}

fn core_plugin_page(
    app: &NotesApp,
    theme: &Theme,
    plugin: &'static CorePlugin,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let id = plugin.id;
    let enabled = app.core_plugin_enabled(id);
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut col = stack::column()
        .gap(px(theme::layout::space_0()))
        .child(
            gpui::div()
                .id("core-plugin-back")
                .flex()
                .items_center()
                .gap(px(theme::layout::space_6()))
                .cursor_pointer()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(theme.text_muted)
                .hover(|s| s.text_color(theme.text))
                .on_click(cx.listener(|this, _, _, cx| this.open_core_plugin_page("", cx)))
                .child(
                    ui::icons::icon(glyph::ChevronLeft)
                        .size(crate::ui_tokens::icon_14())
                        .text_color(theme.text_muted),
                )
                .child("Core plugins"),
        )
        .child(group_header(
            theme,
            plugin.name,
            Some(Scope::Vault),
            Some(plugin.description),
        ));
    if plugin.essential {
        rows.push(setting_row(
            theme,
            "Enabled",
            "Always on, so Settings, Help and the vault switcher can never lock you out.",
            gpui::div()
                .px(px(theme::layout::space_8()))
                .py(px(theme::layout::space_3()))
                .rounded(px(theme::layout::RADIUS_6))
                .bg(theme.surface_raised)
                .text_size(crate::ui_tokens::TEXT_CAPTION)
                .text_color(theme.text_muted)
                .child("Always on")
                .into_any_element(),
        ));
    } else {
        rows.push(setting_row(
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
        rows.push(setting_row(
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
        rows.push(setting_row(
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
    col = col.child(group_card(theme, rows));
    // Exact-section deep link: plugins whose settings live in a
    // shared tab embed that section here, so the gear never lands
    // on a tab top (Git used to open General). Plugins with their
    // own tab embed it too; the rest are fully described by the
    // schema rows above.
    match id {
        "git" => col = col.child(git_settings_section(app, theme, cx)),
        "quick-capture" | "voice-to-text" | "backup-health" => {
            col = col.child(crate::system_features::settings_section(app, theme, id, cx))
        }
        "suggestions" => col = col.child(crate::suggest::settings_section(app, theme, cx)),
        "linter" => col = col.child(crate::linter::settings_section(app, theme, cx)),
        "canvas" => col = col.child(canvas_tab(app, theme, cx)),
        "templates" | "daily-notes" | "calendar" => col = col.child(templates_tab(app, theme, cx)),
        "ai" => col = col.child(crate::app::render_ai_settings(app, theme, cx)),
        "ocr-search" => {
            col = col.child(group_section(
                theme,
                "Engine",
                Some(Scope::Vault),
                None,
                [
                    info_row(theme, "Engine", &app.ocr_status_line(), ""),
                    setting_row(
                        theme,
                        "Built-in OCR models",
                        "One-time download (about 12 MiB), verified and stored on this device; recognition runs locally. Delete any time.",
                        gpui::div()
                            .id("ocr-download-models")
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.border)
                            .cursor_pointer()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .child(app.ocr_download_label())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.download_ocr_models(cx)
                            }))
                            .into_any_element(),
                    ),
                ],
            ))
        }
        "drawings" => {
            col = col.child(group_section(theme, "Drawings", Some(Scope::Vault), None, [setting_row(
                theme,
                "Drawings folder",
                "Folder inside the vault where new drawings (Excalidraw-compatible .excalidraw.md files) are created, relative to the vault root. Leave empty to create them at the vault root.",
                gpui::div()
                    .w(px(theme::layout::WIDTH_220))
                    .child(app.drawings_field())
                    .into_any_element(),
            )]));
        }
        "command-palette" => {
            col = col.child(group_section(
                theme,
                "Hotkeys",
                Some(Scope::Global),
                None,
                [setting_row(
                    theme,
                    "Hotkeys",
                    "Rebind the palette and every other command.",
                    gpui::div()
                        .id("core-plugin-command-palette-tab")
                        .px(px(theme::layout::space_12()))
                        .py(px(theme::layout::space_6()))
                        .rounded(px(theme::layout::RADIUS_8))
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
                )],
            ));
        }
        _ => {}
    }
    if !plugin.commands.is_empty() {
        let mut command_rows: Vec<AnyElement> = Vec::new();
        for command_id in plugin.commands {
            if let Some(command) = crate::commands::command(command_id) {
                let chord = crate::commands::effective_chord(command, app.hotkey_overrides())
                    .map(|chord| chord.display())
                    .unwrap_or_default();
                command_rows.push(info_row(theme, command.title, command.description, &chord));
            }
        }
        col = col.child(group_section(theme, "Commands", None, None, command_rows));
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
    // Sync (LAN)
    entry(
        SettingsTab::Sync,
        "LAN sync",
        "Sync this vault over your local network",
        "sync lan phone mobile wifi local network pair pairing device",
    ),
    entry(
        SettingsTab::Sync,
        "LAN sync",
        "This device's name",
        "sync device name hostname phone",
    ),
    entry(
        SettingsTab::Sync,
        "Pairing",
        "Pair a new device",
        "sync pair pairing code phone qr connect device",
    ),
    entry(
        SettingsTab::Sync,
        "Paired devices",
        "Paired devices",
        "sync paired devices forget unpair revoke token",
    ),
    // Updates
    entry(
        SettingsTab::Updates,
        "Updates",
        "Check for updates",
        "update upgrade version release download restart whats new changelog",
    ),
    entry(
        SettingsTab::Updates,
        "Automatic checks",
        "Check for updates automatically",
        "update automatic frequency hourly daily weekly schedule",
    ),
    entry(
        SettingsTab::Updates,
        "Update source",
        "Custom update URL",
        "update source custom url feed github mirror test connection reset",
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
        "MCP server",
        "Allow destructive MCP actions",
        "mcp agent delete rename git",
    ),
    entry(
        SettingsTab::General,
        "MCP server",
        "Allow MCP admin control",
        "mcp agent settings commands",
    ),
    entry(
        SettingsTab::General,
        "MCP server",
        "MCP activity log",
        "mcp log tools",
    ),
    entry(
        SettingsTab::General,
        "MCP server",
        "Access token",
        "mcp token auth",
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
        "Line height",
        "line height spacing leading rendered reading",
    ),
    entry(
        SettingsTab::Appearance,
        "Fonts",
        "Paragraph spacing",
        "paragraph spacing block gap rendered reading",
    ),
    entry(
        SettingsTab::Appearance,
        "Fonts",
        "List spacing",
        "list spacing gap items rendered reading",
    ),
    entry(
        SettingsTab::Appearance,
        "Fonts",
        "Heading spacing",
        "heading spacing air rhythm rendered reading",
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
        "block editor live preview source default",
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
        "Editor alignment",
        "left centered centre alignment readable column start",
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
    SettingEntry {
        tab: SettingsTab::CorePlugins,
        group: "Ghost suggestions",
        title: "Minimum characters",
        keywords: "ghost suggestion autocomplete completion tab min chars length",
        plugin: Some("suggestions"),
    },
    SettingEntry {
        tab: SettingsTab::CorePlugins,
        group: "Ghost suggestions",
        title: "Ghost opacity",
        keywords: "ghost suggestion autocomplete faint opacity visibility",
        plugin: Some("suggestions"),
    },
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
    fn row_icons_map_titles_and_cover_every_searchable_row() {
        assert_eq!(row_icon("Language"), glyph::Languages);
        assert_eq!(row_icon("Vault name"), glyph::Archive);
        assert_eq!(row_icon("Vault path"), glyph::FolderOpen);
        assert_eq!(row_icon("Enable MCP server for this vault"), glyph::Server);
        assert_eq!(row_icon("Editor font"), glyph::Type);
        assert_eq!(row_icon("Templates folder"), glyph::LayoutTemplate);
        assert_eq!(row_icon("Attachments folder"), glyph::Paperclip);
        assert_ne!(row_icon("Folder"), glyph::ChevronsDownUp);
        // Unknown/dynamic titles fall back to the sliders.
        assert_eq!(row_icon("Something entirely new"), glyph::SlidersHorizontal);
        // Every searchable row title has a specific icon, not the
        // fallback — a new row added to SEARCH_ENTRIES without a
        // keyword rule fails here instead of shipping bare.
        for entry in SEARCH_ENTRIES {
            assert_ne!(
                row_icon(entry.title),
                glyph::SlidersHorizontal,
                "{} falls back to the default row icon",
                entry.title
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
        // Default editing mode: three faces, block editor by
        // default, true Live preview under the new `live` id, and
        // the legacy `live-preview` id (the pre-split name of the
        // blocks face) still reading as the block editor.
        assert_eq!(DefaultEditingMode::default(), DefaultEditingMode::Blocks);
        assert_eq!(
            DefaultEditingMode::ALL,
            [
                DefaultEditingMode::Blocks,
                DefaultEditingMode::LivePreview,
                DefaultEditingMode::Source,
            ]
            .as_slice()
        );
        for choice in DefaultEditingMode::ALL {
            assert_eq!(DefaultEditingMode::from_id(choice.id()), *choice);
        }
        assert_eq!(DefaultEditingMode::LivePreview.id(), "live");
        assert_eq!(
            DefaultEditingMode::from_id("live"),
            DefaultEditingMode::LivePreview
        );
        assert_eq!(
            DefaultEditingMode::from_id("live-preview"),
            DefaultEditingMode::Blocks
        );
        assert_eq!(
            DefaultEditingMode::from_id("bogus"),
            DefaultEditingMode::Blocks
        );
        assert_eq!(DefaultEditingMode::Blocks.label(), "Block editor");
        assert_eq!(DefaultEditingMode::LivePreview.label(), "Live preview");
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
