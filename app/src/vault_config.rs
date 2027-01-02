//! Per-vault configuration and multiple-vault bookkeeping.
//!
//! State is split in two, mirroring Obsidian's global-vs-`.obsidian/`
//! split:
//!
//! * **Global** (`~/.config/mindvault/state.json`): app-level preferences
//!   (theme, glass opacity, autosave, git integration, diff view, PDF
//!   export, readable line length), the last-opened vault, and the
//!   recent-vaults list used by the vault switcher.
//! * **Vault** (`<vault>/.mindvault/state.json`): everything that belongs
//!   to one vault and should travel with it — open tabs, the active note,
//!   bookmarks, expanded folders, panel layout, explorer sort, and the
//!   attachments folder. Note/folder paths are stored vault-relative so
//!   the config still resolves when the vault folder moves.
//!
//! Migration: older builds kept everything in the global file. When a
//! vault has no `.mindvault/state.json` yet, the vault-scoped fields are
//! copied out of the global file — but only when that file's recorded
//! vault is this vault, so one vault's tabs never leak into another. The
//! global file is never deleted or rewritten by migration; it stays as
//! the fallback/backup. A corrupt vault state file is renamed aside
//! (`state.json.bak`) rather than overwritten, and loading falls back to
//! the global copy (same-vault only) or defaults.
//!
//! `.mindvault` is a hidden directory, so the vault scan, the index, and
//! the file watcher already skip it (they skip every dot-entry); it is
//! also named explicitly in the scan skip-list. Writes to
//! `.mindvault/state.json` therefore never trigger watcher reload loops:
//! the watcher only reports `.md` files outside hidden directories.

use std::path::{Component, Path, PathBuf};

/// The per-vault config directory, inside the vault root.
pub(crate) const CONFIG_DIR_NAME: &str = ".mindvault";
/// The vault-scoped state file inside [`CONFIG_DIR_NAME`].
pub(crate) const VAULT_STATE_FILE: &str = "state.json";
/// How many recent vaults the switcher remembers.
pub(crate) const MAX_RECENT_VAULTS: usize = 10;
/// Where attachments go when a vault has not configured a folder.
/// (The live default is `attachments::DEFAULT_FOLDER`; this mirrors it
/// for the state-shape tests.)
#[cfg(test)]
pub(crate) const DEFAULT_ATTACHMENTS_FOLDER: &str = "attachments";

// ---- persisted shapes ----------------------------------------------------

/// App-level state: `~/.config/mindvault/state.json`.
///
/// Deserializes from the legacy flat state file too (unknown fields are
/// ignored), so upgrading needs no conversion step for the global half.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct GlobalState {
    /// The vault that was open last; reopened on startup.
    #[serde(default)]
    pub(crate) vault_path: Option<String>,
    /// Recently opened vaults, most recent first.
    #[serde(default)]
    pub(crate) recent_vaults: Vec<String>,
    /// Readable-width column. OFF by default (MD 2026-12-23
    /// 21:21: left + full width, expand); centred readable
    /// column remains an option with `editor_alignment`.
    #[serde(default)]
    pub(crate) readable_line_length: bool,
    /// Editor column alignment id (`left`/`centered`, see
    /// `settings::EditorAlignment`). Left is the default: content
    /// starts at the left padding in Block/Live Preview/Reading
    /// (Source was already left-aligned).
    #[serde(default = "default_editor_alignment")]
    pub(crate) editor_alignment: String,
    /// Versioned editor-defaults migration marker. 0 = state from
    /// before left-alignment/no-line-numbers defaults existed
    /// (no explicit-choice marker was stored then, so load applies
    /// the new defaults once); >=1 = choices below are the user's
    /// and are kept exactly, including centred / numbers on.
    #[serde(default)]
    pub(crate) editor_defaults_version: u32,
    /// Typewriter/focus mode: centred caret line, dim unfocused
    /// paragraphs. Off by default; written through on toggle.
    #[serde(default)]
    pub(crate) focus_mode: bool,
    /// Line numbers. Off by default (MD 2026-12-23); written
    /// through on toggle, gutter/fold chevrons only when on.
    #[serde(default)]
    pub(crate) line_numbers: bool,
    /// Typeset math instead of showing its TeX source. On by default.
    #[serde(default = "default_true")]
    pub(crate) render_math: bool,
    /// Editor folding (Obsidian's "Fold heading"): on by default.
    #[serde(default = "default_true")]
    pub(crate) fold_heading: bool,
    /// Editor folding (Obsidian's "Fold indent"): on by default.
    #[serde(default = "default_true")]
    pub(crate) fold_indent: bool,
    /// Obsidian's "Show indentation guides": on by default.
    #[serde(default = "default_true")]
    pub(crate) show_indent_guides: bool,
    /// Vim modal editing in the editor (Settings -> Editor). Off by
    /// default, like Obsidian's; written through on toggle.
    #[serde(default)]
    pub(crate) vim_enabled: bool,
    /// Developer performance overlay (FPS/CPU/GPU/MEM meter). Off by
    /// default; toggled from Settings or the command palette and
    /// written through immediately like every other preference.
    #[serde(default)]
    pub(crate) show_stats: bool,
    /// Search panel: show snippet context under each result
    /// (Obsidian's "Show more context"). On by default.
    #[serde(default = "default_true")]
    pub(crate) search_show_context: bool,
    /// Search panel sort: relevance (BM25) by default, or title.
    #[serde(default)]
    pub(crate) search_sort_title: bool,
    /// Local-first AI related notes (see `local_ai.rs`). On by
    /// default; fully on-device, so no account/network consent
    /// is being assumed.
    #[serde(default = "default_true")]
    pub(crate) local_ai_enabled: bool,
    /// Spellcheck underlines (see `spellcheck.rs`). On by default,
    /// like Obsidian; the ignore list is per vault, below.
    #[serde(default = "default_true")]
    pub(crate) spellcheck_enabled: bool,
    /// Ghost-text suggestions tweaks (see `suggest.rs`); the
    /// on/off switch is the `suggestions` built-in plugin.
    #[serde(default = "default_suggest_min_chars")]
    pub(crate) suggest_min_chars: u8,
    #[serde(default = "default_suggest_opacity")]
    pub(crate) suggest_opacity: u8,
    #[serde(default = "default_true")]
    pub(crate) suggest_source_vault: bool,
    #[serde(default = "default_true")]
    pub(crate) suggest_source_dictionary: bool,
    #[serde(default = "default_true")]
    pub(crate) suggest_source_next_word: bool,
    #[serde(default = "default_true")]
    pub(crate) suggest_source_spell: bool,
    /// Indent with tabs (Settings -> Editor). On by default.
    #[serde(default = "default_true")]
    pub(crate) indent_use_tabs: bool,
    /// Tab size (Settings -> Editor).
    #[serde(default = "default_tab_width")]
    pub(crate) indent_tab_width: u8,
    /// Auto-pair brackets/markdown (Settings -> Editor). On by default.
    #[serde(default = "default_true")]
    pub(crate) auto_pair: bool,
    /// Strict line breaks (Settings -> Editor). Off by default.
    #[serde(default)]
    pub(crate) strict_line_breaks: bool,
    /// Page preview on wikilink hover (Settings -> Editor). On by
    /// default, like Obsidian's core plugin.
    #[serde(default = "default_true")]
    pub(crate) page_preview_enabled: bool,
    /// Require Ctrl/Cmd held for the page preview. Off by default.
    #[serde(default)]
    pub(crate) page_preview_require_ctrl: bool,
    /// Page-preview hover delay, milliseconds.
    #[serde(default = "default_page_preview_delay_ms")]
    pub(crate) page_preview_delay_ms: u64,
    /// Backlinks section embedded at the note's end. Off by
    /// default, as in Obsidian.
    #[serde(default)]
    pub(crate) backlinks_in_document: bool,
    /// Ctrl/Cmd+click web links into the reader-mode web viewer.
    /// On by default (see `web.rs`).
    #[serde(default = "default_true")]
    pub(crate) web_ctrl_click_viewer: bool,
    /// Fetch link preview metadata for cards. On by default.
    #[serde(default = "default_true")]
    pub(crate) link_previews_enabled: bool,
    /// Print & export (see `export.rs`): embed images in HTML/site
    /// export, include the note title, open the exported site.
    #[serde(default = "default_true")]
    pub(crate) export_embed_images: bool,
    #[serde(default = "default_true")]
    pub(crate) export_include_title: bool,
    #[serde(default = "default_true")]
    pub(crate) export_open_site: bool,
    /// Publish (see `publish.rs`): theme id, scope id, preview.
    #[serde(default = "default_publish_theme")]
    pub(crate) publish_theme: String,
    #[serde(default = "default_publish_scope")]
    pub(crate) publish_scope: String,
    #[serde(default = "default_true")]
    pub(crate) publish_open_preview: bool,
    /// Bundled dictionary id (`en_US`, `en_GB`).
    #[serde(default = "default_spellcheck_dictionary")]
    pub(crate) spellcheck_dictionary: String,
    /// Default per-note word goal; 0 = off (see `writing.rs`).
    #[serde(default)]
    pub(crate) word_goal: u32,
    /// Insert date/time formats, moment-style (see `writing.rs`).
    #[serde(default = "default_date_format")]
    pub(crate) date_format: String,
    #[serde(default = "default_time_format")]
    pub(crate) time_format: String,
    #[serde(default = "default_datetime_format")]
    pub(crate) datetime_format: String,
    /// The `:` emoji shortcode picker. On by default.
    #[serde(default = "default_true")]
    pub(crate) emoji_picker_enabled: bool,
    #[serde(default = "default_glass_opacity")]
    pub(crate) glass_opacity: u8,
    /// Corner curvature G0-G3 (Settings -> Appearance; theme::corner).
    /// G2 squircle by default.
    #[serde(default = "default_corner_curve")]
    pub(crate) corner_curve: String,
    #[serde(default)]
    pub(crate) theme_name: Option<String>,
    #[serde(default = "default_true")]
    pub(crate) autosave_enabled: bool,
    #[serde(default = "default_true")]
    pub(crate) git_integration_enabled: bool,
    #[serde(default = "default_diff_view_mode")]
    pub(crate) diff_view_mode: String,
    #[serde(default = "default_true")]
    pub(crate) diff_show_commits: bool,
    /// Diff panes soft-wrap long lines instead of ellipsising them.
    #[serde(default)]
    pub(crate) diff_wrap: bool,
    /// Reduce motion: animations snap, hover fades and caret blink
    /// hold still (Settings → Appearance → Accessibility).
    #[serde(default)]
    pub(crate) reduce_motion: bool,
    /// Follow the OS accent colour (Settings → Appearance).
    #[serde(default)]
    pub(crate) use_system_accent: bool,
    /// Custom app icon path; empty = packaged icon.
    #[serde(default)]
    pub(crate) custom_icon: String,
    /// Settings opens in its own window instead of the modal
    /// (Settings -> Appearance -> Platform).
    #[serde(default)]
    pub(crate) settings_in_window: bool,
    /// Window frame style id (`mindvault`/`native`, see
    /// `settings::WindowFrameStyle`).
    #[serde(default = "default_window_frame")]
    pub(crate) window_frame: String,
    /// Hold-Ctrl/Cmd which-key shortcut hints. On by default.
    #[serde(default = "default_true")]
    pub(crate) whichkey_hints: bool,
    #[serde(default)]
    pub(crate) pdf: PersistedPdfState,
    /// Hotkey overrides: command id -> canonical chord (`""` = unbound).
    /// See `commands.rs`; missing entries use the registry default.
    #[serde(default)]
    pub(crate) hotkey_overrides: std::collections::BTreeMap<String, String>,
    /// Named hotkey profiles (Settings → Migration): saved override
    /// sets the user can switch between and export. The active
    /// profile's set is mirrored into `hotkey_overrides` above.
    #[serde(default)]
    pub(crate) hotkey_profiles: Vec<crate::obsidian_import::HotkeyProfile>,
    #[serde(default)]
    pub(crate) active_hotkey_profile: Option<String>,
    /// Command ids pinned to the ribbon, in ribbon order. Legacy
    /// mirror of `commander.ribbon`, kept for downgrade.
    #[serde(default)]
    pub(crate) pinned_commands: Vec<String>,
    /// Commander pins (ribbon/titlebar/statusbar/palette) + macros.
    #[serde(default)]
    pub(crate) commander: crate::commands::Commander,
    /// Formatting toolbar above the editor; on by default.
    #[serde(default = "default_true")]
    pub(crate) formatting_toolbar: bool,
    /// Live custom-theme overrides on top of `theme_name` (see
    /// `themes.rs`). Global like the theme itself, so a saved theme
    /// is available in every vault.
    #[serde(default)]
    pub(crate) custom_theme: crate::themes::CustomTheme,
    /// Named saved themes, in save order.
    #[serde(default)]
    pub(crate) saved_themes: Vec<crate::themes::CustomTheme>,
    /// Name of the saved theme the live overrides came from, if any.
    /// Editing any control clears it (the overrides no longer match).
    #[serde(default)]
    pub(crate) active_custom_theme: Option<String>,
    /// Active user-theme file id (`vault:<name>` / `global:<name>`,
    /// see `user_themes.rs`), if a file theme is enabled. Its
    /// overrides are also copied into `custom_theme`, so a missing
    /// file degrades to those overrides instead of a reset.
    #[serde(default)]
    pub(crate) active_user_theme: Option<String>,
    /// Enabled CSS-snippet ids (`vault:<name>` / `global:<name>`),
    /// in enable order; application order is alphabetical by name.
    #[serde(default)]
    pub(crate) enabled_snippets: Vec<String>,
    /// Editor/reading/monospace font family + size and the zoom
    /// adjustment (see `fonts.rs`). Global like the theme.
    /// `None` in state files from before font settings existed:
    /// restore migrates those from the custom-theme font size so
    /// the document keeps the size it had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fonts: Option<crate::fonts::FontSettings>,
    /// Interface chrome (Settings -> Appearance): ribbon rail and
    /// the note header row. On by default.
    #[serde(default = "default_true")]
    pub(crate) show_ribbon: bool,
    #[serde(default = "default_true")]
    pub(crate) show_tab_title_bar: bool,
    /// Editor defaults (Settings -> Editor), choice ids from
    /// `settings.rs`.
    #[serde(default = "default_default_view")]
    pub(crate) default_view: String,
    #[serde(default = "default_default_editing_mode")]
    pub(crate) default_editing_mode: String,
    #[serde(default = "default_true")]
    pub(crate) inline_title: bool,
    #[serde(default = "default_properties_display")]
    pub(crate) properties_in_document: String,
    #[serde(default = "default_true")]
    pub(crate) show_editing_mode_status: bool,
    /// Link writing (Settings -> Files & links).
    #[serde(default = "default_true")]
    pub(crate) use_wikilinks: bool,
    #[serde(default = "default_link_path_style")]
    pub(crate) link_path_style: String,
    /// Slow-startup notice (Settings -> General).
    #[serde(default = "default_true")]
    pub(crate) notify_slow_startup: bool,
    /// Auto-update check on startup + every 6h (Settings ->
    /// General). On by default; installing always needs a click.
    #[serde(default = "default_true")]
    pub(crate) auto_update_check: bool,
    /// Update source/frequency/custom feed + last check
    /// (Settings -> Updates). Global, write-through.
    #[serde(default = "default_update_source")]
    pub(crate) update_source: String,
    #[serde(default)]
    pub(crate) update_custom_url: String,
    #[serde(default = "default_update_frequency")]
    pub(crate) update_frequency: String,
    #[serde(default)]
    pub(crate) update_last_checked: i64,
    #[serde(default)]
    pub(crate) update_last_result: String,
    #[serde(default)]
    pub(crate) update_etag: String,
    #[serde(default)]
    pub(crate) update_cached_feed: String,
    /// Opt-in local crash log (Settings -> General -> Advanced).
    /// Off by default; local file only, never uploaded.
    #[serde(default)]
    pub(crate) crash_reporting: bool,
    /// Interface language id (`system`/`en`/`bn`/`es`/`de`,
    /// Settings -> General; see `i18n.rs`).
    #[serde(default = "default_locale")]
    pub(crate) locale: String,
    /// Core plugin ids turned off (Settings -> Core plugins).
    #[serde(default)]
    pub(crate) core_disabled: Vec<String>,
    /// Canvas behaviour (Settings -> Canvas).
    #[serde(default = "default_true")]
    pub(crate) canvas_snap_objects: bool,
    #[serde(default = "default_canvas_card_names")]
    pub(crate) canvas_card_names: String,
    #[serde(default)]
    pub(crate) canvas_zoom_threshold: u8,
    /// AI panel (Settings -> AI; see `ai.rs`): master switch, endpoint
    /// and model. Global, off by default. The API key is NOT here —
    /// it lives in the OS keychain (`secrets::ai_username`).
    #[serde(default)]
    pub(crate) ai_enabled: bool,
    #[serde(default = "default_ai_endpoint")]
    pub(crate) ai_endpoint: String,
    #[serde(default = "default_ai_model")]
    pub(crate) ai_model: String,
    /// Expanded mermaid viewer background: theme|transparent|white|dark.
    #[serde(default = "default_mermaid_background")]
    pub(crate) mermaid_background: String,
    /// Name this device shows to LAN-sync peers (Settings -> Sync;
    /// see `lan_sync.rs`). Empty = hostname default at runtime.
    #[serde(default)]
    pub(crate) lan_device_name: String,
}

fn default_mermaid_background() -> String {
    "theme".to_string()
}

impl Default for GlobalState {
    fn default() -> Self {
        Self {
            vault_path: None,
            recent_vaults: Vec::new(),
            readable_line_length: false,
            editor_alignment: default_editor_alignment(),
            editor_defaults_version: EDITOR_DEFAULTS_VERSION,
            focus_mode: false,
            line_numbers: false,
            render_math: true,
            fold_heading: true,
            fold_indent: true,
            show_indent_guides: true,
            vim_enabled: false,
            show_stats: false,
            search_show_context: true,
            search_sort_title: false,
            local_ai_enabled: true,
            spellcheck_enabled: true,
            suggest_min_chars: default_suggest_min_chars(),
            suggest_opacity: default_suggest_opacity(),
            suggest_source_vault: true,
            suggest_source_dictionary: true,
            suggest_source_next_word: true,
            suggest_source_spell: true,
            indent_use_tabs: true,
            indent_tab_width: default_tab_width(),
            auto_pair: true,
            strict_line_breaks: false,
            page_preview_enabled: true,
            page_preview_require_ctrl: false,
            page_preview_delay_ms: default_page_preview_delay_ms(),
            backlinks_in_document: false,
            web_ctrl_click_viewer: true,
            link_previews_enabled: true,
            export_embed_images: true,
            export_include_title: true,
            export_open_site: true,
            publish_theme: default_publish_theme(),
            publish_scope: default_publish_scope(),
            publish_open_preview: true,
            spellcheck_dictionary: default_spellcheck_dictionary(),
            word_goal: 0,
            date_format: default_date_format(),
            time_format: default_time_format(),
            datetime_format: default_datetime_format(),
            emoji_picker_enabled: true,
            glass_opacity: default_glass_opacity(),
            corner_curve: default_corner_curve(),
            theme_name: None,
            autosave_enabled: true,
            git_integration_enabled: true,
            diff_view_mode: default_diff_view_mode(),
            diff_show_commits: true,
            diff_wrap: false,
            reduce_motion: false,
            use_system_accent: false,
            custom_icon: String::new(),
            settings_in_window: false,
            window_frame: default_window_frame(),
            whichkey_hints: true,
            pdf: PersistedPdfState::default(),
            hotkey_overrides: std::collections::BTreeMap::new(),
            hotkey_profiles: Vec::new(),
            active_hotkey_profile: None,
            pinned_commands: Vec::new(),
            commander: crate::commands::Commander::default(),
            formatting_toolbar: true,
            custom_theme: crate::themes::CustomTheme::default(),
            saved_themes: Vec::new(),
            active_custom_theme: None,
            active_user_theme: None,
            enabled_snippets: Vec::new(),
            fonts: None,
            show_ribbon: true,
            show_tab_title_bar: true,
            default_view: default_default_view(),
            default_editing_mode: default_default_editing_mode(),
            inline_title: true,
            properties_in_document: default_properties_display(),
            show_editing_mode_status: true,
            use_wikilinks: true,
            link_path_style: default_link_path_style(),
            notify_slow_startup: true,
            auto_update_check: true,
            update_source: default_update_source(),
            update_custom_url: String::new(),
            update_frequency: default_update_frequency(),
            update_last_checked: 0,
            update_last_result: String::new(),
            update_etag: String::new(),
            update_cached_feed: String::new(),
            crash_reporting: false,
            locale: default_locale(),
            core_disabled: Vec::new(),
            canvas_snap_objects: true,
            canvas_card_names: default_canvas_card_names(),
            canvas_zoom_threshold: 0,
            ai_enabled: false,
            ai_endpoint: default_ai_endpoint(),
            ai_model: default_ai_model(),
            mermaid_background: default_mermaid_background(),
            lan_device_name: String::new(),
        }
    }
}

/// Vault-scoped state: `<vault>/.mindvault/state.json`.
///
/// `expanded`, `bookmarked`, `active_note`, and `open_tabs` hold
/// vault-relative paths (legacy absolute paths are still understood on
/// load and rewritten relative on the next save). Also deserializes from
/// the legacy flat global file, which is how migration reads it.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct VaultState {
    /// Only present when parsed out of a legacy global state file, where
    /// it records which vault the vault-scoped fields belong to. Never
    /// written into `.mindvault/state.json`: the file's location already
    /// says which vault it is, and a stale absolute path would break
    /// when the vault folder moves.
    #[serde(default, skip_serializing)]
    pub(crate) vault_path: Option<String>,
    #[serde(default)]
    pub(crate) expanded: Vec<String>,
    /// Legacy file bookmarks (note paths). Mirrored from
    /// `bookmarks` on save for downgrade compatibility; on load any
    /// path not yet in `bookmarks` is migrated into it losslessly.
    #[serde(default)]
    pub(crate) bookmarked: Vec<String>,
    /// Bookmarks++ store: files, headings, blocks, searches, folders
    /// and groups (see `bookmarks.rs`). Per vault, write-through.
    #[serde(default)]
    pub(crate) bookmarks: crate::bookmarks::BookmarkStore,
    #[serde(default)]
    pub(crate) active_note: Option<String>,
    #[serde(default)]
    pub(crate) open_tabs: Vec<String>,
    #[serde(default = "default_true")]
    pub(crate) left_open: bool,
    #[serde(default = "default_left_width")]
    pub(crate) left_width: f32,
    #[serde(default)]
    pub(crate) left_view: Option<String>,
    #[serde(default = "default_true")]
    pub(crate) right_open: bool,
    #[serde(default = "default_right_width")]
    pub(crate) right_width: f32,
    #[serde(default)]
    pub(crate) right_tab: Option<String>,
    #[serde(default)]
    pub(crate) sort_alpha: bool,
    /// Explorer sort mode id (`name-asc` / `name-desc` / `manual`,
    /// see `explorer_ops::SortMode`). `None` in state files from
    /// before sort modes: restore falls back to `sort_alpha`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) explorer_sort: Option<String>,
    /// Explorer presentation id (`tree` / `navigator`, see
    /// `explorer_ops::ExplorerMode`). `None` in older state files:
    /// restore falls back to the tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) explorer_mode: Option<String>,
    /// Manual explorer order: vault-relative keys in the user's
    /// order (see `explorer_ops::manual_reorder`).
    #[serde(default)]
    pub(crate) explorer_manual_order: Vec<String>,
    /// Show files MindVault cannot open itself (archives, unknown
    /// types) in the explorer. On by default, as the explorer has
    /// always listed every file.
    #[serde(default = "default_true")]
    pub(crate) show_unsupported_files: bool,
    /// Reveal the active file in the explorer whenever it changes
    /// (expand its folders, move the tree cursor). Off by default.
    #[serde(default)]
    pub(crate) auto_reveal_active_file: bool,
    /// Excluded-file patterns for this vault (see
    /// `explorer_ops::is_excluded`): matching files are hidden from
    /// the explorer and left out of the index and search.
    #[serde(default)]
    pub(crate) excluded_files: Vec<String>,
    /// Attachments folder, vault-relative (or absolute). `None` means
    /// the default `attachments/` inside the vault.
    #[serde(default)]
    pub(crate) attachments_folder: Option<String>,
    /// Templates folder, vault-relative (or absolute). `None` means
    /// the default `Templates/` inside the vault.
    #[serde(default)]
    pub(crate) templates_folder: Option<String>,
    /// Whether dynamic templates may run shell commands through
    /// `tp.system.command` (see `templater.rs`). Off by default and
    /// per vault: enabling it trusts every template in this vault
    /// with the user's shell, so it never carries across vaults.
    #[serde(default)]
    pub(crate) templater_allow_execution: bool,
    /// Drawings folder, vault-relative. `None` means the default
    /// `Excalidraw/` inside the vault.
    #[serde(default)]
    pub(crate) drawings_folder: Option<String>,
    /// Daily/weekly/monthly/quarterly/yearly note configuration
    /// (enabled, folder, filename format, template per period).
    #[serde(default)]
    pub(crate) periodic: crate::periodic::PeriodicConfig,
    /// Auto-saved live layout: split panes (per-pane tabs, axis,
    /// ratio, focus) plus sidebars. Written through on every layout
    /// change; `open_tabs`/`active_note` above mirror the focused
    /// pane for older builds. `None` in state files from before
    /// split panes existed.
    #[serde(default)]
    pub(crate) layout: Option<crate::layout::Layout>,
    /// Named workspaces saved in this vault (see `layout.rs`).
    #[serde(default)]
    pub(crate) workspaces: Vec<crate::layout::Workspace>,
    /// The workspace last saved or loaded, if any.
    #[serde(default)]
    pub(crate) active_workspace: Option<String>,
    /// MCP server capabilities for this vault (off by default; see
    /// [`McpSettings`]). Written through immediately when toggled in
    /// Settings, and re-read by a running `mindvault-mcp` on every
    /// request, so revoking access takes effect at once.
    #[serde(default)]
    pub(crate) mcp: McpSettings,
    /// Graph pane settings (filters, groups, forces, display) for
    /// this vault; written through on every graph control change.
    #[serde(default)]
    pub(crate) graph: crate::graph::GraphSettings,
    /// Visual surfaces (slides speaker default, mind-map wikilinks);
    /// written through on every toggle (see `visual.rs`).
    #[serde(default)]
    pub(crate) visual: crate::visual::VisualSettings,
    /// Iconize assignments: vault-relative path -> icon/colour
    /// (see `iconize.rs`).
    #[serde(default)]
    pub(crate) file_icons: crate::iconize::IconMap,
    /// Integrated terminal panel: open + height (the shells are
    /// session state, never restored).
    /// Git auto-commit for this vault (off by default; see `git.rs`).
    /// Per vault like MCP: opting one vault in never commits another.
    #[serde(default)]
    pub(crate) git_auto_commit: crate::git::GitAutoCommitSettings,
    /// Sync settings for this vault (git sync + WebDAV/S3 target;
    /// off by default, secret in OS keychain only — see `sync.rs`).
    #[serde(default)]
    pub(crate) sync: crate::sync::SyncSettings,
    /// LAN sync for this vault (Settings -> Sync; see
    /// `lan_sync.rs`). Per vault and off by default, like MCP:
    /// enabling serves this vault on the local network, and the
    /// choice never carries into another vault.
    #[serde(default)]
    pub(crate) lan_sync_enabled: bool,
    #[serde(default)]
    pub(crate) terminal_open: bool,
    #[serde(default = "default_terminal_height")]
    pub(crate) terminal_height: f32,
    /// Linter rules for this vault (see `linter.rs`); format-on-save
    /// is opt-in and off by default. Written through on every
    /// Settings → Linter change.
    #[serde(default)]
    pub(crate) linter: crate::linter::LinterConfig,
    /// Plugin host decisions for this vault: safe mode, per-plugin
    /// enable + permission grants, and plugin settings data (see
    /// `plugins.rs` / `context/plugin-api.md`). All off by default;
    /// written through immediately on every Settings → Plugins change.
    #[serde(default)]
    pub(crate) plugins: crate::plugins::PluginVaultSettings,
    /// Folded sections per note, vault-relative path -> roots (see
    /// `folding.rs`). Written through on every fold change.
    #[serde(default)]
    pub(crate) folds: crate::folding::FoldMap,
    /// Spellcheck ignore list for this vault (see `spellcheck.rs`):
    /// words the user chose to ignore here. Per vault on purpose —
    /// ignoring a name in one vault never silences it in another.
    #[serde(default)]
    pub(crate) spellcheck_ignored: Vec<String>,
    /// Files opened through the quick switcher, most recent first,
    /// vault-relative. Written through on every switcher open; the
    /// switcher's empty-query list leads with these.
    #[serde(default)]
    pub(crate) recent_files: Vec<String>,
    /// Files & links behaviour for this vault (Settings ->
    /// Files & links), choice ids from `settings.rs`.
    #[serde(default = "default_true")]
    pub(crate) confirm_before_delete: bool,
    #[serde(default = "default_delete_attachments")]
    pub(crate) delete_attachments: String,
    #[serde(default = "default_true")]
    pub(crate) always_focus_new_tabs: bool,
    #[serde(default = "default_default_file_to_open")]
    pub(crate) default_file_to_open: String,
    #[serde(default = "default_new_notes_location")]
    pub(crate) new_notes_location: String,
    #[serde(default)]
    pub(crate) new_notes_folder: String,
    #[serde(default)]
    pub(crate) canvas_folder: String,
    #[serde(default = "default_true")]
    pub(crate) auto_update_links: bool,
    /// Built-in plugins turned off in this vault (see
    /// `builtin_plugins.rs`). `None` in state files from before
    /// per-vault plugins: restore seeds from the legacy global
    /// list, then the next save writes it here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) core_disabled: Option<Vec<String>>,
    /// Per-vault built-in plugin tweaks (`"<plugin>.<key>"`).
    #[serde(default)]
    pub(crate) plugin_settings: std::collections::BTreeMap<String, bool>,
    /// User order of the movable ribbon plugins (see
    /// `builtin_plugins::sanitize_order`); empty = default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) plugin_order: Vec<String>,
}

impl Default for VaultState {
    fn default() -> Self {
        Self {
            vault_path: None,
            expanded: Vec::new(),
            bookmarked: Vec::new(),
            bookmarks: crate::bookmarks::BookmarkStore::default(),
            active_note: None,
            open_tabs: Vec::new(),
            left_open: true,
            left_width: default_left_width(),
            left_view: None,
            right_open: true,
            right_width: default_right_width(),
            right_tab: None,
            sort_alpha: false,
            explorer_sort: None,
            explorer_mode: None,
            explorer_manual_order: Vec::new(),
            show_unsupported_files: true,
            auto_reveal_active_file: false,
            excluded_files: Vec::new(),
            attachments_folder: None,
            templates_folder: None,
            templater_allow_execution: false,
            drawings_folder: None,
            periodic: crate::periodic::PeriodicConfig::default(),
            layout: None,
            workspaces: Vec::new(),
            active_workspace: None,
            mcp: McpSettings::default(),
            graph: crate::graph::GraphSettings::default(),
            visual: crate::visual::VisualSettings::default(),
            file_icons: crate::iconize::IconMap::new(),
            git_auto_commit: crate::git::GitAutoCommitSettings::default(),
            sync: crate::sync::SyncSettings::default(),
            lan_sync_enabled: false,
            terminal_open: false,
            terminal_height: default_terminal_height(),
            linter: crate::linter::LinterConfig::default(),
            plugins: crate::plugins::PluginVaultSettings::default(),
            folds: crate::folding::FoldMap::new(),
            spellcheck_ignored: Vec::new(),
            recent_files: Vec::new(),
            confirm_before_delete: true,
            delete_attachments: default_delete_attachments(),
            always_focus_new_tabs: true,
            default_file_to_open: default_default_file_to_open(),
            new_notes_location: default_new_notes_location(),
            new_notes_folder: String::new(),
            canvas_folder: String::new(),
            auto_update_links: true,
            core_disabled: None,
            plugin_settings: std::collections::BTreeMap::new(),
            plugin_order: Vec::new(),
        }
    }
}

impl VaultState {
    /// Rewrite any absolute paths under `vault` to vault-relative ones,
    /// so a migrated copy travels with the vault folder.
    pub(crate) fn relativize_paths(&mut self, vault: &Path) {
        let relativize = |stored: &str| relativize(vault, Path::new(stored));
        self.expanded = self.expanded.iter().map(|p| relativize(p)).collect();
        self.bookmarked = self.bookmarked.iter().map(|p| relativize(p)).collect();
        self.bookmarks.relativize(vault);
        self.open_tabs = self.open_tabs.iter().map(|p| relativize(p)).collect();
        self.recent_files = self.recent_files.iter().map(|p| relativize(p)).collect();
        self.active_note = self.active_note.as_deref().map(relativize);
        let relativize_layout = |layout: &mut crate::layout::Layout| {
            for pane in std::iter::once(&mut layout.first).chain(layout.second.iter_mut()) {
                pane.tabs = pane.tabs.iter().map(|p| relativize(p)).collect();
                pane.active = pane.active.as_deref().map(relativize);
                pane.pinned = pane.pinned.iter().map(|p| relativize(p)).collect();
                pane.group_assignments = std::mem::take(&mut pane.group_assignments)
                    .into_iter()
                    .map(|(tab, group)| (relativize(&tab), group))
                    .collect();
            }
        };
        if let Some(layout) = &mut self.layout {
            relativize_layout(layout);
        }
        for workspace in &mut self.workspaces {
            relativize_layout(&mut workspace.layout);
        }
        self.folds = std::mem::take(&mut self.folds)
            .into_iter()
            .map(|(path, folds)| (relativize(&path), folds))
            .collect();
    }
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct PersistedPdfState {
    #[serde(default)]
    pub(crate) theme: Option<String>,
    #[serde(default)]
    pub(crate) page_size: Option<String>,
    #[serde(default)]
    pub(crate) orientation: Option<String>,
    #[serde(default)]
    pub(crate) align: Option<String>,
    #[serde(default)]
    pub(crate) toc: bool,
    #[serde(default)]
    pub(crate) body_font: Option<String>,
    #[serde(default)]
    pub(crate) code_font: Option<String>,
    #[serde(default)]
    pub(crate) font_size: Option<String>,
    #[serde(default)]
    pub(crate) line_height: Option<String>,
    #[serde(default)]
    pub(crate) margin_top: Option<String>,
    #[serde(default)]
    pub(crate) margin_right: Option<String>,
    #[serde(default)]
    pub(crate) margin_bottom: Option<String>,
    #[serde(default)]
    pub(crate) margin_left: Option<String>,
    /// Last template preset applied (label), batch scope and mode.
    #[serde(default)]
    pub(crate) preset: Option<String>,
    #[serde(default)]
    pub(crate) batch_scope: Option<String>,
    #[serde(default)]
    pub(crate) batch_mode: Option<String>,
    /// Florilegium margin settings, pipe-encoded (pdf_florilegium).
    #[serde(default)]
    pub(crate) florilegium: Option<String>,
    /// Watermark / page numbers / page background, pipe-encoded
    /// (pdf_watermark).
    #[serde(default)]
    pub(crate) watermark: Option<String>,
    #[serde(default)]
    pub(crate) page_numbers: Option<String>,
    #[serde(default)]
    pub(crate) background: Option<String>,
}

/// MCP server capability toggles for one vault (see `mcp.rs` and
/// `docs/mcp.md`). Both default off: an MCP client can do nothing
/// until the user enables the server for this vault in Settings, and
/// write tools stay hidden/refused until write access is separately
/// switched on. Per-vault on purpose — enabling one vault never
/// exposes another, and the server process only ever sees the vault
/// folder it was launched with.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct McpSettings {
    /// Master switch: `mindvault-mcp` refuses to serve this vault
    /// while this is off. This is the *read* tier.
    #[serde(default)]
    pub(crate) enabled: bool,
    /// Write tier: create/update notes, tasks, todo cards, exports,
    /// open notes in the GUI. Only meaningful with `enabled`.
    #[serde(default)]
    pub(crate) allow_write: bool,
    /// Destructive tier: delete (to trash), rename/move, git commit.
    /// Separate from write so an agent that may edit cannot delete.
    #[serde(default)]
    pub(crate) allow_destructive: bool,
    /// Admin tier: settings write, executing any app command in the
    /// running GUI, update check. The "control the entire app" tier.
    #[serde(default)]
    pub(crate) allow_admin: bool,
    /// SHA-256 hex of the optional access token. When set, the client
    /// must present the token via the `MINDVAULT_MCP_TOKEN`
    /// environment variable in its server config; the plaintext is
    /// shown once in Settings when generated and never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) token_hash: Option<String>,
}

impl McpSettings {
    /// Whether write tools may run right now.
    pub(crate) fn can_write(&self) -> bool {
        self.enabled && self.allow_write
    }

    pub(crate) fn can_destructive(&self) -> bool {
        self.enabled && self.allow_destructive
    }

    pub(crate) fn can_admin(&self) -> bool {
        self.enabled && self.allow_admin
    }
}

fn default_glass_opacity() -> u8 {
    65
}
fn default_corner_curve() -> String {
    "g2".to_string()
}
fn default_diff_view_mode() -> String {
    "split".to_string()
}
fn default_locale() -> String {
    "system".to_string()
}

fn default_update_source() -> String {
    "github".to_string()
}

fn default_update_frequency() -> String {
    "6h".to_string()
}

fn default_window_frame() -> String {
    "mindvault".to_string()
}

fn default_true() -> bool {
    true
}

/// Current editor-defaults version (left alignment, line numbers
/// off). Bump only with a new one-time defaults migration.
pub(crate) const EDITOR_DEFAULTS_VERSION: u32 = 3;

fn default_editor_alignment() -> String {
    "left".to_string()
}

impl GlobalState {
    /// One-time editor-defaults migration (MD 2026-12-23): state
    /// written before `editor_defaults_version` existed carries no
    /// explicit-choice marker — readable-on may be the spacing
    /// branch's default and line-numbers-on was the old default —
    /// so apply the new defaults once (left, numbers off; readable
    /// width itself is kept). Afterwards the version marker makes
    /// every later choice, centred or numbers-on included, stick.
    pub(crate) fn migrate_editor_defaults(&mut self) {
        if self.editor_defaults_version < 1 {
            self.editor_alignment = default_editor_alignment();
            self.line_numbers = false;
            self.readable_line_length = false;
        } else if self.editor_defaults_version < 2 && self.editor_alignment != "centered" {
            // v2 (MD 21:21): expand to full width unless the user
            // deliberately chose the centred readable column.
            self.readable_line_length = false;
        }
        if self.editor_defaults_version < 3 {
            // v3 (MD 2026-12-24): font sizes pinned at the old
            // legacy-migration default (13/13/11.5) were never a
            // choice and kept every face off Obsidian's 16pt/1.5
            // line height; move exactly that triple to 16/16/14.
            // Any other sizes are deliberate and stay. The marker
            // bump below makes a later re-pick of 13/13/11.5 stick.
            if let Some(fonts) = &mut self.fonts {
                fonts.migrate_legacy_default_sizes();
            }
        }
        self.editor_defaults_version = EDITOR_DEFAULTS_VERSION;
        if self.editor_alignment != "centered" {
            self.editor_alignment = default_editor_alignment();
        }
    }
}

fn default_publish_theme() -> String {
    "auto".to_string()
}

fn default_publish_scope() -> String {
    "all".to_string()
}

fn default_default_view() -> String {
    "editing".to_string()
}
fn default_default_editing_mode() -> String {
    // The block editor. A stored legacy "live-preview" (the
    // pre-split name of this face) is read back as Blocks by
    // `DefaultEditingMode::from_id` and rewritten as "blocks" on
    // the next persist; true Live preview stores as "live".
    "blocks".to_string()
}
fn default_properties_display() -> String {
    "visible".to_string()
}
fn default_link_path_style() -> String {
    "shortest".to_string()
}
fn default_canvas_card_names() -> String {
    "always".to_string()
}

fn default_ai_endpoint() -> String {
    crate::ai::AiSettings::default().endpoint
}

fn default_ai_model() -> String {
    crate::ai::AiSettings::default().model
}
fn default_delete_attachments() -> String {
    "ask".to_string()
}
fn default_default_file_to_open() -> String {
    "last-opened".to_string()
}
fn default_new_notes_location() -> String {
    "vault-root".to_string()
}

fn default_tab_width() -> u8 {
    4
}

fn default_suggest_min_chars() -> u8 {
    3
}

fn default_suggest_opacity() -> u8 {
    45
}

fn default_page_preview_delay_ms() -> u64 {
    crate::link_intel::PREVIEW_BASE_DELAY_MS
}
fn default_spellcheck_dictionary() -> String {
    crate::spellcheck::DictionaryKind::default()
        .id()
        .to_string()
}

fn default_date_format() -> String {
    crate::writing::DEFAULT_DATE_FORMAT.to_string()
}

fn default_time_format() -> String {
    crate::writing::DEFAULT_TIME_FORMAT.to_string()
}

fn default_datetime_format() -> String {
    crate::writing::DEFAULT_DATETIME_FORMAT.to_string()
}
fn default_left_width() -> f32 {
    342.0
}
fn default_right_width() -> f32 {
    250.0
}
fn default_terminal_height() -> f32 {
    crate::terminal_panel::DEFAULT_HEIGHT
}

// ---- paths ----------------------------------------------------------------

/// `~/.config/mindvault/state.json` for a given home directory
/// (the Unix location; see `platform::config_dir`).
pub(crate) fn global_state_file_in(home: &Path) -> PathBuf {
    home.join(".config").join("mindvault").join("state.json")
}

/// The global state file for the current user: `%APPDATA%\MindVault`
/// on Windows, `~/.config/mindvault` elsewhere. `None` only when no
/// home/config location can be determined at all.
pub(crate) fn global_state_file() -> Option<PathBuf> {
    crate::platform::config_dir().map(|dir| dir.join("state.json"))
}

/// Where the global state file may live for a given home: the
/// platform config dir (when `home` is the real home) and the Unix
/// `~/.config` spelling. The CLI reads through this so a state file
/// written by the app on Windows (`%APPDATA%`) is found, while
/// injected-home tests still read only under their fixture home.
pub(crate) fn global_state_candidates(home: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if crate::platform::home_dir().as_deref() == Some(home)
        && let Some(file) = global_state_file()
    {
        candidates.push(file);
    }
    let unix = global_state_file_in(home);
    if !candidates.contains(&unix) {
        candidates.push(unix);
    }
    candidates
}

/// `<vault>/.mindvault`.
pub(crate) fn vault_config_dir(vault: &Path) -> PathBuf {
    vault.join(CONFIG_DIR_NAME)
}

/// `<vault>/.mindvault/state.json`.
pub(crate) fn vault_state_file(vault: &Path) -> PathBuf {
    vault_config_dir(vault).join(VAULT_STATE_FILE)
}

/// True for the config directory's name (any case), for skip-lists.
pub(crate) fn is_config_dir_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(CONFIG_DIR_NAME)
}

/// True when `path` is the vault's config directory or inside it.
#[allow(dead_code)] // foundation API: recovery/snapshot code checks paths against it
pub(crate) fn is_in_config_dir(vault: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(vault) else {
        return false;
    };
    matches!(
        relative.components().next(),
        Some(Component::Normal(name)) if name.to_str().is_some_and(is_config_dir_name)
    )
}

/// Store `path` relative to `vault` when it lives inside it; absolute
/// otherwise (a path outside the vault cannot be made relative safely).
pub(crate) fn relativize(vault: &Path, path: &Path) -> String {
    match path.strip_prefix(vault) {
        Ok(relative) if !relative.as_os_str().is_empty() => relative.to_string_lossy().to_string(),
        _ => path.to_string_lossy().to_string(),
    }
}

/// Resolve a stored path: absolute paths (legacy state) pass through,
/// relative ones are taken from the vault root.
pub(crate) fn resolve_stored_path(vault: &Path, stored: &str) -> PathBuf {
    let path = Path::new(stored);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        vault.join(path)
    }
}

/// The vault's attachments directory, honoring its configured folder.
#[cfg(test)]
pub(crate) fn attachments_dir(vault: &Path, state: &VaultState) -> PathBuf {
    match state.attachments_folder.as_deref() {
        Some(folder) if !folder.trim().is_empty() => resolve_stored_path(vault, folder),
        _ => vault.join(DEFAULT_ATTACHMENTS_FOLDER),
    }
}

// ---- load / save ------------------------------------------------------------

/// Largest state file that will be parsed. Real state is kilobytes;
/// the cap keeps a hostile or runaway `state.json` (gigabytes of
/// "JSON") from OOMing startup. Oversized counts as corrupt: the
/// vault loader renames it aside, the global loader does too.
pub(crate) const MAX_STATE_BYTES: u64 = 16 * 1024 * 1024;

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    if std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0) > MAX_STATE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if let Ok(value) = serde_json::from_slice::<T>(&bytes) {
        return Some(value);
    }
    // Salvage: one field with the wrong type (hand-edited state, a
    // downgrade, partial corruption) must not reset every other
    // setting. For an all-defaultable struct, test each top-level
    // field on its own and drop only the ones that do not parse.
    let mut object = match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(serde_json::Value::Object(object)) => object,
        _ => return None,
    };
    // Only salvage shapes that deserialize from `{}` (every field
    // defaultable); anything else keeps the strict behaviour.
    serde_json::from_value::<T>(serde_json::Value::Object(Default::default())).ok()?;
    let bad_keys: Vec<String> = object
        .iter()
        .filter(|(key, value)| {
            let single = serde_json::Value::Object(
                [(key.to_string(), (*value).clone())].into_iter().collect(),
            );
            serde_json::from_value::<T>(single).is_err()
        })
        .map(|(key, _)| key.clone())
        .collect();
    if bad_keys.is_empty() {
        return None;
    }
    for key in bad_keys {
        object.remove(&key);
    }
    serde_json::from_value::<T>(serde_json::Value::Object(object)).ok()
}

fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(value)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    // Write-through is called on every settings change, including
    // per-tick drags (sidebar widths, glass opacity): skip the write
    // when the serialized state is byte-identical to what this
    // process last wrote there and the file is still present.
    if last_written(path).as_deref() == Some(json.as_slice()) && path.exists() {
        return Ok(());
    }
    // Atomic so a crash cannot leave a truncated state file.
    crate::save::atomic_write_bytes(path, &json)?;
    remember_written(path, json);
    Ok(())
}

/// Last bytes this process wrote per state file, for [`write_json`]'s
/// no-op dedup. Process-local only; a fresh launch always writes.
fn last_written(path: &Path) -> Option<Vec<u8>> {
    written_cache()
        .lock()
        .ok()
        .and_then(|cache| cache.get(path).cloned())
}

/// Distinct state files whose last-written bytes are remembered for
/// dedup. One global file plus one per vault; a session that opens
/// many vaults must not retain every vault's state bytes forever.
/// Eviction is clear-all (like the other render caches): the cost is
/// one redundant write per file, never correctness.
const MAX_REMEMBERED_WRITES: usize = 16;

fn remember_written(path: &Path, json: Vec<u8>) {
    if let Ok(mut cache) = written_cache().lock() {
        if cache.len() >= MAX_REMEMBERED_WRITES && !cache.contains_key(path) {
            cache.clear();
        }
        cache.insert(path.to_path_buf(), json);
    }
}

fn written_cache() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, Vec<u8>>> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, Vec<u8>>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Load the global state; defaults when missing. A present but
/// unparseable/oversized file is renamed aside first (like the vault
/// file), so the next persist cannot silently overwrite the only
/// copy of the user's settings — it stays recoverable as
/// `state.json.bak*`.
pub(crate) fn load_global() -> GlobalState {
    match global_state_file() {
        Some(path) => load_global_from(&path),
        None => GlobalState::default(),
    }
}

fn load_global_from(path: &Path) -> GlobalState {
    if let Some(mut state) = read_json::<GlobalState>(path) {
        // Bound hostile/runaway collections: a state file within the
        // byte cap can still claim 500k recent vaults or pinned
        // commands, and restore walks all of them.
        state.recent_vaults.truncate(MAX_RECENT_VAULTS);
        state.pinned_commands.truncate(256);
        state.commander.ribbon.truncate(256);
        state.commander.titlebar.truncate(256);
        state.commander.statusbar.truncate(256);
        state.commander.palette.truncate(256);
        state.commander.macros.truncate(256);
        state.saved_themes.truncate(256);
        state.enabled_snippets.truncate(256);
        // Default-theme rename migration: saved names from before
        // the rename resolve to the same palette under the new
        // name (see `themes::canonical_theme_name`); rewriting
        // here means the next persist stores only the new name.
        if let Some(name) = &state.theme_name {
            state.theme_name = Some(crate::themes::canonical_theme_name(name));
        }
        state.custom_theme.base_theme =
            crate::themes::canonical_theme_name(&state.custom_theme.base_theme);
        for saved in &mut state.saved_themes {
            saved.base_theme = crate::themes::canonical_theme_name(&saved.base_theme);
        }
        state.migrate_editor_defaults();
        if state.hotkey_overrides.len() > 1024 {
            state.hotkey_overrides = state.hotkey_overrides.into_iter().take(1024).collect();
        }
        return state;
    }
    if path.exists() {
        backup_corrupt_file(path);
    }
    GlobalState::default()
}

/// Persist the global state. This runs from `&self` persist paths
/// all over the app, so it cannot raise a notice itself; a failure
/// is logged (Settings -> About -> Diagnostics shows the log) rather
/// than silently swallowed, because settings that do not persist
/// otherwise look like the app forgetting the user.
pub(crate) fn save_global(state: &GlobalState) {
    if let Some(path) = global_state_file()
        && let Err(error) = write_json(&path, state)
    {
        crate::diagnostics::error(
            &format!("saving global settings to {}", path.display()),
            &error,
        );
    }
}

/// Persist a vault's state into its `.mindvault/` directory.
pub(crate) fn save_vault_state(vault: &Path, state: &VaultState) {
    let path = vault_state_file(vault);
    if let Err(error) = write_json(&path, state) {
        crate::diagnostics::error(
            &format!("saving vault settings to {}", path.display()),
            &error,
        );
    }
}

/// Read only the MCP capability toggles from a vault's state file.
/// Defaults (everything off) when the file is missing or unreadable.
/// Deliberately side-effect free — unlike [`load_vault_state`] it
/// never migrates, renames or rewrites anything — because the
/// `mindvault-mcp` server process calls it on every request.
pub(crate) fn load_mcp_settings(vault: &Path) -> McpSettings {
    #[derive(serde::Deserialize)]
    struct Subset {
        #[serde(default)]
        mcp: McpSettings,
    }
    read_json::<Subset>(&vault_state_file(vault))
        .map(|subset| subset.mcp)
        .unwrap_or_default()
}

/// Where a loaded [`VaultState`] came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VaultStateSource {
    /// `<vault>/.mindvault/state.json` existed and parsed.
    VaultFile,
    /// No vault file yet: copied out of the legacy global file (which
    /// belonged to this vault) and written into `.mindvault/`. The
    /// global file is left untouched as a fallback/backup.
    MigratedFromGlobal,
    /// The vault file existed but did not parse; it was renamed aside
    /// and the same-vault global copy (if any) was used instead.
    GlobalFallback,
    /// Nothing usable anywhere (new vault, or the global file belongs
    /// to a different vault): defaults.
    Default,
}

/// Load `vault`'s state, migrating from the legacy global file at
/// `global_file` when the vault has no config of its own yet.
///
/// Never deletes or rewrites the global file, and never overwrites a
/// corrupt vault file in place (it is renamed to `state.json.bak`,
/// `state.json.bak.1`, … first), so no existing user state is lost.
pub(crate) fn load_vault_state(
    vault: &Path,
    global_file: Option<&Path>,
) -> (VaultState, VaultStateSource) {
    let file = vault_state_file(vault);
    let (mut state, source) = if file.exists() {
        match read_json::<VaultState>(&file) {
            Some(state) => (state, VaultStateSource::VaultFile),
            None => {
                // Corrupt/unreadable: preserve it, then fall back.
                backup_corrupt_file(&file);
                match legacy_state_for(vault, global_file) {
                    Some(state) => (state, VaultStateSource::GlobalFallback),
                    None => (VaultState::default(), VaultStateSource::GlobalFallback),
                }
            }
        }
    } else {
        match legacy_state_for(vault, global_file) {
            Some(mut state) => {
                state.relativize_paths(vault);
                // Write the copy now so the migration lands even if the app
                // exits before the next persist. Global stays as backup.
                let _ = write_json(&file, &state);
                (state, VaultStateSource::MigratedFromGlobal)
            }
            None => (VaultState::default(), VaultStateSource::Default),
        }
    };
    // Bound hostile/runaway collections before restore walks them:
    // a state file inside the byte cap can still claim 500k open
    // tabs. Real workspaces are orders of magnitude below these.
    // Bookmarks: stored paths are vault-relative; legacy absolute
    // paths relativize here, then any legacy `bookmarked` path not
    // yet in the store migrates in (lossless, order preserved) and
    // the legacy field is re-mirrored from the store.
    state.relativize_paths(vault);
    state.bookmarks.sanitize();
    state.bookmarks.merge_legacy(&state.bookmarked.clone());
    state.bookmarked = state.bookmarks.file_paths();
    state.open_tabs.truncate(1000);
    state.bookmarked.truncate(20_000);
    state.expanded.truncate(20_000);
    state.explorer_manual_order.truncate(20_000);
    state.excluded_files = crate::explorer_ops::sanitize_patterns(&state.excluded_files);
    state.workspaces.truncate(256);
    let cap_layout = |layout: &mut crate::layout::Layout| {
        let cap_pane = |pane: &mut crate::layout::PaneLayout| {
            pane.tabs.truncate(1000);
            pane.pinned.truncate(1000);
            pane.groups.truncate(crate::tab_state::MAX_GROUPS);
            while pane.group_assignments.len() > 1000 {
                pane.group_assignments.pop_first();
            }
        };
        cap_pane(&mut layout.first);
        if let Some(second) = &mut layout.second {
            cap_pane(second);
        }
    };
    if let Some(layout) = &mut state.layout {
        cap_layout(layout);
    }
    for workspace in &mut state.workspaces {
        cap_layout(&mut workspace.layout);
    }
    (state, source)
}

/// The vault-scoped fields from a legacy global state file, but only
/// when that file's recorded vault is `vault` — another vault's tabs
/// and bookmarks must never leak into this one.
fn legacy_state_for(vault: &Path, global_file: Option<&Path>) -> Option<VaultState> {
    let state: VaultState = read_json(global_file?)?;
    let recorded = state.vault_path.as_deref()?;
    if same_path(Path::new(recorded), vault) {
        Some(state)
    } else {
        None
    }
}

/// Path equality tolerant of a trailing slash; no filesystem access, so
/// it also works for paths that no longer exist.
fn same_path(a: &Path, b: &Path) -> bool {
    normalize_path_key(a) == normalize_path_key(b)
}

fn normalize_path_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    let trimmed = text.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Rename a corrupt state file aside instead of overwriting it.
fn backup_corrupt_file(file: &Path) {
    for n in 0..100 {
        let backup = if n == 0 {
            file.with_extension("json.bak")
        } else {
            file.with_extension(format!("json.bak.{n}"))
        };
        if !backup.exists() && std::fs::rename(file, &backup).is_ok() {
            return;
        }
    }
}

// ---- recent vaults ----------------------------------------------------------

/// Record `vault` as most-recent: deduped (trailing-slash tolerant),
/// moved to the front, capped at [`MAX_RECENT_VAULTS`].
pub(crate) fn record_recent(recents: &mut Vec<String>, vault: &Path) {
    recents.retain(|recent| !same_path(Path::new(recent), vault));
    recents.insert(0, normalize_path_key(vault));
    recents.truncate(MAX_RECENT_VAULTS);
}

/// Forget a recent vault (the folder itself is untouched).
pub(crate) fn remove_recent(recents: &mut Vec<String>, vault: &Path) {
    recents.retain(|recent| !same_path(Path::new(recent), vault));
}

/// The recent vaults as paths, most recent first. Entries whose folder
/// has moved or been deleted are kept (the switcher marks them missing)
/// rather than silently dropped.
pub(crate) fn recent_vault_paths(global: &GlobalState) -> Vec<PathBuf> {
    global.recent_vaults.iter().map(PathBuf::from).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mindvault-vault-config-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn remembered_writes_cache_is_capped() {
        // Unique paths per run: the cache is process-global and other
        // tests share it, so assert the cap, not exact contents.
        let base = temp_dir("writecache");
        for i in 0..(MAX_REMEMBERED_WRITES + 5) {
            remember_written(&base.join(format!("v{i}/state.json")), vec![b'x'; 64]);
        }
        let cache = written_cache().lock().unwrap();
        assert!(cache.len() <= MAX_REMEMBERED_WRITES);
        drop(cache);
        // The most recent entry survives (dedup still works for it).
        let last = base.join(format!("v{}/state.json", MAX_REMEMBERED_WRITES + 4));
        assert_eq!(last_written(&last), Some(vec![b'x'; 64]));
    }

    #[test]
    fn editor_defaults_left_and_no_line_numbers() {
        // MD 2026-12-23: fresh installs start left, no numbers.
        let state = GlobalState::default();
        assert!(!state.readable_line_length);
        assert_eq!(state.editor_alignment, "left");
        assert!(!state.line_numbers);
        assert_eq!(state.editor_defaults_version, EDITOR_DEFAULTS_VERSION);
        // Missing fields in an old file deserialize to the same.
        let loaded: GlobalState = serde_json::from_str("{}").unwrap();
        assert!(!loaded.readable_line_length);
        assert_eq!(loaded.editor_alignment, "left");
        assert!(!loaded.line_numbers);
    }

    #[test]
    fn editor_defaults_migration_applies_once_then_keeps_choices() {
        // Pre-marker state: readable-on (spacing default or old
        // toggle, indistinguishable) + numbers-on (old default)
        // migrates to left + numbers off, readable width kept.
        let mut legacy: GlobalState =
            serde_json::from_str(r#"{"readable_line_length":true,"line_numbers":true}"#).unwrap();
        assert_eq!(legacy.editor_defaults_version, 0);
        legacy.migrate_editor_defaults();
        assert!(!legacy.readable_line_length);
        assert_eq!(legacy.editor_alignment, "left");
        assert!(!legacy.line_numbers);
        assert_eq!(legacy.editor_defaults_version, EDITOR_DEFAULTS_VERSION);
        // Deliberate choices after the marker stick exactly.
        legacy.editor_alignment = "centered".to_string();
        legacy.readable_line_length = true;
        legacy.line_numbers = true;
        legacy.migrate_editor_defaults();
        assert!(legacy.readable_line_length);
        assert_eq!(legacy.editor_alignment, "centered");
        assert!(legacy.line_numbers);
        // Garbage alignment ids fall back to left, never centre.
        legacy.editor_alignment = "diagonal".to_string();
        legacy.migrate_editor_defaults();
        assert_eq!(legacy.editor_alignment, "left");
    }

    #[test]
    fn editor_defaults_v3_migrates_pinned_legacy_font_sizes_once() {
        // v2 state with the legacy-pinned triple: Obsidian
        // 16/16/14 lands, readable choice untouched by v3.
        let mut state: GlobalState = serde_json::from_str(
            r#"{"editor_defaults_version":2,"readable_line_length":true,
                "fonts":{"editor_size":13.0,"reading_size":13.0,"mono_size":11.5}}"#,
        )
        .unwrap();
        state.migrate_editor_defaults();
        let fonts = state.fonts.as_ref().unwrap();
        assert_eq!(fonts.editor_size, 16.0);
        assert_eq!(fonts.reading_size, 16.0);
        assert_eq!(fonts.mono_size, 14.0);
        assert!(state.readable_line_length, "v3 must not redo v2");
        assert_eq!(state.editor_defaults_version, EDITOR_DEFAULTS_VERSION);
        // Re-picking the old sizes after the marker sticks.
        let fonts = state.fonts.as_mut().unwrap();
        fonts.editor_size = 13.0;
        fonts.reading_size = 13.0;
        fonts.mono_size = 11.5;
        state.migrate_editor_defaults();
        assert_eq!(state.fonts.as_ref().unwrap().reading_size, 13.0);
        // Deliberate non-legacy sizes at v2 are preserved.
        let mut deliberate: GlobalState = serde_json::from_str(
            r#"{"editor_defaults_version":2,
                "fonts":{"editor_size":15.0,"reading_size":15.0,"mono_size":13.0}}"#,
        )
        .unwrap();
        deliberate.migrate_editor_defaults();
        assert_eq!(deliberate.fonts.as_ref().unwrap().reading_size, 15.0);
    }

    #[test]
    fn paths_resolve_under_home_and_vault() {
        assert_eq!(
            global_state_file_in(Path::new("/home/user")),
            PathBuf::from("/home/user/.config/mindvault/state.json")
        );
        let vault = Path::new("/vaults/notes");
        assert_eq!(
            vault_config_dir(vault),
            PathBuf::from("/vaults/notes/.mindvault")
        );
        assert_eq!(
            vault_state_file(vault),
            PathBuf::from("/vaults/notes/.mindvault/state.json")
        );
    }

    #[test]
    fn stored_paths_are_relative_and_resolve_back() {
        let vault = Path::new("/vaults/notes");
        assert_eq!(
            relativize(vault, Path::new("/vaults/notes/sub/a.md")),
            "sub/a.md"
        );
        assert_eq!(
            relativize(vault, Path::new("/elsewhere/a.md")),
            "/elsewhere/a.md"
        );
        assert_eq!(
            resolve_stored_path(vault, "sub/a.md"),
            PathBuf::from("/vaults/notes/sub/a.md")
        );
        // Legacy absolute paths still resolve as themselves.
        assert_eq!(
            resolve_stored_path(vault, "/vaults/notes/sub/a.md"),
            PathBuf::from("/vaults/notes/sub/a.md")
        );
    }

    #[test]
    fn attachments_dir_honors_configured_folder() {
        let vault = Path::new("/vault");
        let mut state = VaultState::default();
        assert_eq!(
            attachments_dir(vault, &state),
            PathBuf::from("/vault/attachments")
        );
        state.attachments_folder = Some("assets/img".to_string());
        assert_eq!(
            attachments_dir(vault, &state),
            PathBuf::from("/vault/assets/img")
        );
        state.attachments_folder = Some("/shared/img".to_string());
        assert_eq!(attachments_dir(vault, &state), PathBuf::from("/shared/img"));
    }

    #[test]
    fn legacy_default_theme_names_migrate_on_load() {
        let root = temp_dir("theme-rename");
        let global = root.join("state.json");
        write(
            &global,
            r#"{
                "theme_name": "DBDelve Light Glass",
                "custom_theme": {"base_theme": "DBDelve Dark"},
                "saved_themes": [{"name": "Mine", "base_theme": "DBDelve Black Dark"}]
            }"#,
        );
        let state = load_global_from(&global);
        assert_eq!(
            state.theme_name.as_deref(),
            Some("MindVault Default Light Glass")
        );
        assert_eq!(state.custom_theme.base_theme, "MindVault Default Dark");
        assert_eq!(
            state.saved_themes[0].base_theme,
            "MindVault Default Black Dark"
        );
    }

    #[test]
    fn migration_copies_same_vault_state_and_keeps_global() {
        let root = temp_dir("migrate");
        let vault = root.join("vault");
        std::fs::create_dir_all(vault.join("sub")).unwrap();
        let global = root.join("state.json");
        // Legacy flat file: global prefs + this vault's workspace.
        write(
            &global,
            &format!(
                r#"{{
                    "vault_path": {vault:?},
                    "expanded": [{sub:?}],
                    "bookmarked": [{note:?}],
                    "active_note": {note:?},
                    "open_tabs": [{note:?}],
                    "left_width": 300.0,
                    "sort_alpha": true,
                    "theme_name": "MindVault Default Light",
                    "glass_opacity": 40
                }}"#,
                vault = vault.to_string_lossy(),
                sub = vault.join("sub").to_string_lossy(),
                note = vault.join("sub/a.md").to_string_lossy(),
            ),
        );
        let global_before = std::fs::read(&global).unwrap();

        let (state, source) = load_vault_state(&vault, Some(&global));
        assert_eq!(source, VaultStateSource::MigratedFromGlobal);
        // Paths were relativized so the config travels with the vault.
        assert_eq!(state.open_tabs, vec!["sub/a.md".to_string()]);
        assert_eq!(state.bookmarked, vec!["sub/a.md".to_string()]);
        assert_eq!(state.expanded, vec!["sub".to_string()]);
        assert_eq!(state.active_note.as_deref(), Some("sub/a.md"));
        assert_eq!(state.left_width, 300.0);
        assert!(state.sort_alpha);

        // The copy landed in .mindvault/ and the global file is intact.
        let copied: VaultState = read_json(&vault_state_file(&vault)).unwrap();
        assert_eq!(copied.open_tabs, vec!["sub/a.md".to_string()]);
        assert_eq!(std::fs::read(&global).unwrap(), global_before);

        // The global half still reads its own fields from the same file.
        let global_state: GlobalState = read_json(&global).unwrap();
        assert_eq!(
            global_state.theme_name.as_deref(),
            Some("MindVault Default Light")
        );
        assert_eq!(global_state.glass_opacity, 40);
        // No `fonts` in a legacy file: restore migrates from the
        // custom-theme size rather than jumping to fresh defaults.
        assert_eq!(global_state.fonts, None);
        assert_eq!(global_state.vault_path.as_deref(), vault.to_str());

        // Second load uses the vault file, not the global one.
        let (_, source) = load_vault_state(&vault, Some(&global));
        assert_eq!(source, VaultStateSource::VaultFile);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn migration_does_not_leak_another_vaults_state() {
        let root = temp_dir("no-leak");
        let vault = root.join("new-vault");
        std::fs::create_dir_all(&vault).unwrap();
        let global = root.join("state.json");
        write(
            &global,
            r#"{"vault_path": "/somewhere/else", "open_tabs": ["/somewhere/else/a.md"]}"#,
        );
        let (state, source) = load_vault_state(&vault, Some(&global));
        assert_eq!(source, VaultStateSource::Default);
        assert!(state.open_tabs.is_empty());
        // Nothing was written into the new vault by the failed migration.
        assert!(!vault_state_file(&vault).exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn corrupt_vault_file_is_backed_up_and_falls_back_to_global() {
        let root = temp_dir("corrupt");
        let vault = root.join("vault");
        write(&vault_state_file(&vault), "{ not json");
        let global = root.join("state.json");
        write(
            &global,
            &format!(
                r#"{{"vault_path": {:?}, "open_tabs": ["a.md"]}}"#,
                vault.to_string_lossy()
            ),
        );
        let (state, source) = load_vault_state(&vault, Some(&global));
        assert_eq!(source, VaultStateSource::GlobalFallback);
        assert_eq!(state.open_tabs, vec!["a.md".to_string()]);
        // The corrupt file was preserved, not overwritten.
        let backup = vault_state_file(&vault).with_extension("json.bak");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "{ not json");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn recents_dedupe_move_to_front_and_cap() {
        let mut recents: Vec<String> = Vec::new();
        record_recent(&mut recents, Path::new("/vaults/a"));
        record_recent(&mut recents, Path::new("/vaults/b"));
        record_recent(&mut recents, Path::new("/vaults/a/"));
        assert_eq!(
            recents,
            vec!["/vaults/a".to_string(), "/vaults/b".to_string()]
        );

        for i in 0..MAX_RECENT_VAULTS + 5 {
            record_recent(&mut recents, &PathBuf::from(format!("/vaults/v{i}")));
        }
        assert_eq!(recents.len(), MAX_RECENT_VAULTS);
        assert_eq!(
            recents.first().map(String::as_str),
            Some(format!("/vaults/v{}", MAX_RECENT_VAULTS + 4).as_str())
        );

        let first = recents[0].clone();
        remove_recent(&mut recents, Path::new(&first));
        assert_eq!(recents.len(), MAX_RECENT_VAULTS - 1);
    }

    #[test]
    fn global_settings_write_through_and_reload() {
        // Representative global settings: a change is on disk as soon
        // as it is saved (no save-on-close), and a reload — the next
        // launch — sees exactly it.
        let root = temp_dir("global-write-through");
        let file = root.join("state.json");
        let mut state = GlobalState {
            vault_path: Some("/vaults/notes".to_string()),
            recent_vaults: vec!["/vaults/notes".to_string()],
            readable_line_length: true,
            editor_alignment: "centered".to_string(),
            editor_defaults_version: EDITOR_DEFAULTS_VERSION,
            focus_mode: true,
            line_numbers: false,
            render_math: false,
            vim_enabled: true,
            glass_opacity: 42,
            corner_curve: "g3".to_string(),
            theme_name: Some("MindVault Default Light Glass".to_string()),
            autosave_enabled: false,
            git_integration_enabled: false,
            diff_view_mode: "unified".to_string(),
            diff_show_commits: false,
            diff_wrap: true,
            reduce_motion: true,
            use_system_accent: true,
            custom_icon: "/home/md/icon.png".to_string(),
            settings_in_window: true,
            window_frame: "native".to_string(),
            whichkey_hints: false,
            pdf: PersistedPdfState {
                theme: Some("github".to_string()),
                page_size: Some("A3".to_string()),
                toc: true,
                font_size: Some("12.5".to_string()),
                margin_top: Some("10".to_string()),
                ..PersistedPdfState::default()
            },
            hotkey_overrides: [("save".to_string(), "ctrl-shift-s".to_string())]
                .into_iter()
                .collect(),
            hotkey_profiles: vec![crate::obsidian_import::HotkeyProfile {
                name: "Writing".to_string(),
                overrides: [("toggle-bold".to_string(), "primary-shift-b".to_string())]
                    .into_iter()
                    .collect(),
            }],
            active_hotkey_profile: Some("Writing".to_string()),
            pinned_commands: vec!["open-daily-note".to_string()],
            commander: crate::commands::Commander {
                ribbon: vec!["daily-note".to_string()],
                titlebar: vec!["new-note".to_string()],
                statusbar: Vec::new(),
                palette: vec!["toggle-bold".to_string()],
                macros: vec![crate::commands::Macro {
                    name: "Save + daily".to_string(),
                    steps: vec!["save-all-notes".to_string(), "daily-note".to_string()],
                }],
            },
            formatting_toolbar: false,
            custom_theme: crate::themes::CustomTheme::default(),
            saved_themes: Vec::new(),
            active_custom_theme: None,
            active_user_theme: None,
            enabled_snippets: Vec::new(),
            show_stats: true,
            search_show_context: false,
            search_sort_title: true,
            local_ai_enabled: false,
            fold_heading: false,
            fold_indent: true,
            show_indent_guides: false,
            spellcheck_enabled: false,
            suggest_min_chars: 5,
            suggest_opacity: 65,
            suggest_source_vault: false,
            suggest_source_dictionary: true,
            suggest_source_next_word: false,
            suggest_source_spell: true,
            indent_use_tabs: false,
            indent_tab_width: 2,
            auto_pair: false,
            strict_line_breaks: true,
            page_preview_enabled: false,
            page_preview_require_ctrl: true,
            page_preview_delay_ms: 1500,
            backlinks_in_document: true,
            web_ctrl_click_viewer: false,
            link_previews_enabled: false,
            export_embed_images: false,
            export_include_title: false,
            export_open_site: false,
            publish_theme: "dark".to_string(),
            publish_scope: "folder".to_string(),
            publish_open_preview: false,
            spellcheck_dictionary: "en_GB".to_string(),
            fonts: Some(crate::fonts::FontSettings {
                editor_family: Some("Geist Mono".to_string()),
                editor_size: 15.0,
                reading_family: Some("Georgia".to_string()),
                reading_size: 18.5,
                mono_family: Some("JetBrains Mono".to_string()),
                mono_size: 13.0,
                zoom: 3.0,
                icon_scale: 1.25,
                line_height: 1.9,
                paragraph_spacing: 0.8,
                list_spacing: 0.2,
                heading_spacing: 1.25,
                layout_density: 1.1,
            }),
            word_goal: 500,
            date_format: "DD MMM YYYY".to_string(),
            time_format: "h:mm a".to_string(),
            datetime_format: "YYYY-MM-DD HH:mm".to_string(),
            emoji_picker_enabled: false,
            show_ribbon: false,
            show_tab_title_bar: false,
            default_view: "reading".to_string(),
            default_editing_mode: "source".to_string(),
            inline_title: false,
            properties_in_document: "hidden".to_string(),
            show_editing_mode_status: false,
            use_wikilinks: false,
            link_path_style: "relative".to_string(),
            notify_slow_startup: false,
            auto_update_check: false,
            update_source: "custom".to_string(),
            update_custom_url: "https://example.com/releases/latest.json".to_string(),
            update_frequency: "daily".to_string(),
            update_last_checked: 1_700_000_000,
            update_last_result: "MindVault is up to date (v0.0.3).".to_string(),
            update_etag: "W/\"abc\"".to_string(),
            update_cached_feed: "{\"version\":\"0.0.3\"}".to_string(),
            crash_reporting: true,
            locale: "bn".to_string(),
            core_disabled: vec!["graph".to_string(), "canvas".to_string()],
            canvas_snap_objects: false,
            canvas_card_names: "never".to_string(),
            canvas_zoom_threshold: 40,
            ai_enabled: true,
            ai_endpoint: "http://localhost:11434/v1".to_string(),
            ai_model: "llama3.1".to_string(),
            mermaid_background: "dark".to_string(),
            lan_device_name: "hyper".to_string(),
        };
        write_json(&file, &state).unwrap();
        let loaded: GlobalState = read_json(&file).unwrap();
        assert_eq!(
            loaded.theme_name.as_deref(),
            Some("MindVault Default Light Glass")
        );
        assert_eq!(loaded.glass_opacity, 42);
        assert_eq!(loaded.corner_curve, "g3");
        assert!(loaded.readable_line_length);
        assert_eq!(loaded.mermaid_background, "dark");
        assert_eq!(loaded.lan_device_name, "hyper");
        assert_eq!(loaded.editor_alignment, "centered");
        assert_eq!(loaded.editor_defaults_version, EDITOR_DEFAULTS_VERSION);
        assert!(loaded.focus_mode);
        assert!(!loaded.line_numbers);
        assert!(!loaded.render_math);
        assert!(loaded.vim_enabled);
        assert!(!loaded.autosave_enabled);
        assert!(!loaded.git_integration_enabled);
        assert_eq!(loaded.diff_view_mode, "unified");
        assert!(!loaded.diff_show_commits);
        assert!(loaded.diff_wrap);
        assert!(loaded.reduce_motion);
        assert!(loaded.use_system_accent);
        assert_eq!(loaded.custom_icon, "/home/md/icon.png");
        assert!(loaded.settings_in_window);
        assert_eq!(loaded.window_frame, "native");
        assert!(!loaded.whichkey_hints);
        assert_eq!(loaded.pdf.theme.as_deref(), Some("github"));
        assert_eq!(loaded.pdf.page_size.as_deref(), Some("A3"));
        assert!(loaded.pdf.toc);
        assert_eq!(loaded.pdf.font_size.as_deref(), Some("12.5"));
        assert_eq!(
            loaded.hotkey_overrides.get("save").map(String::as_str),
            Some("ctrl-shift-s")
        );
        assert_eq!(loaded.hotkey_profiles.len(), 1);
        assert_eq!(loaded.hotkey_profiles[0].name, "Writing");
        assert_eq!(loaded.active_hotkey_profile.as_deref(), Some("Writing"));
        assert_eq!(loaded.pinned_commands, vec!["open-daily-note".to_string()]);
        assert_eq!(loaded.commander.ribbon, vec!["daily-note".to_string()]);
        assert_eq!(loaded.commander.palette, vec!["toggle-bold".to_string()]);
        assert_eq!(loaded.commander.macros.len(), 1);
        assert_eq!(loaded.commander.macros[0].name, "Save + daily");
        assert!(!loaded.formatting_toolbar);
        assert!(!loaded.auto_update_check);
        assert_eq!(loaded.update_source, "custom");
        assert_eq!(
            loaded.update_custom_url,
            "https://example.com/releases/latest.json"
        );
        assert_eq!(loaded.update_frequency, "daily");
        assert_eq!(loaded.update_last_checked, 1_700_000_000);
        assert!(loaded.update_last_result.contains("up to date"));
        assert!(loaded.crash_reporting);
        assert_eq!(loaded.locale, "bn");
        assert_eq!(loaded.recent_vaults, vec!["/vaults/notes".to_string()]);
        assert!(!loaded.search_show_context);
        assert!(loaded.search_sort_title);
        assert!(!loaded.local_ai_enabled);
        assert!(!loaded.fold_heading);
        assert!(loaded.fold_indent);
        assert!(!loaded.show_indent_guides);
        assert!(!loaded.spellcheck_enabled);
        assert_eq!(loaded.suggest_min_chars, 5);
        assert_eq!(loaded.suggest_opacity, 65);
        assert!(!loaded.suggest_source_vault);
        assert!(loaded.suggest_source_dictionary);
        assert!(!loaded.show_ribbon);
        assert_eq!(loaded.default_view, "reading");
        assert_eq!(loaded.properties_in_document, "hidden");
        assert!(!loaded.use_wikilinks);
        assert_eq!(loaded.link_path_style, "relative");
        assert_eq!(loaded.core_disabled, vec!["graph", "canvas"]);
        assert_eq!(loaded.canvas_zoom_threshold, 40);
        assert!(loaded.ai_enabled);
        assert_eq!(loaded.ai_endpoint, "http://localhost:11434/v1");
        assert_eq!(loaded.ai_model, "llama3.1");
        assert!(!loaded.indent_use_tabs);
        assert_eq!(loaded.indent_tab_width, 2);
        assert!(!loaded.auto_pair);
        assert!(loaded.strict_line_breaks);
        assert!(!loaded.page_preview_enabled);
        assert!(loaded.page_preview_require_ctrl);
        assert_eq!(loaded.page_preview_delay_ms, 1500);
        assert!(loaded.backlinks_in_document);
        assert!(!loaded.web_ctrl_click_viewer);
        assert!(!loaded.link_previews_enabled);
        assert!(!loaded.export_embed_images);
        assert!(!loaded.export_include_title);
        assert!(!loaded.export_open_site);
        assert_eq!(loaded.publish_theme, "dark");
        assert_eq!(loaded.publish_scope, "folder");
        assert!(!loaded.publish_open_preview);
        assert_eq!(loaded.spellcheck_dictionary, "en_GB");
        // Font settings round-trip exactly, zoom included.
        assert_eq!(loaded.fonts, state.fonts);
        let fonts = loaded.fonts.as_ref().unwrap();
        assert_eq!(fonts.reading_family.as_deref(), Some("Georgia"));
        assert_eq!(fonts.zoom, 3.0);
        assert_eq!(loaded.word_goal, 500);
        assert_eq!(loaded.date_format, "DD MMM YYYY");
        assert_eq!(loaded.time_format, "h:mm a");
        assert!(!loaded.emoji_picker_enabled);

        // The next change overwrites immediately; nothing stale stays.
        state.autosave_enabled = true;
        state.theme_name = Some("MindVault Default Dark".to_string());
        write_json(&file, &state).unwrap();
        let loaded: GlobalState = read_json(&file).unwrap();
        assert!(loaded.autosave_enabled);
        assert_eq!(loaded.theme_name.as_deref(), Some("MindVault Default Dark"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn vault_settings_write_through_and_reload() {
        // Representative per-vault settings, including the panel
        // layout the inspector/sidebar toggles mutate.
        let root = temp_dir("vault-write-through");
        let vault = root.join("vault");
        std::fs::create_dir_all(&vault).unwrap();
        let mut state = VaultState {
            expanded: vec!["sub".to_string()],
            bookmarked: vec!["a.md".to_string()],
            active_note: Some("a.md".to_string()),
            open_tabs: vec!["a.md".to_string(), "b.md".to_string()],
            left_open: false,
            left_width: 280.0,
            left_view: Some("tags".to_string()),
            right_open: true,
            right_width: 250.0,
            right_tab: Some("properties".to_string()),
            sort_alpha: true,
            attachments_folder: Some("assets/img".to_string()),
            templates_folder: Some("tpl".to_string()),
            ..VaultState::default()
        };
        state.folds.insert(
            "a.md".to_string(),
            vec![crate::folding::PersistedFold {
                block: 2,
                text: "Beta".to_string(),
            }],
        );
        state.periodic.daily.enabled = false;
        state.periodic.daily.folder = "Journal".to_string();
        state.periodic.daily.format = "YYYY/MM/DD".to_string();
        state.periodic.daily.template = "daily-tpl".to_string();
        state.spellcheck_ignored = vec!["MindVault".to_string(), "Bezel".to_string()];
        state.plugin_order = vec!["graph".to_string(), "search".to_string()];
        save_vault_state(&vault, &state);

        let (loaded, source) = load_vault_state(&vault, None);
        assert_eq!(source, VaultStateSource::VaultFile);
        assert!(!loaded.left_open);
        assert_eq!(loaded.left_width, 280.0);
        assert_eq!(loaded.left_view.as_deref(), Some("tags"));
        assert_eq!(loaded.right_width, 250.0);
        assert_eq!(loaded.right_tab.as_deref(), Some("properties"));
        assert!(loaded.sort_alpha);
        assert_eq!(loaded.attachments_folder.as_deref(), Some("assets/img"));
        assert_eq!(loaded.templates_folder.as_deref(), Some("tpl"));
        // System commands in templates are off until opted in, and
        // the opt-in round-trips per vault.
        assert!(!loaded.templater_allow_execution);
        state.templater_allow_execution = true;
        save_vault_state(&vault, &state);
        let (loaded, _) = load_vault_state(&vault, None);
        assert!(loaded.templater_allow_execution);
        // LAN sync is off by default and round-trips per vault.
        assert!(!loaded.lan_sync_enabled);
        state.lan_sync_enabled = true;
        save_vault_state(&vault, &state);
        let (loaded, _) = load_vault_state(&vault, None);
        assert!(loaded.lan_sync_enabled);
        assert_eq!(
            loaded.open_tabs,
            vec!["a.md".to_string(), "b.md".to_string()]
        );
        assert!(!loaded.periodic.daily.enabled);
        assert_eq!(loaded.periodic.daily.folder, "Journal");
        assert_eq!(loaded.periodic.daily.format, "YYYY/MM/DD");
        assert_eq!(loaded.periodic.daily.template, "daily-tpl");
        assert_eq!(loaded.folds.get("a.md").map(|folds| folds.len()), Some(1));
        assert_eq!(
            loaded.folds["a.md"][0].text, "Beta",
            "per-note folds round-trip"
        );
        assert_eq!(
            loaded.spellcheck_ignored,
            vec!["MindVault".to_string(), "Bezel".to_string()]
        );
        assert_eq!(loaded.plugin_order, vec!["graph", "search"]);

        // A later toggle is likewise on disk at once.
        state.left_open = true;
        state.right_tab = Some("outline".to_string());
        save_vault_state(&vault, &state);
        let (loaded, _) = load_vault_state(&vault, None);
        assert!(loaded.left_open);
        assert_eq!(loaded.right_tab.as_deref(), Some("outline"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn legacy_state_without_spellcheck_fields_defaults_on() {
        let global: GlobalState = serde_json::from_str("{}").unwrap();
        assert!(global.spellcheck_enabled);
        assert_eq!(global.spellcheck_dictionary, "en_US");
        let vault: VaultState = serde_json::from_str("{}").unwrap();
        assert!(vault.spellcheck_ignored.is_empty());
    }

    #[test]
    fn identical_state_write_is_a_no_op_but_recreates_missing_file() {
        let root = temp_dir("dedup");
        let file = root.join("state.json");
        let state = GlobalState::default();
        write_json(&file, &state).unwrap();
        let first = std::fs::read(&file).unwrap();
        // Same bytes again: skipped, file untouched.
        write_json(&file, &state).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), first);
        // Deleted underneath us: the next write recreates it even
        // though the serialized state did not change.
        std::fs::remove_file(&file).unwrap();
        write_json(&file, &state).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), first);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn one_wrong_typed_field_does_not_reset_the_rest() {
        let root = temp_dir("salvage");
        let vault = root.join("vault");
        // left_width is a string, open_tabs holds a number, the rest
        // is fine: only the bad fields fall back to defaults.
        write(
            &vault_state_file(&vault),
            r#"{"left_width": "wide", "open_tabs": [42],
                "bookmarked": ["a.md"], "sort_alpha": true,
                "active_note": "a.md"}"#,
        );
        let (state, source) = load_vault_state(&vault, None);
        assert_eq!(source, VaultStateSource::VaultFile);
        assert_eq!(state.bookmarked, vec!["a.md".to_string()]);
        assert!(state.sort_alpha);
        assert_eq!(state.active_note.as_deref(), Some("a.md"));
        assert_eq!(state.left_width, default_left_width());
        assert!(state.open_tabs.is_empty());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn legacy_bookmarked_paths_migrate_into_bookmark_store() {
        let root = temp_dir("bookmarks-migrate");
        let vault = root.join("vault");
        std::fs::create_dir_all(&vault).unwrap();
        // Old build: only the flat `bookmarked` list (one absolute).
        write(
            &vault_state_file(&vault),
            &format!(
                r#"{{"bookmarked": ["sub/a.md", {:?}, "sub/a.md"]}}"#,
                vault.join("b.md").to_string_lossy()
            ),
        );
        let (state, _) = load_vault_state(&vault, None);
        assert_eq!(state.bookmarks.file_paths(), ["sub/a.md", "b.md"]);
        assert_eq!(state.bookmarked, ["sub/a.md", "b.md"]);

        // New store round-trips (group + search) and the legacy
        // mirror keeps only the file bookmarks.
        let mut state = state;
        state
            .bookmarks
            .add(crate::bookmarks::BookmarkTarget::Search {
                query: "tag:#todo".to_string(),
            });
        let group = state.bookmarks.create_group(Some("Reading"));
        let first = state.bookmarks.iter().next().unwrap().id;
        assert!(state.bookmarks.move_to_group(&first, Some(&group)));
        state.bookmarked = state.bookmarks.file_paths();
        save_vault_state(&vault, &state);
        let (loaded, _) = load_vault_state(&vault, None);
        assert_eq!(loaded.bookmarks, state.bookmarks);
        // Display order: root file first, grouped file after.
        assert_eq!(loaded.bookmarked, ["b.md", "sub/a.md"]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn corrupt_global_file_is_backed_up_not_overwritten() {
        let root = temp_dir("global-corrupt");
        let file = root.join("state.json");
        write(&file, "{ not json at all");
        let state = load_global_from(&file);
        assert_eq!(state.glass_opacity, default_glass_opacity());
        assert!(!file.exists());
        let backup = file.with_extension("json.bak");
        assert_eq!(
            std::fs::read_to_string(&backup).unwrap(),
            "{ not json at all"
        );
        // A missing file is just defaults, no backup churn.
        let _ = load_global_from(&file);
        assert!(!file.with_extension("json.bak.1").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn oversized_state_file_is_treated_as_corrupt() {
        let root = temp_dir("oversized");
        let vault = root.join("vault");
        let file = vault_state_file(&vault);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        // Sparse: claims gigabytes without allocating them.
        std::fs::File::create(&file)
            .unwrap()
            .set_len(MAX_STATE_BYTES + 1)
            .unwrap();
        let (state, source) = load_vault_state(&vault, None);
        assert_eq!(source, VaultStateSource::GlobalFallback);
        assert!(state.open_tabs.is_empty());
        // Moved aside unread, preserved for salvage.
        assert!(!file.exists());
        assert_eq!(
            std::fs::metadata(file.with_extension("json.bak"))
                .unwrap()
                .len(),
            MAX_STATE_BYTES + 1
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn hostile_state_collections_are_capped_on_load() {
        let root = temp_dir("caps");
        let vault = root.join("vault");
        let tabs: Vec<String> = (0..5000).map(|i| format!("n{i}.md")).collect();
        let json = serde_json::json!({ "open_tabs": tabs }).to_string();
        write(&vault_state_file(&vault), &json);
        let (state, _) = load_vault_state(&vault, None);
        assert_eq!(state.open_tabs.len(), 1000);

        let global = root.join("state.json");
        let recents: Vec<String> = (0..500).map(|i| format!("/v{i}")).collect();
        write(
            &global,
            &serde_json::json!({ "recent_vaults": recents }).to_string(),
        );
        assert_eq!(
            load_global_from(&global).recent_vaults.len(),
            MAX_RECENT_VAULTS
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn unicode_paths_round_trip_through_vault_state() {
        let root = temp_dir("unicode");
        let vault = root.join("vault");
        std::fs::create_dir_all(&vault).unwrap();
        let name = "\u{645}\u{644}\u{627}\u{62d}\u{638}\u{627}\u{62a} \u{1f600}.md";
        let mut state = VaultState::default();
        state.open_tabs = vec![name.to_string()];
        state.active_note = Some(name.to_string());
        save_vault_state(&vault, &state);
        let (loaded, _) = load_vault_state(&vault, None);
        assert_eq!(loaded.open_tabs, vec![name.to_string()]);
        assert_eq!(loaded.active_note.as_deref(), Some(name));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn config_dir_is_skipped_by_scan_rules() {
        assert!(is_config_dir_name(".mindvault"));
        assert!(is_config_dir_name(".MindVault"));
        assert!(!is_config_dir_name("mindvault"));
        let vault = Path::new("/vault");
        assert!(is_in_config_dir(vault, Path::new("/vault/.mindvault")));
        assert!(is_in_config_dir(
            vault,
            Path::new("/vault/.mindvault/state.json")
        ));
        assert!(!is_in_config_dir(
            vault,
            Path::new("/vault/sub/.mindvault/x.md")
        ));
        assert!(!is_in_config_dir(vault, Path::new("/vault/note.md")));
        // The watcher ignores our own config writes, so persisting state
        // can never loop back as an external change — even a stray .md
        // dropped inside .mindvault is not a note.
        assert!(crate::watcher::is_ignored_path(
            vault,
            &vault_state_file(vault)
        ));
        assert!(crate::watcher::is_ignored_path(
            vault,
            Path::new("/vault/.mindvault/snapshot.md")
        ));
    }

    #[test]
    fn crash_reporting_is_opt_in_and_round_trips() {
        // Absent from an old state file: off. Never on by default.
        let global: GlobalState = serde_json::from_str("{}").unwrap();
        assert!(!global.crash_reporting);
        let mut state = GlobalState::default();
        assert!(!state.crash_reporting);
        state.crash_reporting = true;
        let raw = serde_json::to_string(&state).unwrap();
        let back: GlobalState = serde_json::from_str(&raw).unwrap();
        assert!(back.crash_reporting);
    }
}
