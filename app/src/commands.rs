//! Command registry, command palette, and rebindable hotkeys.
//!
//! One registry ([`COMMANDS`]) is the single source of truth for every
//! command the app exposes: the palette lists it, the Hotkeys settings tab
//! edits it, the ribbon pins from it, and `NotesApp::init` binds its chords.
//! A command is data — id, title, category, default chord, icon — plus the
//! GPUI action its chord dispatches; what the command *does* lives in
//! `NotesApp::run_command`, which maps the id onto an existing app method.
//! Registering a command here without a dispatch arm would make it a dead
//! palette row, so the two are kept in lockstep (and a test pins the ids).
//!
//! Chords are stored canonically with a `primary` modifier (Cmd on macOS,
//! Ctrl elsewhere) so a binding saved on one platform means the same thing
//! on the other. User overrides persist in the global state file as
//! `id -> chord`, where an empty chord means "explicitly unbound" and a
//! missing entry means "use the default".
//!
//! Bezel-first: the palette UI is `ui::palette::CommandPalette` (its
//! bindings come from `ui::init`, and are also bound in [`bind_all`] so a
//! host that skipped `ui::init` still gets navigation keys), hotkey labels
//! are read back from the live keymap with `ui::keys::shortcut_in` so the
//! printed chord is the one that fires, and rows use the theme/stack
//! primitives. Known Bezel limits, worked around rather than forked:
//! `CommandPalette` items are fixed strings with a substring/prefix filter
//! (no fuzzy hook, no category/chord columns), so the entity is recreated
//! on each open with labels carrying category + chord, and the fuzzy scorer
//! below remains the registry's search API for when the component grows a
//! filter hook. `ui::pending` is for multi-stroke sequences; chords here
//! are single-stroke, so it does not apply. The scrim overlay matches
//! Settings/Help; `ui::popover::modal` needs a viewport size the render
//! path does not carry.
//!
//! Rebinding at runtime layers bindings the way GPUI expects: the new chord
//! is bound to the command's action and the old chord is bound to
//! `NoAction`, and a later binding wins the dispatch. Context-scoped
//! bindings (the editor's, a text field's) are deeper than these global
//! ones, so taking a chord away here never steals it from the editor.

use std::collections::BTreeMap;

use gpui::{
    Action, AnyElement, App, Context, InteractiveElement as _, KeyBinding, NoAction, SharedString,
    Window, actions, prelude::*, px,
};
use theme::Theme;
use ui::icons::glyph;
use ui::stack;

use crate::app::NotesApp;

actions!(
    mindvault_commands,
    [
        CmdOpenPalette,
        CmdNewNote,
        CmdNewFolder,
        CmdDailyNote,
        CmdSaveNote,
        CmdSaveAll,
        CmdCloseTab,
        CmdCloseAllTabs,
        CmdNextTab,
        CmdPreviousTab,
        CmdDuplicateNote,
        CmdRenameNote,
        CmdDeleteNote,
        CmdToggleBookmark,
        CmdCopyNotePath,
        CmdRevealNote,
        CmdOpenNoteDefaultApp,
        CmdMergeNote,
        CmdExportPdf,
        CmdVersionHistory,
        CmdFileRecovery,
        CmdOpenVault,
        CmdSwitchVault,
        CmdQuickSwitcher,
        CmdShowFiles,
        CmdShowSearch,
        CmdShowBookmarks,
        CmdShowTags,
        CmdShowOutline,
        CmdShowBacklinks,
        CmdShowProperties,
        CmdGraphGlobal,
        CmdGraphLocal,
        CmdToggleLeftSidebar,
        CmdToggleRightSidebar,
        CmdToggleSource,
        CmdToggleReadableLength,
        CmdGoBack,
        CmdGoForward,
        CmdOpenSettings,
        CmdOpenHotkeys,
        CmdOpenHelp,
        CmdToggleAutosave,
        CmdToggleGit,
        CmdSplitRight,
        CmdSplitDown,
        CmdClosePane,
        CmdFocusOtherPane,
        CmdSaveWorkspace,
        CmdLoadWorkspace,
        CmdManageWorkspaces,
    ]
);

/// How many commands may be pinned to the ribbon (Commander-lite).
pub(crate) const MAX_PINNED: usize = 8;

/// One registered command. `default_chord` is canonical (see [`Chord`]);
/// `None` means the command ships unbound and can be given a chord in
/// Settings → Hotkeys.
pub(crate) struct Command {
    pub(crate) id: &'static str,
    pub(crate) title: &'static str,
    pub(crate) category: &'static str,
    pub(crate) description: &'static str,
    /// Extra words the fuzzy filter matches against.
    #[allow(dead_code)] // read by fuzzy_score; Bezel palette filter is substring-only for now
    pub(crate) keywords: &'static str,
    pub(crate) default_chord: Option<&'static str>,
    pub(crate) icon: &'static [u8],
    action: fn() -> Box<dyn Action>,
}

macro_rules! command {
    ($id:literal, $title:literal, $category:literal, $description:literal, $keywords:literal, $chord:expr, $icon:expr, $action:ident) => {
        Command {
            id: $id,
            title: $title,
            category: $category,
            description: $description,
            keywords: $keywords,
            default_chord: $chord,
            icon: $icon,
            action: || Box::new($action),
        }
    };
}

/// Every command the app can run. Only actions that truly exist are
/// registered; each id has a dispatch arm in `NotesApp::run_command`.
pub(crate) const COMMANDS: &[Command] = &[
    command!(
        "open-command-palette",
        "Open command palette",
        "App",
        "Search and run any command",
        "commands run",
        Some("primary-p"),
        glyph::Command,
        CmdOpenPalette
    ),
    command!(
        "new-note",
        "New note",
        "File",
        "Create a new note",
        "create untitled",
        Some("primary-n"),
        glyph::FilePlus,
        CmdNewNote
    ),
    command!(
        "new-folder",
        "New folder",
        "File",
        "Create a new folder",
        "create directory",
        None,
        glyph::FolderPlus,
        CmdNewFolder
    ),
    command!(
        "daily-note",
        "Open daily note",
        "File",
        "Open (or create) today's daily note",
        "today journal calendar",
        Some("primary-shift-d"),
        glyph::CalendarDays,
        CmdDailyNote
    ),
    command!(
        "save-note",
        "Save note",
        "File",
        "Save the active note",
        "write",
        Some("primary-s"),
        glyph::Save,
        CmdSaveNote
    ),
    command!(
        "save-all-notes",
        "Save all notes",
        "File",
        "Save every note with unsaved changes",
        "write flush",
        Some("primary-shift-s"),
        glyph::Save,
        CmdSaveAll
    ),
    command!(
        "close-tab",
        "Close tab",
        "File",
        "Close the active tab",
        "note",
        Some("primary-w"),
        glyph::X,
        CmdCloseTab
    ),
    command!(
        "close-all-tabs",
        "Close all tabs",
        "File",
        "Close every open tab",
        "notes",
        None,
        glyph::X,
        CmdCloseAllTabs
    ),
    command!(
        "next-tab",
        "Next tab",
        "Navigate",
        "Switch to the next open tab",
        "cycle",
        Some("primary-pagedown"),
        glyph::ChevronRight,
        CmdNextTab
    ),
    command!(
        "previous-tab",
        "Previous tab",
        "Navigate",
        "Switch to the previous open tab",
        "cycle",
        Some("primary-pageup"),
        glyph::ChevronLeft,
        CmdPreviousTab
    ),
    command!(
        "duplicate-note",
        "Duplicate note",
        "File",
        "Make a copy of the active note",
        "copy clone",
        None,
        glyph::CopyPlus,
        CmdDuplicateNote
    ),
    command!(
        "rename-note",
        "Rename note",
        "File",
        "Rename the active note (links are rewritten)",
        "move title",
        None,
        glyph::Pencil,
        CmdRenameNote
    ),
    command!(
        "delete-note",
        "Delete note",
        "File",
        "Move the active note to trash",
        "trash remove",
        None,
        glyph::Trash,
        CmdDeleteNote
    ),
    command!(
        "toggle-bookmark",
        "Toggle bookmark",
        "File",
        "Bookmark or unbookmark the active note",
        "star favorite",
        Some("primary-d"),
        glyph::Bookmark,
        CmdToggleBookmark
    ),
    command!(
        "copy-note-path",
        "Copy note path",
        "File",
        "Copy the active note's path to the clipboard",
        "clipboard",
        None,
        glyph::Copy,
        CmdCopyNotePath
    ),
    command!(
        "reveal-note",
        "Reveal note in file manager",
        "File",
        "Show the active note in the system file manager",
        "finder explorer show",
        None,
        glyph::FolderSearch,
        CmdRevealNote
    ),
    command!(
        "open-note-default-app",
        "Open note in default app",
        "File",
        "Open the active note with its default application",
        "external",
        None,
        glyph::ExternalLink,
        CmdOpenNoteDefaultApp
    ),
    command!(
        "merge-note",
        "Merge note into…",
        "File",
        "Merge the active note into another note",
        "combine",
        None,
        glyph::Merge,
        CmdMergeNote
    ),
    command!(
        "export-pdf",
        "Export to PDF",
        "File",
        "Export the active note as a PDF",
        "print share",
        None,
        glyph::FileDown,
        CmdExportPdf
    ),
    command!(
        "version-history",
        "Version history",
        "File",
        "Show the active note's git history",
        "git commits diff",
        None,
        glyph::RotateCcw,
        CmdVersionHistory
    ),
    command!(
        "file-recovery",
        "File recovery",
        "File",
        "Browse snapshots of the active note",
        "snapshots restore backup",
        None,
        glyph::Clock,
        CmdFileRecovery
    ),
    command!(
        "open-vault",
        "Open vault…",
        "Vault",
        "Pick a folder to open as a vault",
        "folder switch",
        None,
        glyph::Vault,
        CmdOpenVault
    ),
    command!(
        "switch-vault",
        "Switch vault",
        "Vault",
        "Switch between recent vaults",
        "recent",
        None,
        glyph::Vault,
        CmdSwitchVault
    ),
    command!(
        "quick-switcher",
        "Quick switcher",
        "Navigate",
        "Search notes by title and text",
        "open note search find",
        Some("primary-o"),
        glyph::Search,
        CmdQuickSwitcher
    ),
    command!(
        "show-files",
        "Show file explorer",
        "View",
        "Show the files panel",
        "explorer tree",
        None,
        glyph::Files,
        CmdShowFiles
    ),
    command!(
        "show-search",
        "Search in vault",
        "View",
        "Search titles and text across the vault",
        "find grep",
        Some("primary-shift-f"),
        glyph::Search,
        CmdShowSearch
    ),
    command!(
        "show-bookmarks",
        "Show bookmarks",
        "View",
        "Show the bookmarks panel",
        "starred",
        None,
        glyph::Bookmark,
        CmdShowBookmarks
    ),
    command!(
        "show-tags",
        "Show tags",
        "View",
        "Show the tags panel",
        "labels",
        Some("primary-shift-t"),
        glyph::Tag,
        CmdShowTags
    ),
    command!(
        "show-outline",
        "Show outline",
        "View",
        "Show the active note's outline",
        "headings toc",
        None,
        glyph::ListTree,
        CmdShowOutline
    ),
    command!(
        "show-backlinks",
        "Show backlinks",
        "View",
        "Show notes linking to the active note",
        "links mentions",
        None,
        glyph::Link2,
        CmdShowBacklinks
    ),
    command!(
        "show-properties",
        "Show properties",
        "View",
        "Show the active note's frontmatter properties",
        "frontmatter yaml metadata",
        None,
        glyph::SquarePen,
        CmdShowProperties
    ),
    command!(
        "graph-global",
        "Open graph view",
        "View",
        "Graph of every note and link in the vault",
        "links network",
        Some("primary-g"),
        glyph::GitGraph,
        CmdGraphGlobal
    ),
    command!(
        "graph-local",
        "Open local graph",
        "View",
        "Graph around the active note",
        "links neighbors",
        None,
        glyph::GitGraph,
        CmdGraphLocal
    ),
    command!(
        "toggle-left-sidebar",
        "Toggle left sidebar",
        "View",
        "Show or hide the left sidebar",
        "panel explorer",
        Some("primary-shift-b"),
        glyph::PanelLeft,
        CmdToggleLeftSidebar
    ),
    command!(
        "toggle-right-sidebar",
        "Toggle right sidebar",
        "View",
        "Show or hide the right sidebar",
        "panel inspector",
        Some("primary-shift-r"),
        glyph::PanelRight,
        CmdToggleRightSidebar
    ),
    command!(
        "toggle-source-mode",
        "Toggle source mode",
        "Editor",
        "Switch between live preview and source mode",
        "markdown raw edit",
        Some("primary-shift-e"),
        glyph::Code,
        CmdToggleSource
    ),
    command!(
        "toggle-readable-line-length",
        "Toggle readable line length",
        "Editor",
        "Limit the editor to a readable maximum line length",
        "width wrap",
        None,
        glyph::TextWrap,
        CmdToggleReadableLength
    ),
    command!(
        "go-back",
        "Go back",
        "Navigate",
        "Back to the previously visited note",
        "history previous",
        Some("primary-alt-left"),
        glyph::ArrowLeft,
        CmdGoBack
    ),
    command!(
        "go-forward",
        "Go forward",
        "Navigate",
        "Forward to the next visited note",
        "history next",
        Some("primary-alt-right"),
        glyph::ArrowRight,
        CmdGoForward
    ),
    command!(
        "open-settings",
        "Open settings",
        "App",
        "Open the settings dialog",
        "preferences options",
        Some("primary-,"),
        glyph::Settings,
        CmdOpenSettings
    ),
    command!(
        "open-hotkeys",
        "Open hotkey settings",
        "App",
        "Rebind keyboard shortcuts",
        "shortcuts keyboard bindings",
        None,
        glyph::Keyboard,
        CmdOpenHotkeys
    ),
    command!(
        "open-help",
        "Open help",
        "App",
        "Keyboard shortcuts and help",
        "shortcuts about",
        Some("f1"),
        glyph::CircleQuestionMark,
        CmdOpenHelp
    ),
    command!(
        "toggle-autosave",
        "Toggle autosave",
        "App",
        "Save dirty notes automatically after a pause",
        "save automatic",
        None,
        glyph::Clock,
        CmdToggleAutosave
    ),
    command!(
        "toggle-git-integration",
        "Toggle Git integration",
        "App",
        "Show git status and version history",
        "version control",
        None,
        glyph::GitGraph,
        CmdToggleGit
    ),
    // Obsidian ships no default chord for split/focus/workspace
    // commands, so these register unbound (rebindable in Hotkeys).
    command!(
        "split-right",
        "Split right",
        "View",
        "Open a second pane to the right with the active note",
        "pane split vertical",
        None,
        glyph::PanelRight,
        CmdSplitRight
    ),
    command!(
        "split-down",
        "Split down",
        "View",
        "Open a second pane below with the active note",
        "pane split horizontal",
        None,
        glyph::PanelBottom,
        CmdSplitDown
    ),
    command!(
        "close-pane",
        "Close pane",
        "View",
        "Close the focused editor pane",
        "split unsplit",
        None,
        glyph::X,
        CmdClosePane
    ),
    command!(
        "focus-other-pane",
        "Focus other pane",
        "View",
        "Move keyboard focus to the other editor pane",
        "split switch pane",
        None,
        glyph::ArrowRightLeft,
        CmdFocusOtherPane
    ),
    command!(
        "save-workspace-layout",
        "Save workspace layout",
        "View",
        "Save the current panes, tabs and sidebars under a name",
        "workspaces layout save",
        None,
        glyph::LayoutGrid,
        CmdSaveWorkspace
    ),
    command!(
        "load-workspace-layout",
        "Load workspace layout",
        "View",
        "Restore a saved workspace layout",
        "workspaces layout load switch",
        None,
        glyph::LayoutGrid,
        CmdLoadWorkspace
    ),
    command!(
        "manage-workspaces",
        "Manage workspace layouts",
        "View",
        "Save, load or delete named workspace layouts",
        "workspaces layout manage",
        None,
        glyph::LayoutGrid,
        CmdManageWorkspaces
    ),
];

pub(crate) fn command(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.id == id)
}

impl Command {
    /// A fresh boxed action, for binding and for `ui::keys` lookups.
    pub(crate) fn action_box(&self) -> Box<dyn Action> {
        (self.action)()
    }
}

/// Commands shown in the palette: everything except the palette itself.
/// `CommandPalette` reports selection by index into its items, so labels
/// and selection both go through this list.
pub(crate) fn palette_commands() -> Vec<&'static Command> {
    COMMANDS
        .iter()
        .filter(|command| command.id != "open-command-palette")
        .collect()
}

/// Palette row labels. Bezel's palette renders bare strings, so category
/// and the effective chord ride in the label (which also makes them
/// searchable); the chord is formatted by `ui::keys::printed`.
pub(crate) fn palette_labels(overrides: &Overrides, cx: &App) -> Vec<SharedString> {
    palette_commands()
        .iter()
        .map(|command| {
            let mut label = format!("{}  ·  {}", command.title, command.category);
            if let Some(chord) = effective_chord(command, overrides) {
                label.push_str(&format!(
                    "  ·  {}",
                    ui::keys::printed(&chord.gpui_chord(), cx)
                ));
            }
            SharedString::from(label)
        })
        .collect()
}

// ---- chords ---------------------------------------------------------------

/// A keyboard chord in canonical form. `primary` is the platform's main
/// accelerator (Cmd on macOS, Ctrl elsewhere); `control` and `platform`
/// only appear when they are *not* the primary modifier on this platform,
/// so equality means "the same fingers" on any OS.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Chord {
    pub(crate) primary: bool,
    pub(crate) control: bool,
    pub(crate) alt: bool,
    pub(crate) shift: bool,
    pub(crate) platform: bool,
    pub(crate) function: bool,
    pub(crate) key: String,
}

impl Chord {
    /// Parse a chord like `primary-shift-n`, `ctrl-alt-delete` or `f1`.
    /// Modifier aliases (`cmd`, `secondary`, `option`, …) are accepted and
    /// normalized; unknown modifiers and empty keys are rejected.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        if text.is_empty() {
            return None;
        }
        // A trailing `-` is the minus key itself (`primary--`).
        let (modifiers, key) = if let Some(head) = text.strip_suffix("--") {
            (head.to_string(), "-".to_string())
        } else {
            match text.rsplit_once('-') {
                Some((head, key)) => (head.to_string(), key.to_string()),
                None => (String::new(), text.clone()),
            }
        };
        let key = normalize_key(&key)?;
        let mut chord = Self {
            primary: false,
            control: false,
            alt: false,
            shift: false,
            platform: false,
            function: false,
            key,
        };
        if !modifiers.is_empty() {
            for token in modifiers.split('-') {
                match token {
                    "primary" | "secondary" | "mod" => chord.primary = true,
                    "ctrl" | "control" => {
                        if cfg!(target_os = "macos") {
                            chord.control = true;
                        } else {
                            chord.primary = true;
                        }
                    }
                    "cmd" | "command" | "meta" => {
                        if cfg!(target_os = "macos") {
                            chord.primary = true;
                        } else {
                            chord.platform = true;
                        }
                    }
                    "super" | "win" | "windows" => chord.platform = true,
                    "alt" | "option" | "opt" => chord.alt = true,
                    "shift" => chord.shift = true,
                    "fn" | "function" => chord.function = true,
                    _ => return None,
                }
            }
        }
        Some(chord)
    }

    /// The chord as captured from a live keystroke, or `None` when the
    /// keystroke is only modifiers (capture keeps waiting).
    pub(crate) fn from_keystroke(keystroke: &gpui::Keystroke) -> Option<Self> {
        let key = normalize_key(&keystroke.key.to_ascii_lowercase())?;
        if matches!(
            key.as_str(),
            "shift"
                | "control"
                | "ctrl"
                | "alt"
                | "option"
                | "command"
                | "cmd"
                | "super"
                | "win"
                | "meta"
                | "fn"
                | "function"
                | "platform"
                | "capslock"
        ) {
            return None;
        }
        let modifiers = keystroke.modifiers;
        let mac = cfg!(target_os = "macos");
        Some(Self {
            primary: if mac {
                modifiers.platform
            } else {
                modifiers.control
            },
            control: mac && modifiers.control,
            alt: modifiers.alt,
            shift: modifiers.shift,
            platform: !mac && modifiers.platform,
            function: modifiers.function,
            key,
        })
    }

    /// Canonical storage form: `primary-shift-n`.
    pub(crate) fn canonical(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.primary {
            parts.push("primary");
        }
        if self.control {
            parts.push("ctrl");
        }
        if self.alt {
            parts.push("alt");
        }
        if self.shift {
            parts.push("shift");
        }
        if self.platform {
            parts.push("super");
        }
        if self.function {
            parts.push("fn");
        }
        parts.push(&self.key);
        parts.join("-")
    }

    /// The concrete GPUI binding string for this platform.
    pub(crate) fn gpui_chord(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.primary {
            parts.push(if cfg!(target_os = "macos") {
                "cmd"
            } else {
                "ctrl"
            });
        }
        if self.control {
            parts.push("ctrl");
        }
        if self.alt {
            parts.push("alt");
        }
        if self.shift {
            parts.push("shift");
        }
        if self.platform {
            parts.push(if cfg!(target_os = "macos") {
                "cmd"
            } else {
                "super"
            });
        }
        if self.function {
            parts.push("fn");
        }
        parts.push(&self.key);
        parts.join("-")
    }

    /// Human form: `Ctrl+Shift+P` (or `Cmd+Shift+P` on macOS).
    pub(crate) fn display(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.primary {
            parts.push(
                if cfg!(target_os = "macos") {
                    "Cmd"
                } else {
                    "Ctrl"
                }
                .to_string(),
            );
        }
        if self.control {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push(
                if cfg!(target_os = "macos") {
                    "Option"
                } else {
                    "Alt"
                }
                .to_string(),
            );
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.platform {
            parts.push("Super".to_string());
        }
        if self.function {
            parts.push("Fn".to_string());
        }
        parts.push(display_key(&self.key));
        parts.join("+")
    }

    /// Whether this chord may be bound globally. A bare key (or Shift+key)
    /// would swallow typing everywhere, so a real modifier — or a function
    /// key — is required.
    pub(crate) fn is_bindable(&self) -> bool {
        self.primary
            || self.control
            || self.alt
            || self.platform
            || self.function
            || is_function_key(&self.key)
    }
}

fn normalize_key(key: &str) -> Option<String> {
    let key = match key {
        "esc" => "escape",
        "return" => "enter",
        "spacebar" => "space",
        "del" => "delete",
        "pgup" => "pageup",
        "pgdn" | "pgdown" => "pagedown",
        "ins" => "insert",
        other => other,
    };
    if key.is_empty() || key.contains(char::is_whitespace) {
        return None;
    }
    Some(key.to_string())
}

fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f')
        .and_then(|n| n.parse::<u32>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
}

fn display_key(key: &str) -> String {
    match key {
        "escape" => "Esc".to_string(),
        "enter" => "Enter".to_string(),
        "space" => "Space".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" => "Delete".to_string(),
        "tab" => "Tab".to_string(),
        "pageup" => "PageUp".to_string(),
        "pagedown" => "PageDown".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "up" => "Up".to_string(),
        "down" => "Down".to_string(),
        "left" => "Left".to_string(),
        "right" => "Right".to_string(),
        other if other.chars().count() == 1 => other.to_ascii_uppercase(),
        other if is_function_key(other) => other.to_ascii_uppercase(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

// ---- overrides --------------------------------------------------------------

/// User hotkey overrides, persisted in the global state file:
/// command id -> canonical chord, `""` for explicitly unbound.
pub(crate) type Overrides = BTreeMap<String, String>;

/// The chord a command currently answers to: the override when one is
/// stored (empty means unbound), otherwise the registry default. A stored
/// chord that no longer parses falls back to the default rather than
/// silently unbinding the command.
pub(crate) fn effective_chord(command: &Command, overrides: &Overrides) -> Option<Chord> {
    match overrides.get(command.id) {
        Some(stored) if stored.trim().is_empty() => None,
        Some(stored) => Chord::parse(stored).or_else(|| default_chord(command)),
        None => default_chord(command),
    }
}

pub(crate) fn default_chord(command: &Command) -> Option<Chord> {
    command.default_chord.and_then(Chord::parse)
}

/// The other command already answering to `chord`, if any.
pub(crate) fn conflict<'a>(overrides: &Overrides, id: &str, chord: &Chord) -> Option<&'a Command> {
    COMMANDS
        .iter()
        .find(|other| other.id != id && effective_chord(other, overrides).as_ref() == Some(chord))
}

/// Drop overrides for unknown commands and canonicalize the rest, so what
/// is persisted (and reloaded) is exactly what the registry understands.
pub(crate) fn clean_overrides(overrides: &Overrides) -> Overrides {
    overrides
        .iter()
        .filter(|(id, _)| command(id).is_some())
        .filter_map(|(id, stored)| {
            if stored.trim().is_empty() {
                Some((id.clone(), String::new()))
            } else {
                Chord::parse(stored).map(|chord| (id.clone(), chord.canonical()))
            }
        })
        .collect()
}

/// Pinned ribbon commands, cleaned the same way: known ids, no duplicates,
/// capped at [`MAX_PINNED`].
pub(crate) fn clean_pinned(pinned: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in pinned {
        if command(id).is_some() && !out.contains(id) && out.len() < MAX_PINNED {
            out.push(id.clone());
        }
    }
    out
}

// ---- binding ----------------------------------------------------------------

/// Bind every command's effective chord, plus the palette's navigation
/// keys. Called once from `NotesApp::init` with the persisted overrides.
pub(crate) fn bind_all(cx: &mut App, overrides: &Overrides) {
    let mut bindings: Vec<KeyBinding> = Vec::new();
    for command in COMMANDS {
        if let Some(chord) = effective_chord(command, overrides)
            && let Ok(binding) = KeyBinding::load(
                &chord.gpui_chord(),
                (command.action)(),
                None,
                false,
                None,
                cx,
            )
        {
            bindings.push(binding);
        }
    }
    cx.bind_keys(bindings);
    // Bezel's palette navigation keys. `ui::init` already binds these;
    // binding again is harmless (identical, later wins) and keeps the
    // palette keyboard-driven for hosts that skipped `ui::init`.
    cx.bind_keys(ui::palette::bindings());
}

/// Apply one command's chord change at runtime: bind the new chord to its
/// action and take the old chord away with `NoAction` (a later binding
/// wins; deeper context bindings, like the editor's, are unaffected).
pub(crate) fn rebind(cx: &mut App, command: &Command, old: Option<&Chord>, new: Option<&Chord>) {
    let mut bindings: Vec<KeyBinding> = Vec::new();
    if let Some(old) = old
        && Some(old) != new
        && let Ok(binding) =
            KeyBinding::load(&old.gpui_chord(), Box::new(NoAction), None, false, None, cx)
    {
        bindings.push(binding);
    }
    if let Some(new) = new
        && let Ok(binding) =
            KeyBinding::load(&new.gpui_chord(), (command.action)(), None, false, None, cx)
    {
        bindings.push(binding);
    }
    if !bindings.is_empty() {
        cx.bind_keys(bindings);
    }
}

/// Wire every command action (and the palette's navigation actions) on the
/// app's root element to `NotesApp::run_command`.
pub(crate) fn register_handlers<E>(root: E, cx: &mut Context<NotesApp>) -> E
where
    E: gpui::InteractiveElement,
{
    macro_rules! on {
        ($root:expr, $action:ident, $id:literal) => {
            $root.on_action(
                cx.listener(|this, _: &$action, window, cx| this.run_command($id, window, cx)),
            )
        };
    }
    let root = on!(root, CmdOpenPalette, "open-command-palette");
    let root = on!(root, CmdNewNote, "new-note");
    let root = on!(root, CmdNewFolder, "new-folder");
    let root = on!(root, CmdDailyNote, "daily-note");
    let root = on!(root, CmdSaveNote, "save-note");
    let root = on!(root, CmdSaveAll, "save-all-notes");
    let root = on!(root, CmdCloseTab, "close-tab");
    let root = on!(root, CmdCloseAllTabs, "close-all-tabs");
    let root = on!(root, CmdNextTab, "next-tab");
    let root = on!(root, CmdPreviousTab, "previous-tab");
    let root = on!(root, CmdDuplicateNote, "duplicate-note");
    let root = on!(root, CmdRenameNote, "rename-note");
    let root = on!(root, CmdDeleteNote, "delete-note");
    let root = on!(root, CmdToggleBookmark, "toggle-bookmark");
    let root = on!(root, CmdCopyNotePath, "copy-note-path");
    let root = on!(root, CmdRevealNote, "reveal-note");
    let root = on!(root, CmdOpenNoteDefaultApp, "open-note-default-app");
    let root = on!(root, CmdMergeNote, "merge-note");
    let root = on!(root, CmdExportPdf, "export-pdf");
    let root = on!(root, CmdVersionHistory, "version-history");
    let root = on!(root, CmdFileRecovery, "file-recovery");
    let root = on!(root, CmdOpenVault, "open-vault");
    let root = on!(root, CmdSwitchVault, "switch-vault");
    let root = on!(root, CmdQuickSwitcher, "quick-switcher");
    let root = on!(root, CmdShowFiles, "show-files");
    let root = on!(root, CmdShowSearch, "show-search");
    let root = on!(root, CmdShowBookmarks, "show-bookmarks");
    let root = on!(root, CmdShowTags, "show-tags");
    let root = on!(root, CmdShowOutline, "show-outline");
    let root = on!(root, CmdShowBacklinks, "show-backlinks");
    let root = on!(root, CmdShowProperties, "show-properties");
    let root = on!(root, CmdGraphGlobal, "graph-global");
    let root = on!(root, CmdGraphLocal, "graph-local");
    let root = on!(root, CmdToggleLeftSidebar, "toggle-left-sidebar");
    let root = on!(root, CmdToggleRightSidebar, "toggle-right-sidebar");
    let root = on!(root, CmdToggleSource, "toggle-source-mode");
    let root = on!(root, CmdToggleReadableLength, "toggle-readable-line-length");
    let root = on!(root, CmdGoBack, "go-back");
    let root = on!(root, CmdGoForward, "go-forward");
    let root = on!(root, CmdOpenSettings, "open-settings");
    let root = on!(root, CmdOpenHotkeys, "open-hotkeys");
    let root = on!(root, CmdOpenHelp, "open-help");
    let root = on!(root, CmdToggleAutosave, "toggle-autosave");
    let root = on!(root, CmdToggleGit, "toggle-git-integration");
    let root = on!(root, CmdSplitRight, "split-right");
    let root = on!(root, CmdSplitDown, "split-down");
    let root = on!(root, CmdClosePane, "close-pane");
    let root = on!(root, CmdFocusOtherPane, "focus-other-pane");
    let root = on!(root, CmdSaveWorkspace, "save-workspace-layout");
    let root = on!(root, CmdLoadWorkspace, "load-workspace-layout");
    on!(root, CmdManageWorkspaces, "manage-workspaces")
}

// ---- fuzzy filter -------------------------------------------------------------

/// Score `query` against a command, or `None` when it does not match.
/// Subsequence matching over title + category + keywords, rewarding
/// substring, word-start, and consecutive hits so the obvious command
/// floats to the top.
#[allow(dead_code)] // registry search API; see module docs
pub(crate) fn fuzzy_score(query: &str, command: &Command) -> Option<i32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let title = command.title.to_lowercase();
    let haystack = format!(
        "{} {} {}",
        title,
        command.category.to_lowercase(),
        command.keywords
    );
    let mut score = subsequence_score(&query, &haystack)?;
    if title.contains(&query) {
        score += 40;
    }
    if title.starts_with(&query) {
        score += 40;
    }
    // Shorter titles are the tighter match for the same query.
    score -= (title.len() / 8) as i32;
    Some(score)
}

fn subsequence_score(query: &str, haystack: &str) -> Option<i32> {
    let haystack: Vec<char> = haystack.chars().collect();
    let mut score = 0i32;
    let mut at = 0usize;
    let mut previous_match: Option<usize> = None;
    for wanted in query.chars() {
        if wanted == ' ' {
            continue;
        }
        let mut found = None;
        while at < haystack.len() {
            if haystack[at] == wanted {
                found = Some(at);
                at += 1;
                break;
            }
            at += 1;
        }
        let index = found?;
        score += 10;
        if index == 0 || haystack[index - 1] == ' ' {
            score += 15; // word start
        }
        if previous_match == Some(index.wrapping_sub(1)) && index > 0 {
            score += 12; // consecutive run
        }
        previous_match = Some(index);
    }
    Some(score)
}

/// Commands matching `query`, best first; registry order breaks ties (and
/// is the order for an empty query).
#[allow(dead_code)] // registry search API; see module docs
pub(crate) fn filter_commands(query: &str) -> Vec<&'static Command> {
    let mut scored: Vec<(i32, usize, &Command)> = COMMANDS
        .iter()
        .enumerate()
        .filter_map(|(index, command)| {
            fuzzy_score(query, command).map(|score| (score, index, command))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, command)| command).collect()
}

// ---- palette UI ---------------------------------------------------------------

/// The command palette overlay: Bezel's `CommandPalette` (query field,
/// filtered rows, up/down/enter/escape, mouse) over a scrim. Selection and
/// dismissal arrive as `PaletteEvent`s subscribed in `NotesApp`.
pub(crate) fn render_palette(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    gpui::div()
        .id("command-palette-overlay")
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .pt(px(96.0))
        .bg(theme.scrim())
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_palette(cx)),
        )
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(
            gpui::div()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(app.palette()),
        )
        .into_any_element()
}

fn chord_chip(theme: &Theme, label: &str, capturing: bool) -> AnyElement {
    gpui::div()
        .flex_none()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(if capturing {
            theme.accent
        } else {
            theme.surface_raised
        })
        .border_1()
        .border_color(if capturing {
            theme.accent
        } else {
            theme.border_faint
        })
        .text_size(px(11.0))
        .text_color(if capturing {
            theme.on_accent
        } else {
            theme.text_muted
        })
        .child(label.to_string())
        .into_any_element()
}

// ---- hotkeys settings UI --------------------------------------------------------

/// Settings → Hotkeys: the whole registry, click a chord to capture a new
/// one, reset/clear per command, pin to the ribbon, reset all.
pub(crate) fn render_hotkeys(
    app: &NotesApp,
    theme: &Theme,
    window: &Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let mut col = stack::column().gap(px(6.0));
    col = col.child(
        gpui::div()
            .pt(px(8.0))
            .pb(px(4.0))
            .text_size(px(11.0))
            .text_color(theme.text_faint)
            .child("HOTKEYS"),
    );
    col = col.child(
        gpui::div()
            .text_size(px(12.0))
            .text_color(theme.text_muted)
            .child(
                "Click a shortcut, then press the new keys (Esc cancels). \
                 A chord needs Ctrl/Cmd or Alt, or a function key. \
                 Pin a command to add it to the ribbon.",
            ),
    );
    if let Some(message) = app.hotkey_message() {
        col = col.child(
            gpui::div()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(px(12.0))
                .text_color(theme.text)
                .child(message.to_string()),
        );
    }
    col = col.child(stack::row().child(small_button(
        theme,
        "hotkeys-reset-all",
        "Reset all hotkeys",
        cx.listener(|this, _, _, cx| this.reset_all_hotkeys(cx)),
    )));

    let mut category = "";
    for command in COMMANDS {
        if command.category != category {
            category = command.category;
            col = col.child(
                gpui::div()
                    .pt(px(14.0))
                    .pb(px(2.0))
                    .text_size(px(11.0))
                    .text_color(theme.text_faint)
                    .child(category.to_uppercase()),
            );
        }
        col = col.child(hotkey_row(app, theme, command, window, cx));
    }
    col.into_any_element()
}

fn hotkey_row(
    app: &NotesApp,
    theme: &Theme,
    command: &'static Command,
    window: &Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let overrides = app.hotkey_overrides();
    let capturing = app.capturing_command() == Some(command.id);
    let overridden = overrides.contains_key(command.id);
    let pinned = app.pinned_commands().iter().any(|id| id == command.id);
    let id = command.id;

    // Display truth from the live keymap (Bezel `ui::keys`): the chord
    // printed is the one that fires, shadow-aware after rebind/unbind.
    // A neutral context keeps editor-scoped bindings from shadowing the
    // global one in this list. Fallback to the registry chord only when
    // the keymap has no binding at all (host never called `init`).
    let chord_label = if capturing {
        "Press keys…".to_string()
    } else if let Some(printed) =
        ui::keys::shortcut_in(&*command.action_box(), "MindVault", window, cx)
    {
        printed.to_string()
    } else {
        match effective_chord(command, overrides) {
            Some(chord) => chord.display(),
            None => "Unbound".to_string(),
        }
    };
    let hover = theme.element_hover;
    let chord_button = gpui::div()
        .id(SharedString::from(format!("hotkey-chord-{id}")))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .rounded(px(6.0))
        .on_click(cx.listener(move |this, _, _, cx| this.begin_capture(id, cx)))
        .child(chord_chip(theme, &chord_label, capturing));

    let mut controls = stack::row().items_center().gap(px(6.0)).child(chord_button);
    if overridden && !capturing {
        controls = controls.child(small_button(
            theme,
            SharedString::from(format!("hotkey-reset-{id}")),
            "Reset",
            cx.listener(move |this, _, _, cx| this.reset_hotkey(id, cx)),
        ));
    }
    if effective_chord(command, overrides).is_some() && !capturing {
        controls = controls.child(small_button(
            theme,
            SharedString::from(format!("hotkey-clear-{id}")),
            "Clear",
            cx.listener(move |this, _, _, cx| this.clear_hotkey(id, cx)),
        ));
    }
    let pin_hover = theme.element_hover;
    controls = controls.child(
        gpui::div()
            .id(SharedString::from(format!("hotkey-pin-{id}")))
            .flex()
            .items_center()
            .justify_center()
            .size(px(26.0))
            .rounded(px(6.0))
            .bg(if pinned {
                theme.element_active
            } else {
                gpui::transparent_black()
            })
            .hover(move |style| style.bg(pin_hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_pinned(id, cx)))
            .child(
                ui::icons::icon(glyph::Pin)
                    .size(px(13.0))
                    .text_color(if pinned { theme.text } else { theme.text_faint }),
            ),
    );

    stack::row()
        .w_full()
        .items_center()
        .gap(px(16.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            ui::icons::icon(command.icon)
                .size(px(15.0))
                .text_color(theme.text_muted),
        )
        .child(
            stack::column()
                .flex_1()
                .min_w_0()
                .gap(px(3.0))
                .child(
                    gpui::div()
                        .text_size(px(14.0))
                        .text_color(theme.text)
                        .child(command.title),
                )
                .child(
                    gpui::div()
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .child(command.description),
                ),
        )
        .child(controls)
        .into_any_element()
}

fn small_button(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(id.into())
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .bg(theme.surface_raised)
        .border_1()
        .border_color(theme.border_faint)
        .text_size(px(12.0))
        .text_color(theme.text_muted)
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

/// (title, description, chord) for every bound command — the Help dialog's
/// list, derived from the registry so it can never drift from reality.
pub(crate) fn shortcuts(overrides: &Overrides) -> Vec<(&'static str, &'static str, String)> {
    COMMANDS
        .iter()
        .filter_map(|command| {
            effective_chord(command, overrides)
                .map(|chord| (command.title, command.description, chord.display()))
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_ids_and_default_chords_are_unique() {
        let mut ids = HashSet::new();
        let mut chords = HashSet::new();
        for command in COMMANDS {
            assert!(ids.insert(command.id), "duplicate id {}", command.id);
            if let Some(chord) = default_chord(command) {
                assert!(chord.is_bindable(), "{} default not bindable", command.id);
                assert!(
                    chords.insert(chord.canonical()),
                    "duplicate default chord {} ({})",
                    chord.canonical(),
                    command.id
                );
            }
        }
        assert!(COMMANDS.len() >= 30, "registry should be broad");
    }

    #[test]
    fn chord_parse_normalizes_aliases_and_round_trips() {
        let chord = Chord::parse("primary-shift-n").unwrap();
        assert!(chord.primary && chord.shift && chord.key == "n");
        assert_eq!(chord.canonical(), "primary-shift-n");
        assert_eq!(Chord::parse(&chord.canonical()).unwrap(), chord);
        // Platform aliases normalize onto primary.
        if cfg!(target_os = "macos") {
            assert_eq!(
                Chord::parse("cmd-p").unwrap(),
                Chord::parse("primary-p").unwrap()
            );
            assert!(Chord::parse("ctrl-p").unwrap().control);
        } else {
            assert_eq!(
                Chord::parse("ctrl-p").unwrap(),
                Chord::parse("primary-p").unwrap()
            );
            assert!(Chord::parse("cmd-p").unwrap().platform);
        }
        assert_eq!(Chord::parse("secondary-alt-esc").unwrap().key, "escape");
        assert_eq!(Chord::parse("primary--").unwrap().key, "-");
        assert_eq!(Chord::parse("primary-,").unwrap().key, ",");
        assert!(Chord::parse("").is_none());
        assert!(Chord::parse("hyper-p").is_none());
        assert!(Chord::parse("primary-").is_none());
    }

    #[test]
    fn chord_display_and_gpui_forms() {
        let chord = Chord::parse("primary-shift-p").unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(chord.display(), "Cmd+Shift+P");
            assert_eq!(chord.gpui_chord(), "cmd-shift-p");
        } else {
            assert_eq!(chord.display(), "Ctrl+Shift+P");
            assert_eq!(chord.gpui_chord(), "ctrl-shift-p");
        }
        assert_eq!(Chord::parse("f1").unwrap().display(), "F1");
        assert_eq!(
            Chord::parse("primary-pagedown").unwrap().display(),
            if cfg!(target_os = "macos") {
                "Cmd+PageDown"
            } else {
                "Ctrl+PageDown"
            }
        );
    }

    #[test]
    fn bare_keys_are_not_bindable() {
        assert!(!Chord::parse("p").unwrap().is_bindable());
        assert!(!Chord::parse("shift-p").unwrap().is_bindable());
        assert!(!Chord::parse("escape").unwrap().is_bindable());
        assert!(Chord::parse("alt-p").unwrap().is_bindable());
        assert!(Chord::parse("primary-p").unwrap().is_bindable());
        assert!(Chord::parse("f5").unwrap().is_bindable());
    }

    #[test]
    fn overrides_win_unbind_and_conflict() {
        let palette = command("open-command-palette").unwrap();
        let mut overrides = Overrides::new();
        assert_eq!(
            effective_chord(palette, &overrides),
            Chord::parse("primary-p")
        );
        overrides.insert(
            "open-command-palette".to_string(),
            "primary-shift-p".to_string(),
        );
        assert_eq!(
            effective_chord(palette, &overrides),
            Chord::parse("primary-shift-p")
        );
        overrides.insert("open-command-palette".to_string(), String::new());
        assert_eq!(effective_chord(palette, &overrides), None);
        // Garbage falls back to the default instead of unbinding.
        overrides.insert("open-command-palette".to_string(), "nonsense-".to_string());
        assert_eq!(
            effective_chord(palette, &overrides),
            Chord::parse("primary-p")
        );

        let overrides = Overrides::new();
        let taken = Chord::parse("primary-s").unwrap();
        assert_eq!(
            conflict(&overrides, "new-note", &taken).map(|c| c.id),
            Some("save-note")
        );
        // A command never conflicts with itself.
        assert!(conflict(&overrides, "save-note", &taken).is_none());
        assert!(
            conflict(
                &overrides,
                "new-note",
                &Chord::parse("primary-alt-z").unwrap()
            )
            .is_none()
        );
    }

    #[test]
    fn override_persistence_round_trip() {
        let mut overrides = Overrides::new();
        overrides.insert("new-note".to_string(), "ctrl-alt-n".to_string());
        overrides.insert("save-note".to_string(), String::new());
        overrides.insert("no-such-command".to_string(), "primary-x".to_string());
        overrides.insert("daily-note".to_string(), "bogus-".to_string());
        let cleaned = clean_overrides(&overrides);
        assert!(!cleaned.contains_key("no-such-command"));
        assert!(!cleaned.contains_key("daily-note"));
        // Stored canonically, so reload is identity.
        let json = serde_json::to_string(&cleaned).unwrap();
        let loaded: Overrides = serde_json::from_str(&json).unwrap();
        assert_eq!(clean_overrides(&loaded), cleaned);
        assert_eq!(
            effective_chord(command("new-note").unwrap(), &loaded),
            Chord::parse("ctrl-alt-n")
        );
        assert_eq!(
            effective_chord(command("save-note").unwrap(), &loaded),
            None
        );
    }

    #[test]
    fn pinned_cleaning_dedupes_and_caps() {
        let pinned: Vec<String> = [
            "new-note",
            "new-note",
            "nope",
            "daily-note",
            "graph-global",
            "show-tags",
            "open-settings",
            "open-help",
            "save-note",
            "close-tab",
            "quick-switcher",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let cleaned = clean_pinned(&pinned);
        assert_eq!(cleaned.len(), MAX_PINNED);
        assert_eq!(cleaned.first().map(String::as_str), Some("new-note"));
        assert!(!cleaned.iter().any(|id| id == "nope"));
    }

    #[test]
    fn fuzzy_filter_ranks_obvious_matches_first() {
        let all = filter_commands("");
        assert_eq!(all.len(), COMMANDS.len());

        let hits = filter_commands("graph");
        assert_eq!(hits.first().map(|c| c.id), Some("graph-global"));

        let hits = filter_commands("daily");
        assert_eq!(hits.first().map(|c| c.id), Some("daily-note"));

        // Subsequence / abbreviation matching.
        let hits = filter_commands("cmdpal");
        assert!(
            hits.iter().take(3).any(|c| c.id == "open-command-palette"),
            "cmdpal should surface the palette: {:?}",
            hits.iter().map(|c| c.id).collect::<Vec<_>>()
        );

        // Keyword matching: "trash" finds delete via its keywords.
        let hits = filter_commands("trash");
        assert!(hits.iter().any(|c| c.id == "delete-note"));

        // Exact title beats a longer title containing the words.
        let hits = filter_commands("save note");
        assert_eq!(hits.first().map(|c| c.id), Some("save-note"));

        assert!(filter_commands("zzzzqq").is_empty());
    }
}
