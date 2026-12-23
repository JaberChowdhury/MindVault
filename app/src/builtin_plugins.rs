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
            "Capture a thought into the inbox without leaving the note.",
            glyph::Zap,
            &["quick-capture"],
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
                &["show-related-notes"],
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
            "ribbon-workspaces",
            "ribbon-vaults",
            "ribbon-settings",
            "ribbon-help",
        ] {
            assert!(registered.contains(element_id), "{element_id} unregistered");
        }
        assert_eq!(registered.len(), 25);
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
}
