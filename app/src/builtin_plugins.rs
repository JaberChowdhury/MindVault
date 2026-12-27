//! Built-in plugin registry: every left-ribbon option (and the
//! other built-in feature modules) is a plugin described here, in
//! one place. The ribbon, command gating, Settings → Core plugins
//! (list + per-plugin page), settings search and per-vault
//! persistence all read this table — adding a built-in feature is
//! adding one entry here plus its command/pane code. See
//! `docs/builtin-plugins.md` for the recipe.
//!
//! A plugin the user turns off loses its ribbon button, its
//! commands refuse to run (palette, hotkeys, ribbon pins) with a
//! notice naming the switch, and any pane it owns is closed
//! gracefully (see `NotesApp::toggle_core_plugin`). Nothing is
//! deleted; turning it back on restores it. `essential` plugins
//! (Settings, Help, vault switcher) cannot be turned off — they
//! are how you would turn anything back on.

use std::collections::{BTreeMap, BTreeSet};

use ui::icons::glyph;

/// One tweak on a plugin's own settings page. `binding` names the
/// existing `SettingsState` field the toggle drives (dispatched in
/// `NotesApp::plugin_setting` / `toggle_plugin_setting`), so the
/// plugin page and any older settings tab can never disagree.
/// The two universal rows — Enabled and Show in ribbon — are added
/// by the settings UI for every plugin and are not listed here.
pub struct PluginSetting {
    pub key: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub binding: &'static str,
}

const fn setting(
    key: &'static str,
    title: &'static str,
    description: &'static str,
) -> PluginSetting {
    PluginSetting {
        key,
        title,
        description,
        binding: key,
    }
}

/// The ribbon button a plugin owns, if any. `command` is the
/// command the button runs (also the gating key); the paint code
/// in `app/paint.rs` supplies the click behaviour per element id.
pub struct RibbonItem {
    pub element_id: &'static str,
    pub command: &'static str,
}

pub struct BuiltinPlugin {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub icon: &'static [u8],
    /// Every command this plugin owns; disabled ⇒ all refuse.
    pub commands: &'static [&'static str],
    pub ribbon: Option<RibbonItem>,
    pub default_enabled: bool,
    /// Cannot be turned off (lockout guard).
    pub essential: bool,
    /// Dedicated settings tab id (`SettingsTab::id`), if the
    /// plugin also has a full tab; the plugin page links to it.
    pub tab: Option<&'static str>,
    pub settings: &'static [PluginSetting],
}

const fn plugin(
    id: &'static str,
    name: &'static str,
    description: &'static str,
    icon: &'static [u8],
    commands: &'static [&'static str],
) -> BuiltinPlugin {
    BuiltinPlugin {
        id,
        name,
        description,
        icon,
        commands,
        ribbon: None,
        default_enabled: true,
        essential: false,
        tab: None,
        settings: &[],
    }
}

const fn ribbon(
    mut p: BuiltinPlugin,
    element_id: &'static str,
    command: &'static str,
) -> BuiltinPlugin {
    p.ribbon = Some(RibbonItem {
        element_id,
        command,
    });
    p
}

const fn tab(mut p: BuiltinPlugin, tab: &'static str) -> BuiltinPlugin {
    p.tab = Some(tab);
    p
}

const fn settings(mut p: BuiltinPlugin, settings: &'static [PluginSetting]) -> BuiltinPlugin {
    p.settings = settings;
    p
}

const fn essential(mut p: BuiltinPlugin) -> BuiltinPlugin {
    p.essential = true;
    p
}

/// Ribbon order first (top cluster, then the pinned bottom
/// cluster), then the non-ribbon modules. The Settings list shows
/// this order, so it reads like the ribbon it controls.
pub const BUILTIN_PLUGINS: &[BuiltinPlugin] = &[
    ribbon(
        plugin(
            "file-explorer",
            "File explorer",
            "Browse, create, rename and organise the vault's files and folders.",
            glyph::Files,
            &["show-files", "toggle-navigator-explorer"],
        ),
        "ribbon-files",
        "show-files",
    ),
    ribbon(
        settings(
            plugin(
                "search",
                "Search",
                "Full-text search panel with Obsidian operators.",
                glyph::Search,
                &["show-search"],
            ),
            &[
                setting(
                    "search_show_context",
                    "Show context",
                    "Show the matching line under each search result.",
                ),
                setting(
                    "search_sort_title",
                    "Sort by title",
                    "Sort results by note title instead of relevance.",
                ),
            ],
        ),
        "ribbon-search",
        "show-search",
    ),
    ribbon(
        plugin(
            "bookmarks",
            "Bookmarks",
            "Bookmark files, headings, blocks, searches and folders.",
            glyph::Bookmark,
            &[
                "toggle-bookmark",
                "bookmark-heading",
                "bookmark-block",
                "bookmark-search",
                "bookmark-folder",
                "bookmark-all-tabs",
                "new-bookmark-group",
                "show-bookmarks",
            ],
        ),
        "ribbon-bookmarks",
        "show-bookmarks",
    ),
    ribbon(
        plugin(
            "graph",
            "Graph view",
            "Visualise links between notes, globally and locally.",
            glyph::GitGraph,
            &[
                "graph-global",
                "graph-local",
                "graph-controls",
                "graph-animate",
                "graph-fit",
            ],
        ),
        "ribbon-graph",
        "graph-global",
    ),
    ribbon(
        tab(
            settings(
                plugin(
                    "canvas",
                    "Canvas",
                    "Infinite whiteboards of cards and connectors (.canvas files).",
                    glyph::SquareDashed,
                    &["new-canvas", "open-canvas"],
                ),
                &[setting(
                    "canvas_snap_objects",
                    "Snap to objects",
                    "Dragged cards snap to other cards' edges.",
                )],
            ),
            "canvas",
        ),
        "ribbon-canvas",
        "new-canvas",
    ),
    ribbon(
        tab(
            plugin(
                "drawings",
                "Drawings",
                "Excalidraw-compatible drawings (.excalidraw.md).",
                glyph::Pencil,
                &[
                    "new-drawing",
                    "open-drawing",
                    "export-drawing-svg",
                    "export-drawing-png",
                ],
            ),
            "files-links",
        ),
        "ribbon-drawing",
        "new-drawing",
    ),
    ribbon(
        tab(
            plugin(
                "daily-notes",
                "Daily notes",
                "Daily, weekly and other periodic notes.",
                glyph::CalendarDays,
                &[
                    "daily-note",
                    "weekly-note",
                    "monthly-note",
                    "quarterly-note",
                    "yearly-note",
                ],
            ),
            "templates",
        ),
        "ribbon-daily",
        "daily-note",
    ),
    ribbon(
        plugin(
            "quick-capture",
            "Quick capture",
            "Capture a thought into the inbox without leaving the note; global capture appends timestamped entries to Inbox.md for triage.",
            glyph::Zap,
            &["quick-capture", "global-capture", "inbox-triage"],
        ),
        "ribbon-quick-capture",
        "quick-capture",
    ),
    ribbon(
        tab(
            plugin(
                "command-palette",
                "Command palette",
                "Search and run any command (Ctrl+P). Settings stays reachable from the ribbon gear.",
                glyph::Command,
                &["open-command-palette"],
            ),
            "hotkeys",
        ),
        "ribbon-command",
        "open-command-palette",
    ),
    ribbon(
        tab(
            plugin(
                "calendar",
                "Calendar",
                "Month view of periodic notes in the sidebar.",
                glyph::CalendarRange,
                &["show-calendar"],
            ),
            "templates",
        ),
        "ribbon-calendar",
        "show-calendar",
    ),
    ribbon(
        tab(
            plugin(
                "templates",
                "Templates",
                "Insert template notes, with dynamic <% tp.* %> blocks.",
                glyph::CopyPlus,
                &["insert-template", "create-note-from-template"],
            ),
            "templates",
        ),
        "ribbon-templates",
        "insert-template",
    ),
    ribbon(
        plugin(
            "outline",
            "Outline",
            "The active note's headings as a navigable tree.",
            glyph::ListTree,
            &["show-outline"],
        ),
        "ribbon-outline",
        "show-outline",
    ),
    ribbon(
        tab(
            settings(
                plugin(
                    "backlinks",
                    "Backlinks",
                    "Linked and unlinked mentions, in the pane and in the document.",
                    glyph::Link2,
                    &["show-backlinks", "toggle-backlinks-in-document"],
                ),
                &[setting(
                    "backlinks_in_document",
                    "Backlinks in document",
                    "Show linked and unlinked mentions at the end of every note.",
                )],
            ),
            "editor",
        ),
        "ribbon-backlinks",
        "show-backlinks",
    ),
    ribbon(
        plugin(
            "links",
            "Links",
            "Outgoing links and unlinked mentions of the active note.",
            glyph::ArrowRight,
            &["show-links"],
        ),
        "ribbon-links",
        "show-links",
    ),
    ribbon(
        settings(
            plugin(
                "related-notes",
                "Related notes",
                "Notes related to the active one, found on-device.",
                glyph::Sparkles,
                &["show-related-notes", "show-link-suggestions"],
            ),
            &[setting(
                "local_ai_enabled",
                "On-device index",
                "Keep the local related-notes index up to date.",
            )],
        ),
        "ribbon-related",
        "show-related-notes",
    ),
    ribbon(
        plugin(
            "tags",
            "Tags view",
            "Browse and rename tags.",
            glyph::Tag,
            &["show-tags", "rename-tag"],
        ),
        "ribbon-tags",
        "show-tags",
    ),
    ribbon(
        tab(
            settings(
                plugin(
                    "git",
                    "Git",
                    "Source-control panel, version history and auto-commit.",
                    glyph::Merge,
                    &[
                        "show-git-panel",
                        "git-commit",
                        "git-pull",
                        "git-push",
                        "open-sync",
                        "git-sync-now",
                        "remote-sync-now",
                    ],
                ),
                &[setting(
                    "diff_show_commits",
                    "Show commits in diff",
                    "List recent commits alongside the working-tree diff.",
                )],
            ),
            "general",
        ),
        "ribbon-git",
        "show-git-panel",
    ),
    ribbon(
        plugin(
            "random-note",
            "Random note",
            "Open a random note from the vault or the current search.",
            glyph::Shuffle,
            &["random-note", "random-note-from-search"],
        ),
        "ribbon-random",
        "random-note",
    ),
    ribbon(
        plugin(
            "reports",
            "Vault reports",
            "Orphan, dead-end, broken-link and duplicate-title reports.",
            glyph::ClipboardList,
            &["show-reports"],
        ),
        "ribbon-reports",
        "show-reports",
    ),
    ribbon(
        tab(
            plugin(
                "ai",
                "AI panel",
                "Semantic search, AI chat and tag suggestions.",
                glyph::Sparkles,
                &[
                    "show-ai-panel",
                    "semantic-search",
                    "ai-chat",
                    "suggest-tags",
                ],
            ),
            "ai",
        ),
        "ribbon-ai",
        "show-ai-panel",
    ),
    ribbon(
        plugin(
            "vault-statistics",
            "Vault statistics",
            "Note, word, link and tag counts with a growth chart.",
            glyph::ChartColumn,
            &["show-vault-statistics"],
        ),
        "ribbon-vault-stats",
        "show-vault-statistics",
    ),
    ribbon(
        settings(
            plugin(
                "flashcards",
                "Flashcards",
                "Spaced-repetition review of Q::/A::, #flashcard and cloze cards in your notes (SM-2).",
                glyph::Layers,
                &["open-flashcards", "export-flashcards-anki"],
            ),
            &[setting(
                "flashcards_include_cloze",
                "Include cloze cards",
                "Review {{c1::…}} cloze deletions alongside Q/A cards.",
            )],
        ),
        "ribbon-flashcards",
        "open-flashcards",
    ),
    ribbon(
        settings(
            plugin(
                "study-mode",
                "Study mode",
                "Exam countdowns, syllabus checklist progress, revision due and a pomodoro timer.",
                glyph::BookOpen,
                &["open-study-mode", "toggle-pomodoro"],
            ),
            &[setting(
                "study_auto_break",
                "Auto-start break",
                "Start the pomodoro break automatically when focus ends.",
            )],
        ),
        "ribbon-study",
        "open-study-mode",
    ),
    // Bottom cluster.
    ribbon(
        plugin(
            "workspaces",
            "Workspaces",
            "Save and restore named pane layouts.",
            glyph::LayoutGrid,
            &["manage-workspaces", "save-workspace-layout"],
        ),
        "ribbon-workspaces",
        "manage-workspaces",
    ),
    ribbon(
        essential(plugin(
            "vault-switcher",
            "Vault switcher",
            "Open another vault. Always on, so a vault is always reachable.",
            glyph::Vault,
            &["switch-vault", "open-vault"],
        )),
        "ribbon-vaults",
        "switch-vault",
    ),
    ribbon(
        essential(plugin(
            "settings",
            "Settings",
            "The settings modal. Always on, so plugins can always be turned back on.",
            glyph::Settings,
            &["open-settings", "open-hotkeys"],
        )),
        "ribbon-settings",
        "open-settings",
    ),
    ribbon(
        essential(plugin(
            "help",
            "Help",
            "Help and keyboard reference. Always on.",
            glyph::CircleQuestionMark,
            &["open-help"],
        )),
        "ribbon-help",
        "open-help",
    ),
    // Modules without a ribbon button.
    tab(
        plugin(
            "properties",
            "Properties view",
            "Frontmatter properties across the vault.",
            glyph::SquarePen,
            &["show-properties"],
        ),
        "editor",
    ),
    tab(
        settings(
            plugin(
                "page-preview",
                "Page preview",
                "Hover a wikilink to preview the note it names.",
                glyph::Eye,
                &[],
            ),
            &[setting(
                "page_preview_require_ctrl",
                "Require Ctrl on hover",
                "Only preview while Ctrl (Cmd on macOS) is held.",
            )],
        ),
        "editor",
    ),
    plugin(
        "quick-switcher",
        "Quick switcher",
        "Find or create a note by name (Ctrl+O).",
        glyph::Search,
        &["quick-switcher"],
    ),
    plugin(
        "bases",
        "Bases",
        "Database views over note properties (.base files).",
        glyph::Table,
        &["new-base", "open-base"],
    ),
    plugin(
        "kanban",
        "Kanban",
        "Markdown-backed boards.",
        glyph::LayoutGrid,
        &["new-kanban-board", "toggle-kanban-board"],
    ),
    plugin(
        "slides",
        "Slides",
        "Present a note as slides, and export the deck.",
        glyph::Presentation,
        &[
            "start-presentation",
            "export-slides-html",
            "export-slides-pdf",
        ],
    ),
    plugin(
        "mind-map",
        "Mind map",
        "The active note's headings and links as a map.",
        glyph::Network,
        &["open-mind-map"],
    ),
    plugin(
        "terminal",
        "Terminal",
        "Integrated terminal panel.",
        glyph::SquareTerminal,
        &["toggle-terminal", "new-terminal"],
    ),
    tab(
        plugin(
            "linter",
            "Linter",
            "Format-on-save rules for YAML, headings and spacing.",
            glyph::ListChecks,
            &["lint-current-file", "lint-vault"],
        ),
        "linter",
    ),
    plugin(
        "voice-to-text",
        "Voice to text",
        "Transcribe recordings with a system whisper engine; model downloads on demand, never bundled.",
        glyph::AudioLines,
        &["voice-to-text"],
    ),
    plugin(
        "backup-health",
        "Backup health",
        "Scheduled zip backups of the vault with retention, optional password encryption and restore-test verification.",
        glyph::ShieldCheck,
        &["backup-now", "backup-health"],
    ),
    plugin(
        "audio-recorder",
        "Audio recorder",
        "Record audio into the vault.",
        glyph::Mic,
        &["record-audio"],
    ),
    plugin(
        "tasks",
        "Tasks",
        "Task creation and queries across the vault.",
        glyph::ListTodo,
        &[
            "create-task",
            "edit-task",
            "insert-tasks-query",
            "show-tasks",
        ],
    ),
    settings(
        plugin(
            "task-reminders",
            "Task reminders",
            "Remind about 📅 / due:: task dates and .todo card dues, with lead time, quiet hours and snooze. Fires only while MindVault runs.",
            glyph::Clock,
            &["check-task-reminders"],
        ),
        &[
            setting(
                "reminders_system_notifications",
                "System notifications",
                "Also send an OS notification when a reminder fires (the in-app toast always shows).",
            ),
            setting(
                "reminders_quiet_hours",
                "Quiet hours",
                "Hold reminders between 22:00 and 07:00; they fire after, never dropped.",
            ),
        ],
    ),
    plugin(
        "dataview",
        "Dataview",
        "Query blocks over note properties.",
        glyph::Table,
        &["insert-dataview-query", "insert-chart-block"],
    ),
    plugin(
        "file-recovery",
        "File recovery",
        "Snapshots and version history for notes.",
        glyph::Clock,
        &["file-recovery", "version-history"],
    ),
    plugin(
        "ocr-search",
        "OCR search",
        "Text inside image attachments, OCR'd in the background with tesseract when installed (not bundled), plus PDF text layers — all searchable.",
        glyph::FileImage,
        &["scan-attachments-ocr"],
    ),
    plugin(
        "duplicate-merge",
        "Duplicate merge",
        "Near-duplicate notes by shared phrasing, merged only after you confirm, with an undo manifest.",
        glyph::Copy,
        &["show-duplicates"],
    ),
    tab(
        settings(
            plugin(
                "web-viewer",
                "Web viewer",
                "Reader-mode web pages and clipping into notes.",
                glyph::Globe,
                &["open-web-viewer", "save-web-clip"],
            ),
            &[
                setting(
                    "web_ctrl_click_viewer",
                    "Ctrl+click opens viewer",
                    "Ctrl/Cmd+click a web link opens the reader-mode viewer.",
                ),
                setting(
                    "link_previews_enabled",
                    "Link preview cards",
                    "Fetch Open Graph metadata for link preview cards.",
                ),
            ],
        ),
        "editor",
    ),
    plugin(
        "web-clipper",
        "Web clipper",
        "Clip a URL into a note with its source (SSRF-guarded fetch, images to attachments).",
        glyph::Scissors,
        &["clip-url", "copy-clip-bookmarklet"],
    ),
    plugin(
        "link-bucket",
        "Link bucket",
        "Save a link in two clicks (Ctrl+Shift+L): fetched in the background into links/ with title, description and readable body, indexed in links/index.md, retried until it lands.",
        glyph::BookmarkPlus,
        &["save-link", "open-link-bucket"],
    ),
    plugin(
        "citations",
        "Citations",
        "DOI/arXiv/ISBN/URL lookup into references.bib with [@citekey] insertion.",
        glyph::Quote,
        &["insert-citation", "insert-reference-list"],
    ),
    plugin(
        "share-note",
        "Share note",
        "Share one note as standalone HTML or a secret GitHub gist.",
        glyph::Share,
        &["share-note"],
    ),
    tab(
        settings(
            plugin(
                "suggestions",
                "Ghost suggestions",
                "Faint completion after the caret while writing prose. Tab accepts, any other key ignores; never in code, links or math.",
                glyph::Sparkles,
                &[],
            ),
            &[
                setting(
                    "suggest_source_vault",
                    "Vault vocabulary",
                    "Words, titles, headings and tags from this vault, ranked first.",
                ),
                setting(
                    "suggest_source_dictionary",
                    "English dictionary",
                    "The built-in frequency dictionary of common English words.",
                ),
                setting(
                    "suggest_source_next_word",
                    "Next-word prediction",
                    "Predict the next word after a space, learned from this vault.",
                ),
                setting(
                    "suggest_source_spell",
                    "Spell correction",
                    "Offer a correction ghost for a word one edit from a common word.",
                ),
            ],
        ),
        "editor",
    ),
];

pub fn by_id(id: &str) -> Option<&'static BuiltinPlugin> {
    BUILTIN_PLUGINS.iter().find(|plugin| plugin.id == id)
}

/// The plugin a command belongs to, if any.
pub fn plugin_for_command(command_id: &str) -> Option<&'static BuiltinPlugin> {
    BUILTIN_PLUGINS
        .iter()
        .find(|plugin| plugin.commands.contains(&command_id))
}

/// Whether a plugin is on, given the persisted disabled set.
/// Essential plugins are always on, whatever a hand-edited state
/// file says; unknown ids are off (they are not plugins).
pub fn enabled(disabled: &BTreeSet<String>, id: &str) -> bool {
    match by_id(id) {
        Some(plugin) => plugin.essential || (plugin.default_enabled && !disabled.contains(id)),
        None => false,
    }
}

/// Key under which a plugin's ribbon visibility is stored in the
/// per-vault plugin-settings map.
pub fn ribbon_key(id: &str) -> String {
    format!("{id}.ribbon")
}

/// Whether the plugin's ribbon button shows (default: yes). The
/// enabled switch is separate: off hides the button regardless.
pub fn ribbon_visible(values: &BTreeMap<String, bool>, id: &str) -> bool {
    values.get(&ribbon_key(id)).copied().unwrap_or(true)
}

/// Drop unknown/essential ids from a persisted disabled set, and
/// migrate the pre-registry shape: Calendar used to ride on
/// Daily notes, so a vault that had daily-notes off keeps the
/// calendar off too until the user turns it on.
pub fn sanitize_disabled(ids: impl IntoIterator<Item = String>) -> BTreeSet<String> {
    let mut disabled: BTreeSet<String> = ids
        .into_iter()
        .filter(|id| by_id(id).is_some_and(|plugin| !plugin.essential))
        .collect();
    if disabled.contains("daily-notes") {
        disabled.insert("calendar".to_string());
    }
    disabled
}

// ---- Ribbon order -----------------------------------------------------------
//
// The movable ribbon plugins (every ribbon plugin except the
// essential bottom cluster) have a user order, persisted per vault
// as `plugin_order`. Turning a plugin off never touches the
// order, so turning it back on restores it in its saved place —
// not appended at the end. Essential plugins are pinned below
// the separator in registry order and are never in the list.

/// Movable ribbon plugins in registry (default) order: core
/// navigation first, then views, then tools, workspaces last
/// above the pinned essential cluster.
pub fn movable_ribbon_plugins() -> Vec<&'static BuiltinPlugin> {
    BUILTIN_PLUGINS
        .iter()
        .filter(|plugin| plugin.ribbon.is_some() && !plugin.essential)
        .collect()
}

/// Essential ribbon plugins, pinned at the ribbon's bottom.
pub fn essential_ribbon_plugins() -> Vec<&'static BuiltinPlugin> {
    BUILTIN_PLUGINS
        .iter()
        .filter(|plugin| plugin.ribbon.is_some() && plugin.essential)
        .collect()
}

/// The default movable order (registry order).
pub fn default_order() -> Vec<String> {
    movable_ribbon_plugins()
        .iter()
        .map(|plugin| plugin.id.to_string())
        .collect()
}

/// Sanitise a persisted order: unknown/essential/non-ribbon ids
/// and duplicates drop; plugins missing from the saved list (new
/// in this version, or a hand-trimmed file) insert at their
/// registry default position relative to their neighbours, so a
/// new plugin appears where the registry puts it instead of
/// piling up at the end. Always returns every movable id once.
pub fn sanitize_order(saved: &[String]) -> Vec<String> {
    let defaults = default_order();
    let mut order: Vec<String> = Vec::new();
    for id in saved {
        if defaults.contains(id) && !order.contains(id) {
            order.push(id.clone());
        }
    }
    for (index, id) in defaults.iter().enumerate() {
        if order.contains(id) {
            continue;
        }
        // After the nearest preceding default neighbour present,
        // else before the nearest following one, else at the end.
        let after = defaults[..index]
            .iter()
            .rev()
            .find_map(|neighbour| order.iter().position(|kept| kept == neighbour));
        let at = match after {
            Some(position) => position + 1,
            // No preceding default neighbour kept: it belongs at
            // the front (only the first default plugin, or a
            // saved order that kept nothing before it).
            None => 0,
        };
        order.insert(at, id.clone());
    }
    order
}

/// Movable ribbon plugins in the user's order.
pub fn ordered_ribbon_plugins(saved: &[String]) -> Vec<&'static BuiltinPlugin> {
    sanitize_order(saved)
        .iter()
        .filter_map(|id| by_id(id))
        .collect()
}

/// Every plugin in Settings-list order: movable ribbon plugins in
/// the user's order (mirrors the ribbon), then the pinned
/// essential cluster, then modules without a ribbon button.
pub fn settings_list_order(saved: &[String]) -> Vec<&'static BuiltinPlugin> {
    let mut list = ordered_ribbon_plugins(saved);
    list.extend(essential_ribbon_plugins());
    list.extend(
        BUILTIN_PLUGINS
            .iter()
            .filter(|plugin| plugin.ribbon.is_none()),
    );
    list
}

/// The ribbon buttons actually painted, top to bottom: movable
/// plugins in the user's order that are enabled and shown, then
/// the essential cluster. A disabled plugin is absent entirely
/// (no gap); re-enabling reinserts it at its ordered place.
/// `extra_hidden` covers dedicated toggles (Git integration).
pub fn visible_ribbon_ids(
    saved_order: &[String],
    disabled: &BTreeSet<String>,
    values: &BTreeMap<String, bool>,
    extra_hidden: &BTreeSet<String>,
) -> Vec<&'static str> {
    let mut ids: Vec<&'static str> = ordered_ribbon_plugins(saved_order)
        .into_iter()
        .filter(|plugin| {
            enabled(disabled, plugin.id)
                && ribbon_visible(values, plugin.id)
                && !extra_hidden.contains(plugin.id)
        })
        .map(|plugin| plugin.id)
        .collect();
    ids.extend(essential_ribbon_plugins().iter().map(|plugin| plugin.id));
    ids
}

/// Move one movable plugin by `delta` places (Settings up/down,
/// ribbon menu). Returns the new order, or `None` if the move
/// is impossible (essential/unknown, or already at that end).
pub fn move_in_order(saved: &[String], id: &str, delta: isize) -> Option<Vec<String>> {
    let mut order = sanitize_order(saved);
    let from = order.iter().position(|kept| kept == id)?;
    let to = from.checked_add_signed(delta)?;
    if to >= order.len() {
        return None;
    }
    let moved = order.remove(from);
    order.insert(to, moved);
    Some(order)
}

/// Apply a drag drop: `id` lands after `after` / before `before`
/// (its visible neighbours at release; either may be `None` at
/// an end, and hidden plugins between them keep their places).
/// Returns `None` for essential/unknown ids or a no-op landing.
pub fn drop_in_order(
    saved: &[String],
    id: &str,
    after: Option<&str>,
    before: Option<&str>,
) -> Option<Vec<String>> {
    let mut order = sanitize_order(saved);
    let from = order.iter().position(|kept| kept == id)?;
    order.remove(from);
    let at = if let Some(after) = after.filter(|after| *after != id) {
        order.iter().position(|kept| kept == after)? + 1
    } else if let Some(before) = before.filter(|before| *before != id) {
        order.iter().position(|kept| kept == before)?
    } else if after.is_none() && before.is_none() {
        // Released with no painted neighbours: only meaningful
        // when it was the sole visible button — keep it put.
        return None;
    } else {
        // Neighbour was itself; already there.
        return None;
    };
    order.insert(at, id.to_string());
    (order != sanitize_order(saved)).then_some(order)
}

/// Drop plugin-setting values that name no registered plugin
/// (hand-edited or from a removed module), so the persisted map
/// cannot grow without bound.
pub fn sanitize_settings(values: &BTreeMap<String, bool>) -> BTreeMap<String, bool> {
    values
        .iter()
        .filter(|(key, _)| {
            key.rsplit_once('.')
                .is_some_and(|(id, _)| by_id(id).is_some())
        })
        .map(|(key, value)| (key.clone(), *value))
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_ids_commands_and_ribbon_are_consistent() {
        let mut ids = HashSet::new();
        let mut commands = HashSet::new();
        let mut ribbon_ids = HashSet::new();
        for plugin in BUILTIN_PLUGINS {
            assert!(ids.insert(plugin.id), "duplicate plugin {}", plugin.id);
            assert!(!plugin.name.is_empty() && !plugin.description.is_empty());
            for command in plugin.commands {
                assert!(
                    crate::commands::COMMANDS
                        .iter()
                        .any(|registered| registered.id == *command),
                    "{} names unknown command {command}",
                    plugin.id
                );
                assert!(commands.insert(*command), "{command} in two plugins");
                assert_eq!(plugin_for_command(command).map(|p| p.id), Some(plugin.id));
            }
            if let Some(ribbon) = &plugin.ribbon {
                assert!(
                    ribbon_ids.insert(ribbon.element_id),
                    "duplicate ribbon {}",
                    ribbon.element_id
                );
                assert!(
                    plugin.commands.contains(&ribbon.command),
                    "{} ribbon command {} not owned",
                    plugin.id,
                    ribbon.command
                );
            }
            let mut keys = HashSet::new();
            for setting in plugin.settings {
                assert!(keys.insert(setting.key), "{} dup setting", plugin.id);
            }
            if let Some(tab) = plugin.tab {
                assert!(
                    crate::settings::SettingsTab::from_id(tab).is_some(),
                    "{} names unknown settings tab {tab}",
                    plugin.id
                );
            }
        }
    }

    #[test]
    fn every_ribbon_button_is_a_plugin() {
        // The paint code's element ids, pinned here so a new ribbon
        // button cannot land without registering its plugin.
        let registered: HashSet<&str> = BUILTIN_PLUGINS
            .iter()
            .filter_map(|plugin| plugin.ribbon.as_ref().map(|r| r.element_id))
            .collect();
        for element_id in [
            "ribbon-files",
            "ribbon-search",
            "ribbon-bookmarks",
            "ribbon-graph",
            "ribbon-canvas",
            "ribbon-drawing",
            "ribbon-daily",
            "ribbon-quick-capture",
            "ribbon-command",
            "ribbon-calendar",
            "ribbon-templates",
            "ribbon-outline",
            "ribbon-backlinks",
            "ribbon-links",
            "ribbon-related",
            "ribbon-tags",
            "ribbon-git",
            "ribbon-random",
            "ribbon-reports",
            "ribbon-ai",
            "ribbon-vault-stats",
            "ribbon-flashcards",
            "ribbon-study",
            "ribbon-workspaces",
            "ribbon-vaults",
            "ribbon-settings",
            "ribbon-help",
        ] {
            assert!(registered.contains(element_id), "{element_id} unregistered");
        }
        assert_eq!(registered.len(), 27);
    }

    #[test]
    fn essential_plugins_cannot_be_disabled_and_legacy_migrates() {
        let disabled = sanitize_disabled([
            "settings".to_string(),
            "graph".to_string(),
            "daily-notes".to_string(),
            "nope".to_string(),
        ]);
        assert!(!disabled.contains("settings"));
        assert!(disabled.contains("graph"));
        assert!(disabled.contains("calendar"), "legacy daily-notes split");
        assert!(enabled(&disabled, "settings"));
        assert!(!enabled(&disabled, "graph"));
        assert!(!enabled(&disabled, "nope"));
        let values = sanitize_settings(&BTreeMap::from([
            ("graph.ribbon".to_string(), false),
            ("nope.ribbon".to_string(), false),
        ]));
        assert_eq!(values.len(), 1);
        assert!(!ribbon_visible(&values, "graph"));
        assert!(ribbon_visible(&values, "search"));
    }

    #[test]
    fn order_sanitizes_migrates_and_pins_essentials() {
        // Unknown, essential, non-ribbon and duplicate ids drop;
        // missing plugins reinsert at their default neighbours.
        let saved = vec![
            "graph".to_string(),
            "settings".to_string(),
            "nope".to_string(),
            "graph".to_string(),
            "properties".to_string(),
            "search".to_string(),
        ];
        let order = sanitize_order(&saved);
        assert_eq!(order.len(), movable_ribbon_plugins().len());
        // Saved relative order wins (graph before search, the
        // reverse of default); missing plugins land by their
        // default neighbours: file-explorer first, bookmarks
        // (default after search) right after search.
        let at = |id: &str| order.iter().position(|kept| kept == id).unwrap();
        assert_eq!(order[0], "file-explorer");
        assert!(at("graph") < at("search"));
        assert_eq!(at("bookmarks"), at("search") + 1);
        assert!(!order.iter().any(|id| id == "settings"));
        // Empty saved order is exactly the default.
        assert_eq!(sanitize_order(&[]), default_order());
        // Settings list: movable in order, essentials pinned
        // after them, non-ribbon modules last, all exactly once.
        let list = settings_list_order(&saved);
        assert_eq!(list.len(), BUILTIN_PLUGINS.len());
        let essential_at = list.iter().position(|p| p.essential).unwrap();
        assert!(list[..essential_at].iter().all(|p| p.ribbon.is_some()));
        assert!(
            list[essential_at..essential_at + 3]
                .iter()
                .all(|p| p.essential)
        );
    }

    #[test]
    fn off_disappears_and_on_returns_to_saved_place() {
        // Custom order with graph in the middle.
        let mut order = default_order();
        order.retain(|id| id != "graph");
        order.insert(5, "graph".to_string());
        let values = BTreeMap::new();
        let none = BTreeSet::new();
        let before = visible_ribbon_ids(&order, &none, &values, &none);
        assert_eq!(before.iter().position(|id| *id == "graph"), Some(5));

        // Off: gone entirely, neighbours close the gap, order
        // itself untouched. Several plugins, incl. middle ones.
        for off in ["graph", "outline", "file-explorer", "workspaces"] {
            let disabled = BTreeSet::from([off.to_string()]);
            let hidden = visible_ribbon_ids(&order, &disabled, &values, &none);
            assert!(!hidden.contains(&off), "{off} still painted");
            assert_eq!(hidden.len(), before.len() - 1);
            // Back on: exactly its saved place, not the end.
            let restored = visible_ribbon_ids(&order, &none, &values, &none);
            assert_eq!(restored, before, "{off} did not return in place");
        }
        // Show-in-ribbon off hides the button but is a separate
        // switch from Enabled; essentials always paint last.
        let values = BTreeMap::from([("graph.ribbon".to_string(), false)]);
        let hidden = visible_ribbon_ids(&order, &none, &values, &none);
        assert!(!hidden.contains(&"graph"));
        assert_eq!(
            &hidden[hidden.len() - 3..],
            ["vault-switcher", "settings", "help"]
        );
    }

    #[test]
    fn move_and_drop_reorder_within_movable_only() {
        let order = default_order();
        let moved = move_in_order(&order, "graph", -2).unwrap();
        assert_eq!(moved[1], "graph");
        assert!(move_in_order(&order, "file-explorer", -1).is_none());
        assert!(move_in_order(&order, "settings", -1).is_none());
        assert!(move_in_order(&order, "nope", 1).is_none());

        // Drag graph to the very top / bottom of the movable list.
        let top = drop_in_order(&order, "graph", None, Some("file-explorer")).unwrap();
        assert_eq!(top[0], "graph");
        let bottom = drop_in_order(&order, "graph", Some("workspaces"), None).unwrap();
        assert_eq!(bottom.last().map(String::as_str), Some("graph"));
        // Drop between visible neighbours with a hidden plugin in
        // between keeps the hidden one's place.
        let landed = drop_in_order(&order, "tags", Some("search"), Some("graph")).unwrap();
        let at = |id: &str| landed.iter().position(|kept| kept == id).unwrap();
        assert!(at("search") < at("tags") && at("tags") < at("bookmarks"));
        assert!(drop_in_order(&order, "settings", None, Some("graph")).is_none());
        assert!(drop_in_order(&order, "graph", Some("bookmarks"), Some("canvas")).is_none());
    }
}
