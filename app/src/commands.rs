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
//! Bezel-first, with one deliberate exception: `ui::palette::CommandPalette`
//! (Bezel 0.3.2) takes fixed string items and filters them by
//! prefix/substring (`popover::Filter`) — there is no fuzzy hook, no
//! query access, and no category/chord columns — so the palette overlay
//! below is app-layer: a Bezel `TextField` over rows ranked by the fuzzy
//! scorer in this module, which matches title, category, and keywords
//! as a subsequence. Rows use the theme/stack/icon primitives and the
//! scrim overlay matches Settings/Help; `ui::popover::modal` needs a
//! viewport size the render path does not carry. Chords here are
//! single-stroke; `ui::pending` is mounted on the root frame anyway
//! (see `app.rs`) so a future multi-stroke binding gets which-key
//! hints for free, and the hold-the-modifier hint panel in this module
//! covers the single-stroke set.
//!
//! Rebinding at runtime layers bindings the way GPUI expects: the new chord
//! is bound to the command's action and the old chord is bound to
//! `NoAction`, and a later binding wins the dispatch. Context-scoped
//! bindings (the editor's, a text field's) are deeper than these global
//! ones, so taking a chord away here never steals it from the editor.

use std::collections::BTreeMap;

use gpui::{
    Action, AnyElement, App, Context, Entity, InteractiveElement as _, KeyBinding, NoAction,
    SharedString, Window, actions, prelude::*, px,
};
use theme::Theme;
use ui::icons::glyph;
use ui::input::TextField;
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
        CmdTogglePinTab,
        CmdToggleStackedTabs,
        CmdCloseOtherTabs,
        CmdCloseTabsToRight,
        CmdAddTabToNewGroup,
        CmdRemoveTabFromGroup,
        CmdEditTabGroup,
        CmdToggleTabGroupCollapsed,
        CmdNextTab,
        CmdPreviousTab,
        CmdDuplicateNote,
        CmdRenameNote,
        CmdRenameFolder,
        CmdDeleteNote,
        CmdToggleBookmark,
        CmdBookmarkHeading,
        CmdBookmarkBlock,
        CmdBookmarkSearch,
        CmdBookmarkFolder,
        CmdBookmarkAllTabs,
        CmdNewBookmarkGroup,
        CmdCopyNotePath,
        CmdRevealNote,
        CmdOpenNoteDefaultApp,
        CmdMergeNote,
        CmdExportPdf,
        CmdExportPdfBatch,
        CmdPrintNote,
        CmdExportDialog,
        CmdExportHtml,
        CmdExportSite,
        CmdExportWebApp,
        CmdPublishSite,
        CmdExportDocx,
        CmdExportOdt,
        CmdExportText,
        CmdCopyAsHtml,
        CmdCopyAsPlain,
        CmdVersionHistory,
        CmdFileRecovery,
        CmdOpenVault,
        CmdSwitchVault,
        CmdQuickSwitcher,
        CmdShowFiles,
        CmdToggleNavigator,
        CmdShowSearch,
        CmdShowBookmarks,
        CmdShowTags,
        CmdShowOutline,
        CmdShowBacklinks,
        CmdShowLinks,
        CmdShowRelatedNotes,
        CmdToggleBacklinksInDocument,
        CmdShowProperties,
        CmdShowTasks,
        CmdGraphGlobal,
        CmdGraphLocal,
        CmdGraphControls,
        CmdGraphAnimate,
        CmdGraphFit,
        CmdNewCanvas,
        CmdOpenCanvas,
        CmdNewDrawing,
        CmdOpenDrawing,
        CmdExportDrawingSvg,
        CmdExportDrawingPng,
        CmdNewBase,
        CmdOpenBase,
        CmdNewTodoBoard,
        CmdOpenTodoBoard,
        CmdNewKanbanBoard,
        CmdToggleKanbanBoard,
        CmdToggleLeftSidebar,
        CmdToggleRightSidebar,
        CmdToggleSource,
        CmdToggleReading,
        CmdReadingView,
        CmdBlockEditor,
        CmdLivePreview,
        CmdSourceMode,
        CmdToggleReadableLength,
        CmdToggleEditorAlignment,
        CmdToggleFocusMode,
        CmdToggleLineNumbers,
        CmdToggleVimMode,
        CmdToggleSpellcheck,
        CmdGoBack,
        CmdGoForward,
        CmdOpenSettings,
        CmdOpenHotkeys,
        CmdOpenHelp,
        CmdOpenMcpLog,
        CmdCheckForUpdates,
        CmdToggleAutosave,
        CmdToggleGit,
        CmdShowGitPanel,
        CmdGitCommit,
        CmdGitPull,
        CmdGitPush,
        CmdGitTimeMachine,
        CmdGitBlame,
        CmdGitStash,
        CmdOpenSync,
        CmdGitSyncNow,
        CmdRemoteSyncNow,
        CmdFindInNote,
        CmdReplaceInNote,
        CmdFindNext,
        CmdFindPrevious,
        CmdReplaceInVault,
        CmdQuickCapture,
        CmdNewUniqueNote,
        CmdInsertTemplate,
        CmdInsertMathBlock,
        CmdInsertInlineMath,
        CmdCreateNoteFromTemplate,
        CmdShowCalendar,
        CmdWeeklyNote,
        CmdMonthlyNote,
        CmdQuarterlyNote,
        CmdYearlyNote,
        CmdCreateTask,
        CmdEditTask,
        CmdSplitRight,
        CmdSplitDown,
        CmdClosePane,
        CmdFocusOtherPane,
        CmdSaveWorkspace,
        CmdLoadWorkspace,
        CmdManageWorkspaces,
        CmdToggleStats,
        CmdToggleTerminal,
        CmdNewTerminal,
        CmdNewTab,
        CmdReopenClosedTab,
        CmdSetIcon,
        CmdLintCurrentFile,
        CmdLintVault,
        CmdToggleFold,
        CmdFoldAll,
        CmdUnfoldAll,
        CmdFoldMore,
        CmdFoldLess,
        CmdPastePlain,
        CmdZoomIn,
        CmdZoomOut,
        CmdZoomReset,
        CmdInsertDate,
        CmdInsertTime,
        CmdInsertDatetime,
        CmdInsertEmoji,
        CmdInsertFootnote,
        CmdInsertWikilink,
        CmdInsertEmbed,
        CmdInsertMermaid,
        CmdImportNotes,
        CmdOpenDiagramEditor,
        CmdDiagramGallery,
        CmdExportDiagramSvg,
        CmdExportDiagramPng,
        CmdInsertDataviewQuery,
        CmdInsertTasksQuery,
        CmdShowWordCount,
        CmdShowReports,
        CmdShowAiPanel,
        CmdSemanticSearch,
        CmdAiChat,
        CmdSuggestTags,
        CmdShowVaultStats,
        CmdOpenFlashcards,
        CmdExportFlashcardsAnki,
        CmdOpenStudyMode,
        CmdCheckTaskReminders,
        CmdTogglePomodoro,
        CmdRandomNote,
        CmdRandomNoteFromSearch,
        CmdRenameTag,
        CmdExtractSelection,
        CmdSplitNote,
        CmdStartPresentation,
        CmdExportSlidesHtml,
        CmdExportSlidesPdf,
        CmdOpenMindMap,
        CmdInsertChart,
        CmdOpenWebViewer,
        CmdSaveWebClip,
        CmdClipUrl,
        CmdCopyClipBookmarklet,
        CmdSaveLink,
        CmdOpenLinkBucket,
        CmdInsertCitation,
        CmdInsertReferenceList,
        CmdShareNote,
        CmdMediaZoomIn,
        CmdMediaZoomOut,
        CmdMediaZoomFit,
        CmdMediaZoomActual,
        CmdMediaNext,
        CmdMediaPrevious,
        CmdMediaCopyPath,
        CmdMediaPlayPause,
        CmdRecordAudio,
        CmdGlobalCapture,
        CmdInboxTriage,
        CmdVoiceToText,
        CmdBackupNow,
        CmdBackupHealth,
        CmdToggleBold,
        CmdToggleItalic,
        CmdToggleStrikethrough,
        CmdToggleHighlight,
        CmdToggleInlineCode,
        CmdToggleUnderline,
        CmdHeading1,
        CmdHeading2,
        CmdHeading3,
        CmdToggleBulletList,
        CmdToggleNumberedList,
        CmdToggleTaskList,
        CmdToggleBlockquote,
        CmdToggleFormattingToolbar,
        CmdCreateNoteToRight,
        CmdCloseTabGroup,
        CmdCloseWindow,
        CmdCopyPathAppUrl,
        CmdCopyPathVault,
        CmdNewNoteNewTab,
        CmdNewWindow,
        CmdGoToTab1,
        CmdGoToTab2,
        CmdGoToTab3,
        CmdGoToTab4,
        CmdGoToTab5,
        CmdGoToTab6,
        CmdGoToTab7,
        CmdGoToTab8,
        CmdGoToLastTab,
        CmdInsertLink,
        CmdToggleComment,
        CmdAddProperty,
        CmdToggleCheckbox,
        CmdDeleteLine,
        CmdToggleCode,
        CmdScanOcr,
        CmdShowLinkSuggestions,
        CmdShowDuplicates,
    ]
);

actions!(
    mindvault_palette,
    [
        PaletteNext,
        PalettePrevious,
        PaletteConfirm,
        PaletteDismiss,
        PalettePageNext,
        PalettePagePrevious,
        PaletteFirst,
        PaletteLast
    ]
);

/// The palette query field's key context: navigation and confirm mean
/// "the palette" only while its field holds the keyboard.
pub(crate) const PALETTE_CONTEXT: &str = "MindVaultPalette";

/// How many commands may be pinned to the ribbon (Commander).
pub(crate) const MAX_PINNED: usize = 8;
/// Titlebar / statusbar pin caps: both bars already carry fixed
/// controls, so pins there stay a short row.
pub(crate) const MAX_BAR_PINS: usize = 6;
/// Palette pins (reference #14): pinned commands lead the empty-query
/// list, so the cap keeps that list scannable.
pub(crate) const MAX_PALETTE_PINS: usize = 12;
/// Macros: at most this many, each at most this many steps.
pub(crate) const MAX_MACROS: usize = 12;
pub(crate) const MAX_MACRO_STEPS: usize = 8;

/// A surface a command can be pinned to (Commander, Wave 11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PinSurface {
    Ribbon,
    Titlebar,
    Statusbar,
    Palette,
}

impl PinSurface {
    pub(crate) const ALL: [PinSurface; 4] = [
        PinSurface::Ribbon,
        PinSurface::Titlebar,
        PinSurface::Statusbar,
        PinSurface::Palette,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            PinSurface::Ribbon => "Ribbon",
            PinSurface::Titlebar => "Titlebar",
            PinSurface::Statusbar => "Status bar",
            PinSurface::Palette => "Command palette",
        }
    }

    /// The one-letter toggle in Settings → Hotkeys rows.
    pub(crate) fn letter(self) -> &'static str {
        match self {
            PinSurface::Ribbon => "R",
            PinSurface::Titlebar => "T",
            PinSurface::Statusbar => "S",
            PinSurface::Palette => "P",
        }
    }

    pub(crate) fn cap(self) -> usize {
        match self {
            PinSurface::Ribbon => MAX_PINNED,
            PinSurface::Titlebar | PinSurface::Statusbar => MAX_BAR_PINS,
            PinSurface::Palette => MAX_PALETTE_PINS,
        }
    }
}

/// One macro: a named sequence of command ids run in order.
/// Steps are built-in or `plugin:` ids, never another macro, so a
/// macro cannot recurse. Steps run immediately one after another;
/// a step that opens a dialog does not pause the macro (the dialog
/// simply ends up on top of whatever later steps did).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Macro {
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) steps: Vec<String>,
}

impl Macro {
    /// The id the palette / dispatch use for this macro.
    pub(crate) fn id(&self) -> String {
        format!("macro:{}", self.name)
    }
}

/// Commander state, persisted in the global state file: pins per
/// surface (in display order) plus macros. The legacy
/// `pinned_commands` field mirrors `ribbon` for downgrade.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Commander {
    #[serde(default)]
    pub(crate) ribbon: Vec<String>,
    #[serde(default)]
    pub(crate) titlebar: Vec<String>,
    #[serde(default)]
    pub(crate) statusbar: Vec<String>,
    #[serde(default)]
    pub(crate) palette: Vec<String>,
    #[serde(default)]
    pub(crate) macros: Vec<Macro>,
}

impl Commander {
    pub(crate) fn pins(&self, surface: PinSurface) -> &[String] {
        match surface {
            PinSurface::Ribbon => &self.ribbon,
            PinSurface::Titlebar => &self.titlebar,
            PinSurface::Statusbar => &self.statusbar,
            PinSurface::Palette => &self.palette,
        }
    }

    fn pins_mut(&mut self, surface: PinSurface) -> &mut Vec<String> {
        match surface {
            PinSurface::Ribbon => &mut self.ribbon,
            PinSurface::Titlebar => &mut self.titlebar,
            PinSurface::Statusbar => &mut self.statusbar,
            PinSurface::Palette => &mut self.palette,
        }
    }

    pub(crate) fn is_pinned(&self, surface: PinSurface, id: &str) -> bool {
        self.pins(surface).iter().any(|pinned| pinned == id)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.ribbon.is_empty()
            && self.titlebar.is_empty()
            && self.statusbar.is_empty()
            && self.palette.is_empty()
            && self.macros.is_empty()
    }

    /// Pin or unpin; `Err` says why not (unknown command, surface
    /// full) so the settings UI can show it instead of failing mute.
    pub(crate) fn toggle_pin(&mut self, surface: PinSurface, id: &str) -> Result<bool, String> {
        if command(id).is_none() {
            return Err(format!("Unknown command: {id}"));
        }
        let cap = surface.cap();
        let pins = self.pins_mut(surface);
        if let Some(at) = pins.iter().position(|pinned| pinned == id) {
            pins.remove(at);
            Ok(false)
        } else if pins.len() >= cap {
            Err(format!(
                "The {} holds at most {cap} pinned commands. Unpin one first.",
                surface.label().to_lowercase()
            ))
        } else {
            pins.push(id.to_string());
            Ok(true)
        }
    }

    /// Move the pin at `index` one step; false at either end.
    pub(crate) fn move_pin(&mut self, surface: PinSurface, index: usize, delta: isize) -> bool {
        let pins = self.pins_mut(surface);
        let target = index as isize + delta;
        if index >= pins.len() || target < 0 || target as usize >= pins.len() {
            return false;
        }
        pins.swap(index, target as usize);
        true
    }

    pub(crate) fn macro_named(&self, name: &str) -> Option<&Macro> {
        self.macros
            .iter()
            .find(|held| held.name.eq_ignore_ascii_case(name))
    }

    /// Add a macro after validating it the way the settings UI
    /// promises: a fresh name and 2..=MAX steps of real commands.
    pub(crate) fn add_macro(&mut self, name: &str, steps: &[String]) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Give the macro a name first.".to_string());
        }
        if self.macro_named(name).is_some() {
            return Err(format!("A macro named “{name}” already exists."));
        }
        if self.macros.len() >= MAX_MACROS {
            return Err(format!("At most {MAX_MACROS} macros. Delete one first."));
        }
        if steps.len() < 2 {
            return Err("A macro needs at least two steps — add commands with ＋.".to_string());
        }
        if steps.len() > MAX_MACRO_STEPS {
            return Err(format!("A macro holds at most {MAX_MACRO_STEPS} steps."));
        }
        for step in steps {
            if step.starts_with("macro:") {
                return Err("Macros cannot run other macros.".to_string());
            }
            if command(step).is_none() && !step.starts_with("plugin:") {
                return Err(format!("Unknown command in macro: {step}"));
            }
        }
        self.macros.push(Macro {
            name: name.to_string(),
            steps: steps.to_vec(),
        });
        Ok(())
    }

    /// Drop unknown/duplicate pins, enforce caps, and drop macros
    /// that no longer validate — what is persisted and reloaded is
    /// exactly what the registry understands.
    pub(crate) fn clean(&mut self) {
        for surface in PinSurface::ALL {
            let cleaned = clean_pins(self.pins(surface), surface.cap());
            *self.pins_mut(surface) = cleaned;
        }
        let mut seen: Vec<String> = Vec::new();
        self.macros.retain(|held| {
            let name = held.name.trim();
            let key = name.to_lowercase();
            !name.is_empty()
                && !seen.contains(&key)
                && {
                    seen.push(key);
                    true
                }
                && !held.steps.is_empty()
                && held
                    .steps
                    .iter()
                    .all(|step| command(step).is_some() || step.starts_with("plugin:"))
        });
        self.macros.truncate(MAX_MACROS);
        for held in &mut self.macros {
            held.name = held.name.trim().to_string();
            held.steps.truncate(MAX_MACRO_STEPS);
        }
    }
}

/// Known ids, no duplicates, capped — one surface's pin list.
pub(crate) fn clean_pins(pinned: &[String], cap: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in pinned {
        if command(id).is_some() && !out.contains(id) && out.len() < cap {
            out.push(id.clone());
        }
    }
    out
}

/// One registered command. `default_chord` is canonical (see [`Chord`]);
/// `None` means the command ships unbound and can be given a chord in
/// Settings → Hotkeys.
pub(crate) struct Command {
    pub(crate) id: &'static str,
    pub(crate) title: &'static str,
    pub(crate) category: &'static str,
    pub(crate) description: &'static str,
    /// Extra words the fuzzy filter matches against.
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
        "new-note-new-tab",
        "Create new note in new tab",
        "File",
        "Create a new note and open it in a new tab",
        "create untitled tab",
        Some("primary-shift-n"),
        glyph::FilePlus,
        CmdNewNoteNewTab
    ),
    command!(
        "new-window",
        "Open new window",
        "File",
        "Open the active note in a new window",
        "window popout",
        None,
        glyph::AppWindow,
        CmdNewWindow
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
        "Close every open tab except pinned tabs",
        "notes",
        None,
        glyph::X,
        CmdCloseAllTabs
    ),
    command!(
        "toggle-pin-tab",
        "Pin/unpin tab",
        "Navigate",
        "Pin the active tab so it can't be closed accidentally",
        "pinned lock keep",
        None,
        glyph::Pin,
        CmdTogglePinTab
    ),
    command!(
        "toggle-stacked-tabs",
        "Toggle stacked tabs",
        "Navigate",
        "Slide this pane's tabs as columns (Obsidian stacked tabs)",
        "stack sliding panes columns",
        None,
        glyph::Layers,
        CmdToggleStackedTabs
    ),
    command!(
        "close-other-tabs",
        "Close other tabs",
        "Navigate",
        "Close every tab in this pane except the active and pinned tabs",
        "close others",
        None,
        glyph::X,
        CmdCloseOtherTabs
    ),
    command!(
        "close-tabs-to-right",
        "Close tabs to the right",
        "Navigate",
        "Close tabs right of the active tab, except pinned tabs",
        "close right",
        None,
        glyph::X,
        CmdCloseTabsToRight
    ),
    command!(
        "add-tab-to-new-group",
        "Add tab to new group",
        "Navigate",
        "Put the active tab in a new named, coloured tab group",
        "group colour color label",
        None,
        glyph::Group,
        CmdAddTabToNewGroup
    ),
    command!(
        "remove-tab-from-group",
        "Remove tab from group",
        "Navigate",
        "Take the active tab out of its tab group",
        "ungroup",
        None,
        glyph::Ungroup,
        CmdRemoveTabFromGroup
    ),
    command!(
        "edit-tab-group",
        "Edit tab group",
        "Navigate",
        "Rename or recolour the active tab's group",
        "group rename colour color",
        None,
        glyph::Palette,
        CmdEditTabGroup
    ),
    command!(
        "toggle-tab-group-collapsed",
        "Collapse/expand tab group",
        "Navigate",
        "Collapse or expand the active tab's group in the tab strip",
        "group fold hide",
        None,
        glyph::Group,
        CmdToggleTabGroupCollapsed
    ),
    command!(
        "next-tab",
        "Next tab",
        "Navigate",
        "Switch to the next open tab",
        "cycle",
        Some("ctrl-tab"),
        glyph::ChevronRight,
        CmdNextTab
    ),
    command!(
        "previous-tab",
        "Previous tab",
        "Navigate",
        "Switch to the previous open tab",
        "cycle",
        Some("ctrl-shift-tab"),
        glyph::ChevronLeft,
        CmdPreviousTab
    ),
    command!(
        "go-to-tab-1",
        "Go to tab 1",
        "Navigate",
        "Switch to tab 1 in this pane",
        "tab jump 1",
        Some("primary-1"),
        glyph::Layers,
        CmdGoToTab1
    ),
    command!(
        "go-to-tab-2",
        "Go to tab 2",
        "Navigate",
        "Switch to tab 2 in this pane",
        "tab jump 2",
        Some("primary-2"),
        glyph::Layers,
        CmdGoToTab2
    ),
    command!(
        "go-to-tab-3",
        "Go to tab 3",
        "Navigate",
        "Switch to tab 3 in this pane",
        "tab jump 3",
        Some("primary-3"),
        glyph::Layers,
        CmdGoToTab3
    ),
    command!(
        "go-to-tab-4",
        "Go to tab 4",
        "Navigate",
        "Switch to tab 4 in this pane",
        "tab jump 4",
        Some("primary-4"),
        glyph::Layers,
        CmdGoToTab4
    ),
    command!(
        "go-to-tab-5",
        "Go to tab 5",
        "Navigate",
        "Switch to tab 5 in this pane",
        "tab jump 5",
        Some("primary-5"),
        glyph::Layers,
        CmdGoToTab5
    ),
    command!(
        "go-to-tab-6",
        "Go to tab 6",
        "Navigate",
        "Switch to tab 6 in this pane",
        "tab jump 6",
        Some("primary-6"),
        glyph::Layers,
        CmdGoToTab6
    ),
    command!(
        "go-to-tab-7",
        "Go to tab 7",
        "Navigate",
        "Switch to tab 7 in this pane",
        "tab jump 7",
        Some("primary-7"),
        glyph::Layers,
        CmdGoToTab7
    ),
    command!(
        "go-to-tab-8",
        "Go to tab 8",
        "Navigate",
        "Switch to tab 8 in this pane",
        "tab jump 8",
        Some("primary-8"),
        glyph::Layers,
        CmdGoToTab8
    ),
    command!(
        "go-to-last-tab",
        "Go to last tab",
        "Navigate",
        "Switch to the last tab in this pane",
        "tab jump last",
        Some("primary-9"),
        glyph::Layers,
        CmdGoToLastTab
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
        "Rename the active note inline — title is the file name, links are rewritten",
        "move title",
        None,
        glyph::Pencil,
        CmdRenameNote
    ),
    command!(
        "rename-folder",
        "Rename file or folder",
        "File",
        "Rename the selected explorer entry inline (links are rewritten)",
        "move directory",
        Some("f2"),
        glyph::Pencil,
        CmdRenameFolder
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
        None,
        glyph::Bookmark,
        CmdToggleBookmark
    ),
    command!(
        "bookmark-heading",
        "Bookmark current heading",
        "Bookmarks",
        "Bookmark the heading at or above the caret",
        "star section anchor",
        None,
        glyph::ListTree,
        CmdBookmarkHeading
    ),
    command!(
        "bookmark-block",
        "Bookmark current block",
        "Bookmarks",
        "Bookmark the block at the caret, adding a ^block-id if it has none",
        "star anchor paragraph",
        None,
        glyph::Link2,
        CmdBookmarkBlock
    ),
    command!(
        "bookmark-search",
        "Bookmark current search",
        "Bookmarks",
        "Save the current search query as a bookmark",
        "star query saved",
        None,
        glyph::Search,
        CmdBookmarkSearch
    ),
    command!(
        "bookmark-folder",
        "Bookmark current folder",
        "Bookmarks",
        "Bookmark the folder holding the active note",
        "star directory",
        None,
        glyph::Folder,
        CmdBookmarkFolder
    ),
    command!(
        "bookmark-all-tabs",
        "Bookmark all tabs",
        "Bookmarks",
        "Bookmark every open tab in this pane",
        "star tabs group",
        None,
        glyph::Bookmark,
        CmdBookmarkAllTabs
    ),
    command!(
        "new-bookmark-group",
        "New bookmark group",
        "Bookmarks",
        "Create a group in the bookmarks panel",
        "folder organize",
        None,
        glyph::FolderPlus,
        CmdNewBookmarkGroup
    ),
    command!(
        "copy-note-path",
        "Copy path from system root",
        "File",
        "Copy the active note's absolute path to the clipboard",
        "clipboard absolute full",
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
        "export-pdf-batch",
        "Export folder / vault to PDF (batch / book)",
        "File",
        "Batch-export notes to PDF, or combine them into one book with a contents page",
        "print book batch folder vault combine",
        None,
        glyph::BookOpen,
        CmdExportPdfBatch
    ),
    command!(
        "print-note",
        "Print note",
        "File",
        "Print the active note via PDF and the system print route (Ctrl+P opens the palette, as in Obsidian)",
        "printer paper hardcopy",
        None,
        glyph::Printer,
        CmdPrintNote
    ),
    command!(
        "export-dialog",
        "Print & export…",
        "File",
        "Open the print and export dialog (PDF, HTML, site, DOCX, ODT, text)",
        "share publish convert",
        None,
        glyph::Share,
        CmdExportDialog
    ),
    command!(
        "export-html",
        "Export to HTML",
        "File",
        "Export the active note as one self-contained HTML file",
        "web page publish share",
        None,
        glyph::FileCode,
        CmdExportHtml
    ),
    command!(
        "export-site",
        "Export vault as static site",
        "File",
        "Export every note as a linked HTML site with navigation and search",
        "website publish web html",
        None,
        glyph::Globe,
        CmdExportSite
    ),
    command!(
        "export-web-app",
        "Export vault as web app",
        "File",
        "Export the vault as one HTML file that edits and previews notes in the browser (localStorage persistence)",
        "web app browser publish html wasm",
        None,
        glyph::Globe,
        CmdExportWebApp
    ),
    command!(
        "publish-site",
        "Publish static site…",
        "File",
        "Publish selected notes / a folder / the vault as a deployable static site with backlinks, graph and search",
        "publish website deploy static site share",
        None,
        glyph::Globe,
        CmdPublishSite
    ),
    command!(
        "export-docx",
        "Export to DOCX",
        "File",
        "Export the active note as a Word document via pandoc",
        "word document pandoc",
        None,
        glyph::FileText,
        CmdExportDocx
    ),
    command!(
        "export-odt",
        "Export to ODT",
        "File",
        "Export the active note as an OpenDocument text via pandoc",
        "libreoffice document pandoc",
        None,
        glyph::FileText,
        CmdExportOdt
    ),
    command!(
        "export-text",
        "Export as plain text",
        "File",
        "Export the active note as a plain-text file",
        "txt strip markup",
        None,
        glyph::FileText,
        CmdExportText
    ),
    command!(
        "copy-as-html",
        "Copy as HTML",
        "File",
        "Copy the active note's HTML source to the clipboard",
        "clipboard rich text web",
        None,
        glyph::Copy,
        CmdCopyAsHtml
    ),
    command!(
        "copy-as-plain-text",
        "Copy as plain text",
        "File",
        "Copy the active note as plain text to the clipboard",
        "clipboard strip markup",
        None,
        glyph::Copy,
        CmdCopyAsPlain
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
        "Find or create a note, jump to a heading",
        "open note file heading alias create recent",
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
        "toggle-navigator-explorer",
        "Toggle navigator explorer",
        "View",
        "Switch the explorer between the file tree and navigator mode (folder tree + note previews)",
        "navigator explorer folders previews notebook",
        None,
        glyph::ListTree,
        CmdToggleNavigator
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
        None,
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
        "show-links",
        "Show links",
        "View",
        "Outgoing links and unlinked mentions of the active note",
        "links outgoing mentions",
        None,
        glyph::ArrowRight,
        CmdShowLinks
    ),
    command!(
        "toggle-backlinks-in-document",
        "Toggle backlinks in document",
        "View",
        "Show linked and unlinked mentions at the end of every note",
        "backlinks mentions document embedded",
        None,
        glyph::Link2,
        CmdToggleBacklinksInDocument
    ),
    command!(
        "show-related-notes",
        "Show related notes",
        "View",
        "Show notes related to the active note (on-device local AI)",
        "related similar ai embeddings local",
        None,
        glyph::Sparkles,
        CmdShowRelatedNotes
    ),
    command!(
        "show-link-suggestions",
        "Show suggested links",
        "View",
        "Unlinked mentions of other notes, offered as wikilinks (never auto-applied)",
        "suggested links autolink mentions wikilink",
        None,
        glyph::Link2,
        CmdShowLinkSuggestions
    ),
    command!(
        "scan-attachments-ocr",
        "Scan attachments for OCR search",
        "Search",
        "OCR image attachments with tesseract (if installed) so search finds their text",
        "ocr tesseract scan attachments images text",
        None,
        glyph::FileImage,
        CmdScanOcr
    ),
    command!(
        "show-duplicates",
        "Find duplicate notes",
        "View",
        "Near-duplicate notes by shared phrasing, with a confirm-first merge",
        "duplicates merge near duplicate copies",
        None,
        glyph::Copy,
        CmdShowDuplicates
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
        "show-tasks",
        "Show tasks",
        "Tasks",
        "Show every task in the vault, grouped by due date",
        "todo global overdue due checklist",
        None,
        glyph::ListTodo,
        CmdShowTasks
    ),
    command!(
        "show-reports",
        "Show vault reports",
        "View",
        "Orphan, dead-end, broken-link and duplicate-title reports",
        "orphans dead ends broken links duplicates health",
        None,
        glyph::ClipboardList,
        CmdShowReports
    ),
    command!(
        "show-ai-panel",
        "Show AI panel",
        "View",
        "Semantic search, AI chat and tag suggestions",
        "ai semantic embeddings related sparkles",
        None,
        glyph::Sparkles,
        CmdShowAiPanel
    ),
    command!(
        "semantic-search",
        "Semantic search",
        "Search",
        "Find notes by meaning, fully on-device",
        "semantic meaning related embeddings offline",
        None,
        glyph::Sparkles,
        CmdSemanticSearch
    ),
    command!(
        "ai-chat",
        "Chat with your vault (AI)",
        "View",
        "Ask questions answered from retrieved notes; bring your own key",
        "ai chat ask llm gpt",
        None,
        glyph::Sparkles,
        CmdAiChat
    ),
    command!(
        "suggest-tags",
        "Suggest tags for active note",
        "View",
        "Auto-tagging suggestions from similar notes; never auto-applied",
        "tags auto-tag suggestions labels",
        None,
        glyph::Tag,
        CmdSuggestTags
    ),
    command!(
        "show-vault-statistics",
        "Show vault statistics",
        "View",
        "Note, word, link and tag counts with a growth chart",
        "stats counts growth words",
        None,
        glyph::ChartColumn,
        CmdShowVaultStats
    ),
    command!(
        "open-flashcards",
        "Open flashcards review",
        "Study",
        "Review due flashcards with SM-2 scheduling",
        "flashcards srs spaced repetition review cards anki",
        None,
        glyph::Layers,
        CmdOpenFlashcards
    ),
    command!(
        "export-flashcards-anki",
        "Export flashcards as Anki deck",
        "Study",
        "Write all flashcards to an Anki .apkg deck (plus CSV) in the vault",
        "flashcards anki export apkg csv deck",
        None,
        glyph::Layers,
        CmdExportFlashcardsAnki
    ),
    command!(
        "open-study-mode",
        "Open study mode",
        "Study",
        "Exam countdowns, syllabus progress, revision due, pomodoro",
        "study exam syllabus revision pomodoro countdown",
        None,
        glyph::BookOpen,
        CmdOpenStudyMode
    ),
    command!(
        "check-task-reminders",
        "Check task reminders now",
        "Study",
        "Fire any due task reminders (quiet hours still apply)",
        "reminders due tasks notify snooze",
        None,
        glyph::Clock,
        CmdCheckTaskReminders
    ),
    command!(
        "toggle-pomodoro",
        "Start or pause pomodoro",
        "Study",
        "25 minute focus timer tied to the active note",
        "pomodoro focus timer break study",
        None,
        glyph::Clock,
        CmdTogglePomodoro
    ),
    command!(
        "random-note",
        "Open random note",
        "Navigate",
        "Open a random note from the vault",
        "shuffle dice surprise",
        None,
        glyph::Shuffle,
        CmdRandomNote
    ),
    command!(
        "random-note-from-search",
        "Open random note from search results",
        "Navigate",
        "Open a random note from the current search results",
        "shuffle dice search results",
        None,
        glyph::Dices,
        CmdRandomNoteFromSearch
    ),
    command!(
        "rename-tag",
        "Rename or merge tag…",
        "Tags",
        "Rename the selected tag across the vault, with preview",
        "tag merge rename",
        None,
        glyph::Tag,
        CmdRenameTag
    ),
    command!(
        "extract-selection-to-note",
        "Extract selection to new note",
        "Editor",
        "Move the selection into a new note, leaving a link behind",
        "note composer extract selection",
        None,
        glyph::Scissors,
        CmdExtractSelection
    ),
    command!(
        "split-note-by-headings",
        "Split note by headings",
        "Editor",
        "Split the active note into one note per heading section",
        "note composer split headings sections",
        None,
        glyph::Split,
        CmdSplitNote
    ),
    command!(
        "open-web-viewer",
        "Open web viewer",
        "View",
        "Read a web page in the reader-mode web viewer (Ctrl+click a web link too)",
        "web browser reader url link page fetch",
        Some("primary-shift-o"),
        glyph::Globe,
        CmdOpenWebViewer
    ),
    command!(
        "save-web-clip",
        "Save web page as note",
        "View",
        "Clip the web viewer's article into a note with its source",
        "web clip save article reader",
        None,
        glyph::BookmarkPlus,
        CmdSaveWebClip
    ),
    command!(
        "clip-url",
        "Clip URL…",
        "View",
        "Fetch a web page and save it as a note with its source",
        "web clipper save article url fetch bookmarklet",
        None,
        glyph::Scissors,
        CmdClipUrl
    ),
    command!(
        "copy-clip-bookmarklet",
        "Copy clip bookmarklet",
        "View",
        "Copy the browser bookmarklet that clips the current page into MindVault",
        "web clipper bookmarklet browser",
        None,
        glyph::BookmarkPlus,
        CmdCopyClipBookmarklet
    ),
    command!(
        "save-link",
        "Save link to bucket…",
        "Capture",
        "Paste a URL; it is fetched in the background into links/ to read later",
        "link bucket save url read later bookmark pocket",
        Some("primary-shift-l"),
        glyph::BookmarkPlus,
        CmdSaveLink
    ),
    command!(
        "open-link-bucket",
        "Open link bucket",
        "Capture",
        "Open links/index.md — every saved link with date, title and status",
        "link bucket saved links read later index",
        None,
        glyph::Inbox,
        CmdOpenLinkBucket
    ),
    command!(
        "insert-citation",
        "Insert citation…",
        "Editor",
        "Look up a DOI, arXiv id, ISBN or URL and insert [@citekey]",
        "citation bibtex doi arxiv isbn reference",
        None,
        glyph::Quote,
        CmdInsertCitation
    ),
    command!(
        "insert-reference-list",
        "Insert reference list",
        "Editor",
        "Render the references cited in this note from references.bib",
        "citation bibliography references bibtex",
        None,
        glyph::BookOpen,
        CmdInsertReferenceList
    ),
    command!(
        "share-note",
        "Share note…",
        "File",
        "Share the active note as standalone HTML or a secret gist",
        "share gist html link publish",
        None,
        glyph::Share,
        CmdShareNote
    ),
    command!(
        "image-zoom-in",
        "Image: zoom in",
        "Media",
        "Zoom the open image in (or scroll over it)",
        "image viewer magnify",
        None,
        glyph::ZoomIn,
        CmdMediaZoomIn
    ),
    command!(
        "image-zoom-out",
        "Image: zoom out",
        "Media",
        "Zoom the open image out",
        "image viewer shrink",
        None,
        glyph::ZoomOut,
        CmdMediaZoomOut
    ),
    command!(
        "image-zoom-fit",
        "Image: fit to pane",
        "Media",
        "Fit the whole image inside the pane",
        "image viewer fit",
        None,
        glyph::Maximize,
        CmdMediaZoomFit
    ),
    command!(
        "image-zoom-actual",
        "Image: actual size (100%)",
        "Media",
        "Show the image at one pixel per screen pixel",
        "image viewer 100% actual",
        None,
        glyph::Image,
        CmdMediaZoomActual
    ),
    command!(
        "media-next-in-folder",
        "Media: next file in folder",
        "Media",
        "Open the next image/audio/video file beside this one",
        "image audio video next",
        None,
        glyph::ChevronRight,
        CmdMediaNext
    ),
    command!(
        "media-previous-in-folder",
        "Media: previous file in folder",
        "Media",
        "Open the previous image/audio/video file beside this one",
        "image audio video previous",
        None,
        glyph::ChevronLeft,
        CmdMediaPrevious
    ),
    command!(
        "media-copy-path",
        "Media: copy file path",
        "Media",
        "Copy the open image/media file's path to the clipboard",
        "image audio video clipboard path",
        None,
        glyph::Copy,
        CmdMediaCopyPath
    ),
    command!(
        "media-play-pause",
        "Media: play / pause",
        "Media",
        "Play or pause the open audio/video file (via ffplay)",
        "audio video player play pause",
        None,
        glyph::Play,
        CmdMediaPlayPause
    ),
    command!(
        "record-audio",
        "Start/stop audio recording",
        "Media",
        "Record from the microphone into the attachments folder and embed it in the active note",
        "audio recorder microphone voice memo",
        None,
        glyph::Mic,
        CmdRecordAudio
    ),
    command!(
        "global-capture",
        "Global capture to inbox",
        "Capture",
        "Capture a timestamped entry into Inbox.md (bind mindvault capture --inbox in your OS for a global hotkey)",
        "inbox global jot triage",
        Some("primary-shift-i"),
        glyph::Inbox,
        CmdGlobalCapture
    ),
    command!(
        "inbox-triage",
        "Triage inbox",
        "Capture",
        "Move untriaged Inbox.md entries into a note or today's daily note",
        "inbox triage process",
        None,
        glyph::ListChecks,
        CmdInboxTriage
    ),
    command!(
        "voice-to-text",
        "Voice to text",
        "Capture",
        "Speak in English or বাংলা; your words land in the active note",
        "speech transcribe dictation microphone bangla bengali",
        None,
        glyph::AudioLines,
        CmdVoiceToText
    ),
    command!(
        "backup-now",
        "Back up vault now",
        "Vault",
        "Create a zip backup of the vault in the configured backup folder",
        "backup zip archive snapshot",
        None,
        glyph::Archive,
        CmdBackupNow
    ),
    command!(
        "backup-health",
        "Backup health",
        "Vault",
        "Backup destination, schedule, retention, encryption and restore-test",
        "backup restore verify retention schedule",
        None,
        glyph::ShieldCheck,
        CmdBackupHealth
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
        "start-presentation",
        "Start presentation",
        "View",
        "Present the active note as slides, split on ---",
        "slides deck present slideshow speaker",
        None,
        glyph::Presentation,
        CmdStartPresentation
    ),
    command!(
        "export-slides-html",
        "Export slides as HTML",
        "File",
        "Write the active note's slides as a self-contained HTML deck",
        "slides deck html export present",
        None,
        glyph::FileDown,
        CmdExportSlidesHtml
    ),
    command!(
        "export-slides-pdf",
        "Export slides as PDF",
        "File",
        "Write the active note's slides as a landscape PDF",
        "slides deck pdf export present",
        None,
        glyph::FileDown,
        CmdExportSlidesPdf
    ),
    command!(
        "open-mind-map",
        "Open mind map",
        "View",
        "Map of the active note's headings and wikilinks",
        "mindmap outline headings tree map",
        None,
        glyph::Network,
        CmdOpenMindMap
    ),
    command!(
        "graph-controls",
        "Toggle graph controls",
        "View",
        "Show or hide the graph filters, groups, display and forces panel",
        "graph filters forces legend relations",
        None,
        glyph::GitGraph,
        CmdGraphControls
    ),
    command!(
        "graph-animate",
        "Animate graph",
        "View",
        "Replay the graph reveal, hub notes first",
        "graph timelapse replay",
        None,
        glyph::GitGraph,
        CmdGraphAnimate
    ),
    command!(
        "graph-fit",
        "Fit graph to view",
        "View",
        "Zoom and pan so the whole graph fits the pane",
        "graph zoom frame",
        None,
        glyph::GitGraph,
        CmdGraphFit
    ),
    command!(
        "new-canvas",
        "New canvas",
        "File",
        "Create a new canvas board in the vault",
        "board whiteboard create",
        None,
        glyph::SquareDashed,
        CmdNewCanvas
    ),
    command!(
        "open-canvas",
        "Open canvas",
        "View",
        "Open a canvas board from the vault",
        "board whiteboard",
        None,
        glyph::SquareDashed,
        CmdOpenCanvas
    ),
    command!(
        "new-drawing",
        "New drawing",
        "File",
        "Create a new Excalidraw-compatible drawing in the vault",
        "excalidraw sketch whiteboard draw create",
        None,
        glyph::Pencil,
        CmdNewDrawing
    ),
    command!(
        "open-drawing",
        "Open drawing",
        "View",
        "Open a drawing from the vault",
        "excalidraw sketch whiteboard draw",
        None,
        glyph::Pencil,
        CmdOpenDrawing
    ),
    command!(
        "export-drawing-svg",
        "Export drawing as SVG",
        "File",
        "Export the open drawing as an SVG beside it",
        "excalidraw drawing svg export",
        None,
        glyph::FileDown,
        CmdExportDrawingSvg
    ),
    command!(
        "export-drawing-png",
        "Export drawing as PNG",
        "File",
        "Export the open drawing as a PNG beside it",
        "excalidraw drawing png export image",
        None,
        glyph::FileImage,
        CmdExportDrawingPng
    ),
    command!(
        "new-base",
        "New base",
        "File",
        "Create a new base (database view) in the vault",
        "database table create",
        None,
        glyph::Table,
        CmdNewBase
    ),
    command!(
        "open-base",
        "Open base",
        "View",
        "Open a base (database view) from the vault",
        "database table",
        None,
        glyph::Table,
        CmdOpenBase
    ),
    command!(
        "new-todo-board",
        "New todo board",
        "File",
        "Create a new .todo board in the vault",
        "todo board tasks kanban create",
        None,
        glyph::ListTodo,
        CmdNewTodoBoard
    ),
    command!(
        "open-todo-board",
        "Open todo board",
        "View",
        "Open a .todo board from the vault",
        "todo board tasks kanban",
        None,
        glyph::ListTodo,
        CmdOpenTodoBoard
    ),
    command!(
        "new-kanban-board",
        "New kanban board",
        "File",
        "Create a new kanban board note in the vault",
        "kanban board tasks create",
        None,
        glyph::LayoutGrid,
        CmdNewKanbanBoard
    ),
    command!(
        "toggle-kanban-board",
        "Toggle kanban board",
        "View",
        "Switch the active note between board and markdown",
        "kanban board markdown",
        None,
        glyph::LayoutGrid,
        CmdToggleKanbanBoard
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
        "toggle-reading-view",
        "Toggle reading view",
        "Editor",
        "Switch between reading view and editing (block editor, live preview or source)",
        "reading read preview edit view mode",
        Some("primary-e"),
        glyph::BookOpen,
        CmdToggleReading
    ),
    command!(
        "reading-view",
        "Reading view",
        "Editor",
        "Show this tab rendered and read-only",
        "reading read preview view mode",
        None,
        glyph::BookOpen,
        CmdReadingView
    ),
    command!(
        "block-editor",
        "Block editor",
        "Editor",
        "Edit this tab as rendered blocks",
        "block editor blocks wysiwyg edit view mode",
        None,
        glyph::LayoutGrid,
        CmdBlockEditor
    ),
    command!(
        "live-preview",
        "Live preview",
        "Editor",
        "Edit this tab rendered in place, markdown syntax revealed at the caret",
        "live preview edit view mode",
        None,
        glyph::SquarePen,
        CmdLivePreview
    ),
    command!(
        "source-mode",
        "Source mode",
        "Editor",
        "Edit this tab as raw markdown",
        "source markdown raw edit view mode",
        None,
        glyph::Code,
        CmdSourceMode
    ),
    command!(
        "toggle-source-mode",
        "Toggle source mode",
        "Editor",
        "Switch between source mode and the rendered editing face (block editor or live preview)",
        "markdown raw edit",
        Some("primary-shift-e"),
        glyph::Code,
        CmdToggleSource
    ),
    command!(
        "zoom-in",
        "Zoom in",
        "View",
        "Zoom the document in 10%, up to 500%; icons scale with it (persisted)",
        "increase font size bigger larger text icon size",
        Some("primary-="),
        glyph::ZoomIn,
        CmdZoomIn
    ),
    command!(
        "zoom-out",
        "Zoom out",
        "View",
        "Zoom the document out 10%, down to 25%; icons scale with it (persisted)",
        "decrease font size smaller text icon size",
        Some("primary--"),
        glyph::ZoomOut,
        CmdZoomOut
    ),
    command!(
        "zoom-reset",
        "Reset zoom",
        "View",
        "Return to the configured font sizes",
        "font size default 100%",
        Some("primary-0"),
        glyph::RotateCcw,
        CmdZoomReset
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
        "toggle-editor-alignment",
        "Toggle editor alignment (left / centered)",
        "Editor",
        "Start the readable editor column at the left or centre it",
        "alignment left centered centre column",
        None,
        glyph::TextWrap,
        CmdToggleEditorAlignment
    ),
    command!(
        "toggle-focus-mode",
        "Toggle typewriter / focus mode",
        "Editor",
        "Keep the caret line centred and dim unfocused paragraphs",
        "typewriter focus dim centre center writing",
        Some("primary-shift-y"),
        glyph::Focus,
        CmdToggleFocusMode
    ),
    command!(
        "toggle-line-numbers",
        "Toggle line numbers",
        "Editor",
        "Show line numbers in source mode",
        "line numbers gutter source",
        None,
        glyph::ListOrdered,
        CmdToggleLineNumbers
    ),
    command!(
        "toggle-vim-mode",
        "Toggle Vim mode",
        "Editor",
        "Modal editing: normal, insert and visual modes",
        "vim modal normal insert visual hjkl",
        None,
        glyph::SquarePen,
        CmdToggleVimMode
    ),
    command!(
        "toggle-spellcheck",
        "Toggle spellcheck",
        "Editor",
        "Underline misspelled words in live preview",
        "spelling dictionary underline",
        None,
        glyph::BookOpen,
        CmdToggleSpellcheck
    ),
    command!(
        "go-back",
        "Go back",
        "Navigate",
        "Back to the previously visited note",
        "history previous",
        Some("alt-left"),
        glyph::ArrowLeft,
        CmdGoBack
    ),
    command!(
        "go-forward",
        "Go forward",
        "Navigate",
        "Forward to the next visited note",
        "history next",
        Some("alt-right"),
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
        "open-mcp-log",
        "Open MCP log",
        "App",
        "Live log of MCP client tool calls for this vault",
        "mcp agent claude log activity",
        None,
        glyph::Plug,
        CmdOpenMcpLog
    ),
    command!(
        "check-for-updates",
        "Check for updates",
        "App",
        "Check GitHub Releases for a newer MindVault",
        "update upgrade version release download",
        None,
        glyph::RefreshCw,
        CmdCheckForUpdates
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
        "create-task",
        "Create task",
        "Tasks",
        "Add a task with a due date to the active note",
        "todo checkbox due",
        None,
        glyph::Check,
        CmdCreateTask
    ),
    command!(
        "edit-task",
        "Edit task",
        "Tasks",
        "Edit the task under the caret (description, priority, due date)",
        "todo checkbox due",
        None,
        glyph::SquarePen,
        CmdEditTask
    ),
    command!(
        "toggle-performance-overlay",
        "Toggle developer mode",
        "View",
        "Show or hide the bottom-right FPS / CPU / GPU / memory overlay",
        "fps cpu gpu memory stats developer perf meter",
        None,
        glyph::Zap,
        CmdToggleStats
    ),
    command!(
        "show-git-panel",
        "Show Git panel",
        "Git",
        "Stage, commit, pull, push and switch branches",
        "git source control status branch",
        None,
        glyph::GitGraph,
        CmdShowGitPanel
    ),
    command!(
        "git-commit",
        "Git: commit changes",
        "Git",
        "Open the commit dialog (staged only, or all vault changes)",
        "git commit staged all",
        None,
        glyph::Check,
        CmdGitCommit
    ),
    command!(
        "git-pull",
        "Git: pull",
        "Git",
        "Pull the current branch (never forced)",
        "git pull fetch merge sync",
        None,
        glyph::ChevronDown,
        CmdGitPull
    ),
    command!(
        "git-push",
        "Git: push",
        "Git",
        "Push the current branch (never forced)",
        "git push sync upload",
        None,
        glyph::ChevronUp,
        CmdGitPush
    ),
    command!(
        "git-time-machine",
        "Git: time machine for this note",
        "Git",
        "Scrub through this note's history with a read-only preview and restore",
        "git history time machine scrub versions preview restore",
        None,
        glyph::Clock,
        CmdGitTimeMachine
    ),
    command!(
        "git-blame",
        "Git: blame this note",
        "Git",
        "Who last touched each line of this note, and in which commit",
        "git blame author annotate lines history",
        None,
        glyph::GitGraph,
        CmdGitBlame
    ),
    command!(
        "git-stash",
        "Git: stash vault changes",
        "Git",
        "Park uncommitted vault changes on the stash stack (pop them in the Git panel)",
        "git stash park changes branch switch",
        None,
        glyph::GitGraph,
        CmdGitStash
    ),
    command!(
        "open-sync",
        "Sync: open sync dialog",
        "Sync",
        "Git sync strategy, WebDAV/S3 remote target, dry-run preview, conflict resolution",
        "sync git webdav s3 remote backup conflict",
        None,
        glyph::RefreshCw,
        CmdOpenSync
    ),
    command!(
        "git-sync-now",
        "Sync: git sync now",
        "Sync",
        "Auto-commit, pull and push this vault (never forced)",
        "git sync commit pull push",
        None,
        glyph::GitGraph,
        CmdGitSyncNow
    ),
    command!(
        "remote-sync-now",
        "Sync: remote sync now",
        "Sync",
        "Sync this vault with its WebDAV/S3 target",
        "webdav s3 remote sync upload download",
        None,
        glyph::RefreshCw,
        CmdRemoteSyncNow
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
    command!(
        "find-in-note",
        "Find in note",
        "Editor",
        "Search the active note",
        "search current file",
        Some("primary-f"),
        glyph::Search,
        CmdFindInNote
    ),
    command!(
        "replace-in-note",
        "Find and replace in note",
        "Editor",
        "Replace text in the active note",
        "search substitute",
        Some("primary-h"),
        glyph::Replace,
        CmdReplaceInNote
    ),
    // Obsidian has no vault-wide replace (its search panel is
    // read-only); the chord is VS Code's Ctrl/Cmd+Shift+H, next to
    // Obsidian's Ctrl/Cmd+Shift+F search above.
    command!(
        "replace-in-vault",
        "Search and replace in vault",
        "Editor",
        "Preview and replace text across every note, confirming per file and per match",
        "find substitute all files global",
        // Unbound: primary-shift-h is the editor's ToggleHighlight
        // (deeper context), so a global chord there never fired while
        // editing. Obsidian ships vault-replace unbound too.
        None,
        glyph::Replace,
        CmdReplaceInVault
    ),
    command!(
        "find-next",
        "Find next match",
        "Editor",
        "Jump to the next find match",
        "search forward",
        Some("f3"),
        glyph::ChevronDown,
        CmdFindNext
    ),
    command!(
        "find-previous",
        "Find previous match",
        "Editor",
        "Jump to the previous find match",
        "search backward",
        Some("shift-f3"),
        glyph::ChevronUp,
        CmdFindPrevious
    ),
    // Folding, with Obsidian's command names. Obsidian ships all five
    // unbound — folding is a mouse action there until the user assigns
    // hotkeys — so the defaults are None and Settings -> Hotkeys is
    // where they get chords.
    command!(
        "toggle-fold",
        "Toggle fold on the current line",
        "Editor",
        "Fold or unfold the heading or list item at the caret",
        "collapse expand section heading list",
        None,
        glyph::ChevronsDownUp,
        CmdToggleFold
    ),
    command!(
        "fold-all",
        "Fold all headings and lists",
        "Editor",
        "Collapse every heading and list in the note",
        "collapse all outline",
        None,
        glyph::ChevronRight,
        CmdFoldAll
    ),
    command!(
        "unfold-all",
        "Unfold all headings and lists",
        "Editor",
        "Expand every folded heading and list in the note",
        "expand all outline",
        None,
        glyph::ChevronDown,
        CmdUnfoldAll
    ),
    command!(
        "fold-more",
        "Fold more",
        "Editor",
        "Fold the deepest unfolded section at the caret",
        "collapse section progressive",
        None,
        glyph::ChevronUp,
        CmdFoldMore
    ),
    command!(
        "fold-less",
        "Fold less",
        "Editor",
        "Unfold one level at the caret",
        "expand section progressive",
        None,
        glyph::ChevronDown,
        CmdFoldLess
    ),
    // Paste as plain text ships unbound here for the same reason the
    // fold commands do: its chord, Ctrl+Shift+V, belongs to the
    // editor's own keymap, scoped to the editor, so it cannot paste
    // into a note while the keyboard is in a search field. This entry
    // is the palette row and the rebindable name.
    command!(
        "paste-as-plain-text",
        "Paste as plain text",
        "Editor",
        "Paste the clipboard exactly as written, without formatting (Ctrl+Shift+V in the editor)",
        "paste plain unformatted literal clipboard",
        None,
        glyph::Copy,
        CmdPastePlain
    ),
    command!(
        "quick-capture",
        "Quick capture",
        "Capture",
        "Capture text into a note without leaving this one",
        "inbox append jot",
        Some("primary-shift-q"),
        glyph::Zap,
        CmdQuickCapture
    ),
    command!(
        "new-unique-note",
        "New unique note",
        "Capture",
        "Create a note with a timestamp ID",
        "zettelkasten id timestamp",
        Some("primary-shift-u"),
        glyph::FilePlus,
        CmdNewUniqueNote
    ),
    command!(
        "insert-template",
        "Insert template",
        "Templates",
        "Insert a template into the active note",
        "expand variables snippet",
        Some("alt-t"),
        glyph::FileText,
        CmdInsertTemplate
    ),
    command!(
        "insert-math-block",
        "Insert math block",
        "Editor",
        "Insert a $$…$$ display math block at the cursor",
        "latex tex equation formula katex",
        None,
        glyph::Sigma,
        CmdInsertMathBlock
    ),
    command!(
        "insert-inline-math",
        "Insert inline math",
        "Editor",
        "Wrap the selection in $…$ inline math",
        "latex tex equation formula katex",
        None,
        glyph::Sigma,
        CmdInsertInlineMath
    ),
    command!(
        "insert-date",
        "Insert date",
        "Editor",
        "Insert today's date at the cursor",
        "today calendar timestamp",
        None,
        glyph::CalendarDays,
        CmdInsertDate
    ),
    command!(
        "insert-time",
        "Insert time",
        "Editor",
        "Insert the current time at the cursor",
        "now clock timestamp",
        None,
        glyph::Clock,
        CmdInsertTime
    ),
    command!(
        "insert-datetime",
        "Insert date and time",
        "Editor",
        "Insert the current date and time at the cursor",
        "now today timestamp",
        None,
        glyph::Clock,
        CmdInsertDatetime
    ),
    command!(
        "insert-emoji",
        "Insert emoji",
        "Editor",
        "Open the :shortcode: emoji picker at the cursor",
        "emoticon smiley picker",
        None,
        glyph::Sparkles,
        CmdInsertEmoji
    ),
    command!(
        "insert-footnote",
        "Insert footnote",
        "Editor",
        "Insert a footnote reference at the cursor",
        "reference note citation",
        None,
        glyph::BookOpen,
        CmdInsertFootnote
    ),
    command!(
        "insert-wikilink",
        "Insert wikilink",
        "Editor",
        "Start a [[wikilink]] at the cursor",
        "link internal note",
        None,
        glyph::Link2,
        CmdInsertWikilink
    ),
    command!(
        "insert-link",
        "Insert markdown link",
        "Editor",
        "Wrap the selection in a [text](url) link",
        "link url href markdown",
        Some("primary-k"),
        glyph::Link2,
        CmdInsertLink
    ),
    command!(
        "toggle-comment",
        "Toggle comment",
        "Editor",
        "Wrap or unwrap the selection in %%comment%% markers",
        "comment percent hide",
        Some("primary-/"),
        glyph::MessageSquare,
        CmdToggleComment
    ),
    command!(
        "add-property",
        "Add file property",
        "Editor",
        "Add a frontmatter property to the active note",
        "property frontmatter yaml metadata",
        Some("primary-;"),
        glyph::SquarePen,
        CmdAddProperty
    ),
    command!(
        "toggle-checkbox",
        "Toggle checkbox",
        "Editor",
        "Check or uncheck the task at the caret (plain lines become tasks)",
        "task todo check done",
        Some("primary-l"),
        glyph::ListTodo,
        CmdToggleCheckbox
    ),
    command!(
        "delete-line",
        "Delete line",
        "Editor",
        "Delete the line at the caret",
        "delete remove line block",
        Some("primary-shift-k"),
        glyph::Trash,
        CmdDeleteLine
    ),
    command!(
        "toggle-code",
        "Toggle inline code",
        "Editor",
        "Wrap or unwrap the selection in `code` marks",
        "code monospace inline",
        None,
        glyph::Code,
        CmdToggleCode
    ),
    command!(
        "insert-embed",
        "Insert embed",
        "Editor",
        "Start an ![[embed]] at the cursor",
        "transclude image note",
        None,
        glyph::Image,
        CmdInsertEmbed
    ),
    command!(
        "insert-mermaid",
        "Insert Mermaid diagram",
        "Editor",
        "Insert a ```mermaid fence at the cursor",
        "diagram flowchart graph chart",
        None,
        glyph::GitGraph,
        CmdInsertMermaid
    ),
    command!(
        "import-notes",
        "Import notes…",
        "File",
        "Import from Notion, Evernote, Bear, Roam, Google Keep, Zotero or a markdown folder",
        "import notion evernote bear roam keep zotero migrate",
        None,
        glyph::FolderPlus,
        CmdImportNotes
    ),
    command!(
        "open-diagram-editor",
        "Open Mermaid diagram editor",
        "Editor",
        "Edit a Mermaid diagram with live preview",
        "mermaid diagram flowchart editor preview",
        None,
        glyph::GitGraph,
        CmdOpenDiagramEditor
    ),
    command!(
        "diagram-gallery",
        "Insert diagram from gallery",
        "Editor",
        "Pick a Mermaid diagram template (every diagram type)",
        "mermaid diagram template gallery insert",
        None,
        glyph::Sparkles,
        CmdDiagramGallery
    ),
    command!(
        "export-diagram-svg",
        "Export diagram as SVG",
        "Editor",
        "Export the diagram in the Mermaid editor as SVG",
        "mermaid diagram export svg vector",
        None,
        glyph::GitGraph,
        CmdExportDiagramSvg
    ),
    command!(
        "export-diagram-png",
        "Export diagram as PNG",
        "Editor",
        "Export the diagram in the Mermaid editor as PNG",
        "mermaid diagram export png image",
        None,
        glyph::Image,
        CmdExportDiagramPng
    ),
    command!(
        "insert-dataview-query",
        "Insert Dataview query",
        "Editor",
        "Insert a ```dataview fence at the cursor",
        "query list table dql",
        None,
        glyph::Table,
        CmdInsertDataviewQuery
    ),
    command!(
        "insert-tasks-query",
        "Insert Tasks query",
        "Editor",
        "Insert a ```tasks fence at the cursor",
        "query todo checklist",
        None,
        glyph::ListTodo,
        CmdInsertTasksQuery
    ),
    command!(
        "insert-chart-block",
        "Insert chart block",
        "Editor",
        "Insert a ```chart YAML fence (bar, line, pie, doughnut, scatter)",
        "chart graph bar line pie scatter data",
        None,
        glyph::ChartColumn,
        CmdInsertChart
    ),
    command!(
        "show-word-count",
        "Show word count",
        "Editor",
        "Words, characters, reading time, goal and selection stats",
        "count goal reading time selection statistics",
        None,
        glyph::Type,
        CmdShowWordCount
    ),
    command!(
        "create-note-from-template",
        "Create new note from template",
        "Templates",
        "Create a note from a template, answering its prompts",
        "new dynamic templater tp prompt",
        None,
        glyph::FilePlus,
        CmdCreateNoteFromTemplate
    ),
    command!(
        "show-calendar",
        "Show calendar",
        "View",
        "Show the calendar panel",
        "daily periodic month",
        None,
        glyph::CalendarDays,
        CmdShowCalendar
    ),
    command!(
        "weekly-note",
        "Open weekly note",
        "Periodic",
        "Open (or create) this week's note",
        "journal calendar period",
        None,
        glyph::CalendarDays,
        CmdWeeklyNote
    ),
    command!(
        "monthly-note",
        "Open monthly note",
        "Periodic",
        "Open (or create) this month's note",
        "journal calendar period",
        None,
        glyph::CalendarDays,
        CmdMonthlyNote
    ),
    command!(
        "quarterly-note",
        "Open quarterly note",
        "Periodic",
        "Open (or create) this quarter's note",
        "journal calendar period",
        None,
        glyph::CalendarDays,
        CmdQuarterlyNote
    ),
    command!(
        "yearly-note",
        "Open yearly note",
        "Periodic",
        "Open (or create) this year's note",
        "journal calendar period",
        None,
        glyph::CalendarDays,
        CmdYearlyNote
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
        "toggle-terminal",
        "Toggle terminal",
        "View",
        "Show or hide the integrated terminal panel",
        "shell console pty",
        Some("primary-`"),
        glyph::SquareTerminal,
        CmdToggleTerminal
    ),
    command!(
        "new-terminal",
        "New terminal",
        "View",
        "Open a new shell tab in the terminal panel",
        "shell console pty tab",
        None,
        glyph::SquareTerminal,
        CmdNewTerminal
    ),
    command!(
        "new-tab",
        "New tab",
        "File",
        "Open a new tab with an untitled note",
        "untitled create",
        Some("primary-t"),
        glyph::Plus,
        CmdNewTab
    ),
    command!(
        "reopen-closed-tab",
        "Reopen closed tab",
        "File",
        "Reopen the most recently closed tab",
        "restore undo close",
        Some("primary-shift-t"),
        glyph::RotateCcw,
        CmdReopenClosedTab
    ),
    command!(
        "set-icon",
        "Set icon for active note",
        "File",
        "Give the active note a custom explorer icon and colour",
        "iconize glyph color colour",
        None,
        glyph::Sparkles,
        CmdSetIcon
    ),
    command!(
        "lint-current-file",
        "Lint current file",
        "Editor",
        "Apply the enabled Linter rules to the active note",
        "linter format fix style",
        None,
        glyph::Sparkles,
        CmdLintCurrentFile
    ),
    command!(
        "lint-vault",
        "Lint whole vault",
        "Editor",
        "Apply the enabled Linter rules to every note in the vault",
        "linter format fix style all",
        None,
        glyph::Sparkles,
        CmdLintVault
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
    // Formatting (Wave 11 toolbar). No default chords: the editor
    // already owns Ctrl/Cmd+B/I/E/… in its own context, and a global
    // binding would steal those keys from text fields. Bind them in
    // Settings → Hotkeys if wanted; the toolbar shows the editor chord.
    command!(
        "toggle-bold",
        "Toggle bold",
        "Editor",
        "Bold the selection (or the next typed text)",
        "format strong b",
        None,
        glyph::Bold,
        CmdToggleBold
    ),
    command!(
        "toggle-italic",
        "Toggle italic",
        "Editor",
        "Italicise the selection (or the next typed text)",
        "format emphasis i",
        None,
        glyph::Italic,
        CmdToggleItalic
    ),
    command!(
        "toggle-strikethrough",
        "Toggle strikethrough",
        "Editor",
        "Strike through the selection",
        "format strike delete",
        None,
        glyph::Strikethrough,
        CmdToggleStrikethrough
    ),
    command!(
        "toggle-highlight",
        "Toggle highlight",
        "Editor",
        "Highlight the selection with ==marks==",
        "format mark == yellow",
        None,
        glyph::Highlighter,
        CmdToggleHighlight
    ),
    command!(
        "toggle-inline-code",
        "Toggle inline code",
        "Editor",
        "Code-format the selection; a multi-line selection becomes a fence",
        "format code fence monospace",
        None,
        glyph::Code,
        CmdToggleInlineCode
    ),
    command!(
        "toggle-underline",
        "Toggle underline",
        "Editor",
        "Underline the selection",
        "format u",
        None,
        glyph::Underline,
        CmdToggleUnderline
    ),
    command!(
        "heading-1",
        "Heading 1",
        "Editor",
        "Turn the current block into a heading 1 (again for plain text)",
        "format h1 title block",
        None,
        glyph::Heading1,
        CmdHeading1
    ),
    command!(
        "heading-2",
        "Heading 2",
        "Editor",
        "Turn the current block into a heading 2 (again for plain text)",
        "format h2 block",
        None,
        glyph::Heading2,
        CmdHeading2
    ),
    command!(
        "heading-3",
        "Heading 3",
        "Editor",
        "Turn the current block into a heading 3 (again for plain text)",
        "format h3 block",
        None,
        glyph::Heading3,
        CmdHeading3
    ),
    command!(
        "toggle-bullet-list",
        "Toggle bullet list",
        "Editor",
        "Turn the current block into a bullet (again for plain text)",
        "format list unordered block",
        None,
        glyph::List,
        CmdToggleBulletList
    ),
    command!(
        "toggle-numbered-list",
        "Toggle numbered list",
        "Editor",
        "Turn the current block into a numbered item (again for plain text)",
        "format list ordered block",
        None,
        glyph::ListOrdered,
        CmdToggleNumberedList
    ),
    command!(
        "toggle-task-list",
        "Toggle task list",
        "Editor",
        "Turn the current block into a checkbox task (again for plain text)",
        "format list checkbox todo block",
        None,
        glyph::ListChecks,
        CmdToggleTaskList
    ),
    command!(
        "toggle-blockquote",
        "Toggle blockquote",
        "Editor",
        "Quote or unquote the current block",
        "format quote callout block",
        None,
        glyph::Quote,
        CmdToggleBlockquote
    ),
    command!(
        "toggle-formatting-toolbar",
        "Toggle formatting toolbar",
        "View",
        "Show or hide the formatting toolbar above the editor",
        "format bar editing toolbar",
        None,
        glyph::Pilcrow,
        CmdToggleFormattingToolbar
    ),
    command!(
        "create-note-to-right",
        "Create note to the right",
        "File",
        "Create a new note in a split to the right",
        "new split pane",
        // Unbound: primary-shift-n is Obsidian's create-note-in-new-tab
        // (keys audit); cmd worker had claimed it for this command.
        None,
        glyph::PanelRight,
        CmdCreateNoteToRight
    ),
    command!(
        "close-tab-group",
        "Close this tab group",
        "Navigate",
        "Close every tab in the active tab's group (pinned tabs stay)",
        "tabs group close",
        None,
        glyph::Group,
        CmdCloseTabGroup
    ),
    command!(
        "close-window",
        "Close window",
        "App",
        "Close this window (unsaved notes are guarded)",
        "quit exit",
        Some("primary-shift-w"),
        glyph::X,
        CmdCloseWindow
    ),
    command!(
        "copy-path-app-url",
        "Copy path as app URL",
        "File",
        "Copy a mindvault:// link to the active note",
        "clipboard uri link share",
        None,
        glyph::Link2,
        CmdCopyPathAppUrl
    ),
    command!(
        "copy-path-vault",
        "Copy path from vault folder",
        "File",
        "Copy the active note's vault-relative path",
        "clipboard relative",
        None,
        glyph::Copy,
        CmdCopyPathVault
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

/// The palette overlay's state: the query field and which filtered row
/// is active. The query lives in a Bezel `TextField`; filtering is the
/// fuzzy scorer below, applied in [`render_palette`] and on confirm, so
/// the rows the reader sees are the rows Enter can pick.
pub(crate) struct PaletteState {
    pub(crate) query: Entity<TextField>,
    pub(crate) active: usize,
}

impl PaletteState {
    pub(crate) fn new(cx: &mut Context<NotesApp>) -> Self {
        Self {
            query: cx.new(|cx| {
                TextField::new(cx)
                    .with_placeholder("Select a command…")
                    .with_key_context(PALETTE_CONTEXT)
            }),
            active: 0,
        }
    }
}

/// Commands matching `query` for the palette, best first: everything the
/// fuzzy filter accepts except the palette itself.
pub(crate) fn palette_filter(query: &str) -> Vec<&'static Command> {
    filter_commands(query)
        .into_iter()
        .filter(|command| command.id != "open-command-palette")
        .collect()
}

/// One palette row: a built-in command or a loaded plugin's command
/// (see `plugins.rs`). Plugin rows carry the plugin's name as their
/// category, Obsidian-style, and dispatch through `run_command` with
/// their `plugin:<plugin>:<command>` id like any other command.
pub(crate) struct PaletteRow {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) category: String,
    pub(crate) icon: &'static [u8],
    /// Built-ins only; plugin commands have no chord in v1.
    pub(crate) builtin: Option<&'static Command>,
    /// Pinned to the palette (Commander): leads the empty-query
    /// list and is boosted while searching.
    pub(crate) pinned: bool,
}

impl PaletteRow {
    /// Obsidian's `Category: Title` row name (Wave 14; Wave 11
    /// kept a separate category column). Plugin rows already
    /// carry `Plugin: Title` as their title, so they are not
    /// prefixed twice; an empty category stays bare.
    pub(crate) fn display_title(&self) -> String {
        category_title(&self.category, &self.title)
    }
}

/// `Category: Title`, unless the title already starts with that
/// exact prefix (plugin commands) or there is no category.
pub(crate) fn category_title(category: &str, title: &str) -> String {
    if category.is_empty() || title.starts_with(&format!("{category}: ")) {
        title.to_string()
    } else {
        format!("{category}: {title}")
    }
}

/// Palette rows for `query`: built-ins (minus the palette itself),
/// macros, and loaded plugin commands, one fuzzy ranking over all.
/// An empty query is reference #22's list with reference #14's
/// pins on top: pinned commands in pin order, then everything
/// else alphabetical by title. While searching, pinned rows get a
/// score boost so a pinned command wins its own name.
pub(crate) fn palette_rows(app: &NotesApp, query: &str) -> Vec<PaletteRow> {
    let commander = app.commander();
    let mut rows: Vec<(i32, PaletteRow)> = Vec::new();
    for command in palette_filter(query)
        .into_iter()
        .filter(|command| app.disabled_core_plugin_for(command.id).is_none())
    {
        let pinned = commander.is_pinned(PinSurface::Palette, command.id);
        let score = fuzzy_score(query, command).unwrap_or(0) + if pinned { 30 } else { 0 };
        rows.push((
            score,
            PaletteRow {
                id: command.id.to_string(),
                title: command.title.to_string(),
                category: command.category.to_string(),
                icon: command.icon,
                builtin: Some(command),
                pinned,
            },
        ));
    }
    for held in &commander.macros {
        let title = held.name.clone();
        if let Some(score) = fuzzy_score_parts(query, &title, "Macro", "macro run steps") {
            rows.push((
                score,
                PaletteRow {
                    id: held.id(),
                    title,
                    category: "Macro".to_string(),
                    icon: glyph::Play,
                    builtin: None,
                    pinned: false,
                },
            ));
        }
    }
    for command in app.plugin_commands() {
        let title = format!("{}: {}", command.plugin_name, command.title);
        if let Some(score) = fuzzy_score_parts(query, &title, &command.plugin_name, "plugin") {
            rows.push((
                score,
                PaletteRow {
                    id: command.full_id(),
                    title,
                    category: command.plugin_name.clone(),
                    icon: glyph::Sparkles,
                    builtin: None,
                    pinned: false,
                },
            ));
        }
    }
    if query.trim().is_empty() {
        let pin_order = |row: &PaletteRow| {
            commander
                .palette
                .iter()
                .position(|pinned| pinned == &row.id)
                .unwrap_or(usize::MAX)
        };
        rows.sort_by(|a, b| {
            pin_order(&a.1).cmp(&pin_order(&b.1)).then_with(|| {
                a.1.display_title()
                    .to_lowercase()
                    .cmp(&b.1.display_title().to_lowercase())
            })
        });
    } else {
        rows.sort_by(|a, b| {
            b.0.cmp(&a.0).then_with(|| {
                a.1.display_title()
                    .to_lowercase()
                    .cmp(&b.1.display_title().to_lowercase())
            })
        });
    }
    rows.into_iter().map(|(_, row)| row).collect()
}

impl NotesApp {
    /// Move the palette's active row, wrapping at both ends.
    pub(crate) fn palette_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self.palette.query.read(cx).content().to_string();
        let len = palette_rows(self, &query).len();
        if len == 0 {
            return;
        }
        self.palette.active =
            (self.palette.active as isize + delta).rem_euclid(len as isize) as usize;
        cx.notify();
    }

    /// Jump the palette's active row (PageUp/PageDown/Home/End),
    /// clamped rather than wrapping: paging past the end should land
    /// on the last command, not cycle to the first.
    pub(crate) fn palette_jump(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self.palette.query.read(cx).content().to_string();
        let len = palette_rows(self, &query).len();
        if len == 0 {
            return;
        }
        let at = if delta == isize::MAX {
            len - 1
        } else if delta == isize::MIN {
            0
        } else {
            (self.palette.active as isize + delta).clamp(0, len as isize - 1) as usize
        };
        self.palette.active = at;
        cx.notify();
    }

    pub(crate) fn palette_hover(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.palette.active != index {
            self.palette.active = index;
            cx.notify();
        }
    }

    /// Run the palette's active command and close the overlay.
    pub(crate) fn palette_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.palette.query.read(cx).content().to_string();
        let rows = palette_rows(self, &query);
        if let Some(row) = rows.get(self.palette.active.min(rows.len().saturating_sub(1))) {
            let id = row.id.clone();
            self.close_palette(cx);
            self.run_command(&id, window, cx);
        }
    }

    /// Run one palette row by id (the mouse path).
    pub(crate) fn palette_run(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_palette(cx);
        self.run_command(id, window, cx);
    }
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
        "`" => "`".to_string(),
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

/// Every command sharing its effective chord with another,
/// mapped to the other commands' titles. Empty when the
/// keymap is clean (the registry defaults are unique; only
/// user overrides can collide).
pub(crate) fn hotkey_conflicts(
    overrides: &Overrides,
) -> std::collections::BTreeMap<&'static str, Vec<&'static str>> {
    let mut by_chord: std::collections::BTreeMap<String, Vec<&'static Command>> =
        std::collections::BTreeMap::new();
    for command in COMMANDS {
        if let Some(chord) = effective_chord(command, overrides) {
            by_chord.entry(chord.canonical()).or_default().push(command);
        }
    }
    let mut out = std::collections::BTreeMap::new();
    for group in by_chord.values() {
        if group.len() > 1 {
            for command in group {
                out.insert(
                    command.id,
                    group
                        .iter()
                        .filter(|other| other.id != command.id)
                        .map(|other| other.title)
                        .collect(),
                );
            }
        }
    }
    out
}

/// Whether a command passes the Hotkeys filter chip + text.
pub(crate) fn hotkey_matches(
    command: &Command,
    overrides: &Overrides,
    filter: HotkeyFilter,
    query: &str,
    conflicts: &std::collections::BTreeMap<&str, Vec<&str>>,
) -> bool {
    let chord = effective_chord(command, overrides);
    let chip_ok = match filter {
        HotkeyFilter::All => true,
        HotkeyFilter::Conflicts => conflicts.contains_key(command.id),
        HotkeyFilter::Assigned => chord.is_some(),
        HotkeyFilter::AssignedByMe => overrides.contains_key(command.id) && chord.is_some(),
        HotkeyFilter::Unassigned => chord.is_none(),
    };
    if !chip_ok {
        return false;
    }
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let chord_text = chord.map(|chord| chord.display()).unwrap_or_default();
    format!(
        "{} {} {} {}",
        command.title, command.description, command.category, chord_text
    )
    .to_lowercase()
    .contains(&query)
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
/// capped at [`MAX_PINNED`]. (Legacy entry point; Commander cleans
/// every surface through [`clean_pins`].)
pub(crate) fn clean_pinned(pinned: &[String]) -> Vec<String> {
    clean_pins(pinned, MAX_PINNED)
}

/// Which spelling of a file's path "Copy path" copies
/// (reference #18's submenu).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyPath {
    /// `mindvault://open?vault=…&file=…` — shareable app link.
    /// (The URI handler itself is Wave 12; the spelling is fixed
    /// here so links copied today keep working.)
    AppUrl,
    /// Vault-relative, forward slashes: `Projects/Roadmap.md`.
    Vault,
    /// Absolute, from the system root.
    System,
}

impl CopyPath {
    pub(crate) fn label(self) -> &'static str {
        match self {
            CopyPath::AppUrl => "as MindVault URL",
            CopyPath::Vault => "from vault folder",
            CopyPath::System => "from system root",
        }
    }
}

/// The text one copy-path variant puts on the clipboard, or
/// `None` when that spelling does not exist for this file (a
/// vault-relative path or app URL for a file outside the vault).
pub(crate) fn copy_path_text(
    kind: CopyPath,
    vault_name: &str,
    vault: Option<&std::path::Path>,
    path: &std::path::Path,
) -> Option<String> {
    match kind {
        CopyPath::System => Some(path.display().to_string()),
        CopyPath::Vault | CopyPath::AppUrl => {
            let relative = path.strip_prefix(vault?).ok()?;
            if relative.as_os_str().is_empty() {
                return None;
            }
            let relative = relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            match kind {
                CopyPath::Vault => Some(relative),
                CopyPath::AppUrl => Some(format!(
                    "mindvault://open?vault={}&file={}",
                    percent_encode(vault_name),
                    relative
                        .split('/')
                        .map(percent_encode)
                        .collect::<Vec<_>>()
                        .join("/")
                )),
                CopyPath::System => Some(path.display().to_string()),
            }
        }
    }
}

/// RFC 3986 unreserved characters pass; everything else is
/// percent-encoded UTF-8.
fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The accelerator a menu row should print for a command: its
/// effective chord (rebinding moves the hint), or nothing when
/// unbound — a menu never documents a chord that would not fire.
pub(crate) fn menu_keystroke(
    item: ui::menu::Item,
    command_id: &str,
    overrides: &Overrides,
) -> ui::menu::Item {
    match command(command_id).and_then(|held| effective_chord(held, overrides)) {
        Some(chord) => item.with_keystroke(chord.display()),
        None => item,
    }
}

// ---- binding ----------------------------------------------------------------

/// Bind every command's effective chord, plus the palette's navigation
/// keys. Called once from `NotesApp::init` with the persisted overrides.
/// Native menu bar (macOS). Without this the app had no menu bar at
/// all on macOS — no Settings/Quit discoverability, and AppKit's
/// default menu is empty for a GPUI app. Items dispatch the same
/// command actions the palette/chords use, so behaviour cannot
/// drift. Linux/Windows keep the in-app chrome only (no native
/// menu bar is expected there for this app shape).
// Compiled on every platform (only *called* on macOS) so Linux CI
// type-checks it; a cfg'd-out body would rot until a macOS run.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn install_menus(cx: &mut App) {
    use gpui::{Menu, MenuItem};
    cx.set_menus([
        Menu::new("MindVault").items([
            MenuItem::action("Settings…", CmdOpenSettings),
            MenuItem::separator(),
            MenuItem::action("Close Window", CmdCloseWindow),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Note", CmdNewNote),
            MenuItem::action("Open Vault…", CmdOpenVault),
            MenuItem::separator(),
            MenuItem::action("Save", CmdSaveNote),
            MenuItem::action("Export…", CmdExportDialog),
            MenuItem::action("Print…", CmdPrintNote),
        ]),
        Menu::new("View").items([
            MenuItem::action("Command Palette", CmdOpenPalette),
            MenuItem::action("Quick Switcher", CmdQuickSwitcher),
            MenuItem::separator(),
            MenuItem::action("Toggle Left Sidebar", CmdToggleLeftSidebar),
            MenuItem::action("Toggle Right Sidebar", CmdToggleRightSidebar),
        ]),
        Menu::new("Window").items([MenuItem::action("Close Window", CmdCloseWindow)]),
    ]);
}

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
            // Zoom in answers to the literal `+` too, the way the
            // editor's own chords do: on most layouts `+` is
            // Shift+=, and Ctrl/Cmd+plus is the chord people reach
            // for. Only while zoom-in keeps its default chord, so a
            // rebind still means what Settings → Hotkeys says.
            if command.id == "zoom-in" && Some(&chord) == default_chord(command).as_ref() {
                let primary = if cfg!(target_os = "macos") {
                    "cmd"
                } else {
                    "ctrl"
                };
                for alias in [format!("{primary}-+"), format!("{primary}-shift-=")] {
                    if let Ok(binding) =
                        KeyBinding::load(&alias, (command.action)(), None, false, None, cx)
                    {
                        bindings.push(binding);
                    }
                }
            }
        }
    }
    // Obsidian on macOS replaces with Cmd+Option+F (Cmd+H hides the
    // app there). The registry chord stays primary-h so the Hotkeys
    // list and a saved override mean the same on every platform; the
    // alias only exists while replace keeps its default, like zoom's.
    #[cfg(target_os = "macos")]
    if let Some(command) = command("replace-in-note")
        && effective_chord(command, overrides) == default_chord(command)
        && let Ok(binding) =
            KeyBinding::load("cmd-alt-f", (command.action)(), None, false, None, cx)
    {
        bindings.push(binding);
    }
    cx.bind_keys(bindings);
    // Belt-and-braces: the three navigation chords users reach for
    // first must fire even if a context binding or a stale override
    // shadowed the registry binding (Ctrl+O reported dead in
    // v0.1.1). Only while they keep their default chord, so a
    // rebind in Settings still means what it says.
    for id in ["quick-switcher", "show-search", "find-in-note"] {
        if let Some(command) = command(id)
            && effective_chord(command, overrides) == default_chord(command)
            && let Some(chord) = default_chord(command)
            && let Ok(binding) = KeyBinding::load(
                &chord.gpui_chord(),
                (command.action)(),
                None,
                false,
                None,
                cx,
            )
        {
            cx.bind_keys([binding]);
        }
    }
    // The palette's navigation keys, scoped to its query field. The
    // emacs pair (ctrl-n/ctrl-p) matches what Bezel's palette bound;
    // inside the palette ctrl-p steps instead of reopening it.
    let ctx = Some(PALETTE_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", PaletteNext, ctx),
        KeyBinding::new("up", PalettePrevious, ctx),
        KeyBinding::new("enter", PaletteConfirm, ctx),
        KeyBinding::new("escape", PaletteDismiss, ctx),
        KeyBinding::new("ctrl-n", PaletteNext, ctx),
        KeyBinding::new("ctrl-p", PalettePrevious, ctx),
        KeyBinding::new("pagedown", PalettePageNext, ctx),
        KeyBinding::new("pageup", PalettePagePrevious, ctx),
        KeyBinding::new("home", PaletteFirst, ctx),
        KeyBinding::new("end", PaletteLast, ctx),
        // Tab stays in the palette (steps the list) instead of walking
        // focus out from under the modal.
        KeyBinding::new("tab", PaletteNext, ctx),
        KeyBinding::new("shift-tab", PalettePrevious, ctx),
    ]);
    #[cfg(target_os = "macos")]
    install_menus(cx);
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
    let root = on!(root, CmdTogglePinTab, "toggle-pin-tab");
    let root = on!(root, CmdToggleStackedTabs, "toggle-stacked-tabs");
    let root = on!(root, CmdCloseOtherTabs, "close-other-tabs");
    let root = on!(root, CmdCloseTabsToRight, "close-tabs-to-right");
    let root = on!(root, CmdAddTabToNewGroup, "add-tab-to-new-group");
    let root = on!(root, CmdRemoveTabFromGroup, "remove-tab-from-group");
    let root = on!(root, CmdEditTabGroup, "edit-tab-group");
    let root = on!(
        root,
        CmdToggleTabGroupCollapsed,
        "toggle-tab-group-collapsed"
    );
    let root = on!(root, CmdNextTab, "next-tab");
    let root = on!(root, CmdPreviousTab, "previous-tab");
    let root = on!(root, CmdDuplicateNote, "duplicate-note");
    let root = on!(root, CmdRenameNote, "rename-note");
    let root = on!(root, CmdRenameFolder, "rename-folder");
    let root = on!(root, CmdDeleteNote, "delete-note");
    let root = on!(root, CmdToggleBookmark, "toggle-bookmark");
    let root = on!(root, CmdBookmarkHeading, "bookmark-heading");
    let root = on!(root, CmdBookmarkBlock, "bookmark-block");
    let root = on!(root, CmdBookmarkSearch, "bookmark-search");
    let root = on!(root, CmdBookmarkFolder, "bookmark-folder");
    let root = on!(root, CmdBookmarkAllTabs, "bookmark-all-tabs");
    let root = on!(root, CmdNewBookmarkGroup, "new-bookmark-group");
    let root = on!(root, CmdCopyNotePath, "copy-note-path");
    let root = on!(root, CmdRevealNote, "reveal-note");
    let root = on!(root, CmdOpenNoteDefaultApp, "open-note-default-app");
    let root = on!(root, CmdMergeNote, "merge-note");
    let root = on!(root, CmdExportPdf, "export-pdf");
    let root = on!(root, CmdExportPdfBatch, "export-pdf-batch");
    let root = on!(root, CmdPrintNote, "print-note");
    let root = on!(root, CmdExportDialog, "export-dialog");
    let root = on!(root, CmdExportHtml, "export-html");
    let root = on!(root, CmdExportSite, "export-site");
    let root = on!(root, CmdExportWebApp, "export-web-app");
    let root = on!(root, CmdPublishSite, "publish-site");
    let root = on!(root, CmdExportDocx, "export-docx");
    let root = on!(root, CmdExportOdt, "export-odt");
    let root = on!(root, CmdExportText, "export-text");
    let root = on!(root, CmdCopyAsHtml, "copy-as-html");
    let root = on!(root, CmdCopyAsPlain, "copy-as-plain-text");
    let root = on!(root, CmdVersionHistory, "version-history");
    let root = on!(root, CmdFileRecovery, "file-recovery");
    let root = on!(root, CmdOpenVault, "open-vault");
    let root = on!(root, CmdSwitchVault, "switch-vault");
    let root = on!(root, CmdQuickSwitcher, "quick-switcher");
    let root = on!(root, CmdShowFiles, "show-files");
    let root = on!(root, CmdToggleNavigator, "toggle-navigator-explorer");
    let root = on!(root, CmdShowSearch, "show-search");
    let root = on!(root, CmdShowBookmarks, "show-bookmarks");
    let root = on!(root, CmdShowTags, "show-tags");
    let root = on!(root, CmdShowOutline, "show-outline");
    let root = on!(root, CmdShowBacklinks, "show-backlinks");
    let root = on!(root, CmdShowLinks, "show-links");
    let root = on!(
        root,
        CmdToggleBacklinksInDocument,
        "toggle-backlinks-in-document"
    );
    let root = on!(root, CmdShowRelatedNotes, "show-related-notes");
    let root = on!(root, CmdShowLinkSuggestions, "show-link-suggestions");
    let root = on!(root, CmdScanOcr, "scan-attachments-ocr");
    let root = on!(root, CmdShowDuplicates, "show-duplicates");
    let root = on!(root, CmdShowProperties, "show-properties");
    let root = on!(root, CmdShowTasks, "show-tasks");
    let root = on!(root, CmdShowReports, "show-reports");
    let root = on!(root, CmdShowAiPanel, "show-ai-panel");
    let root = on!(root, CmdSemanticSearch, "semantic-search");
    let root = on!(root, CmdAiChat, "ai-chat");
    let root = on!(root, CmdSuggestTags, "suggest-tags");
    let root = on!(root, CmdShowVaultStats, "show-vault-statistics");
    let root = on!(root, CmdOpenFlashcards, "open-flashcards");
    let root = on!(root, CmdExportFlashcardsAnki, "export-flashcards-anki");
    let root = on!(root, CmdOpenStudyMode, "open-study-mode");
    let root = on!(root, CmdCheckTaskReminders, "check-task-reminders");
    let root = on!(root, CmdTogglePomodoro, "toggle-pomodoro");
    let root = on!(root, CmdRandomNote, "random-note");
    let root = on!(root, CmdRandomNoteFromSearch, "random-note-from-search");
    let root = on!(root, CmdRenameTag, "rename-tag");
    let root = on!(root, CmdExtractSelection, "extract-selection-to-note");
    let root = on!(root, CmdSplitNote, "split-note-by-headings");
    let root = on!(root, CmdStartPresentation, "start-presentation");
    let root = on!(root, CmdExportSlidesHtml, "export-slides-html");
    let root = on!(root, CmdExportSlidesPdf, "export-slides-pdf");
    let root = on!(root, CmdOpenMindMap, "open-mind-map");
    let root = on!(root, CmdInsertChart, "insert-chart-block");
    let root = on!(root, CmdMediaZoomIn, "image-zoom-in");
    let root = on!(root, CmdMediaZoomOut, "image-zoom-out");
    let root = on!(root, CmdMediaZoomFit, "image-zoom-fit");
    let root = on!(root, CmdMediaZoomActual, "image-zoom-actual");
    let root = on!(root, CmdMediaNext, "media-next-in-folder");
    let root = on!(root, CmdMediaPrevious, "media-previous-in-folder");
    let root = on!(root, CmdMediaCopyPath, "media-copy-path");
    let root = on!(root, CmdMediaPlayPause, "media-play-pause");
    let root = on!(root, CmdRecordAudio, "record-audio");
    let root = on!(root, CmdSaveLink, "save-link");
    let root = on!(root, CmdOpenLinkBucket, "open-link-bucket");
    let root = on!(root, CmdGlobalCapture, "global-capture");
    let root = on!(root, CmdInboxTriage, "inbox-triage");
    let root = on!(root, CmdVoiceToText, "voice-to-text");
    let root = on!(root, CmdBackupNow, "backup-now");
    let root = on!(root, CmdBackupHealth, "backup-health");
    let root = on!(root, CmdGraphGlobal, "graph-global");
    let root = on!(root, CmdGraphLocal, "graph-local");
    let root = on!(root, CmdGraphControls, "graph-controls");
    let root = on!(root, CmdGraphAnimate, "graph-animate");
    let root = on!(root, CmdGraphFit, "graph-fit");
    let root = on!(root, CmdNewCanvas, "new-canvas");
    let root = on!(root, CmdOpenCanvas, "open-canvas");
    let root = on!(root, CmdNewDrawing, "new-drawing");
    let root = on!(root, CmdOpenDrawing, "open-drawing");
    let root = on!(root, CmdExportDrawingSvg, "export-drawing-svg");
    let root = on!(root, CmdExportDrawingPng, "export-drawing-png");
    let root = on!(root, CmdNewBase, "new-base");
    let root = on!(root, CmdOpenBase, "open-base");
    let root = on!(root, CmdNewTodoBoard, "new-todo-board");
    let root = on!(root, CmdOpenTodoBoard, "open-todo-board");
    let root = on!(root, CmdNewKanbanBoard, "new-kanban-board");
    let root = on!(root, CmdToggleKanbanBoard, "toggle-kanban-board");
    let root = on!(root, CmdToggleLeftSidebar, "toggle-left-sidebar");
    let root = on!(root, CmdToggleRightSidebar, "toggle-right-sidebar");
    let root = on!(root, CmdToggleReading, "toggle-reading-view");
    let root = on!(root, CmdReadingView, "reading-view");
    let root = on!(root, CmdBlockEditor, "block-editor");
    let root = on!(root, CmdLivePreview, "live-preview");
    let root = on!(root, CmdSourceMode, "source-mode");
    let root = on!(root, CmdToggleSource, "toggle-source-mode");
    let root = on!(root, CmdZoomIn, "zoom-in");
    let root = on!(root, CmdZoomOut, "zoom-out");
    let root = on!(root, CmdZoomReset, "zoom-reset");
    let root = on!(root, CmdToggleReadableLength, "toggle-readable-line-length");
    let root = on!(root, CmdToggleEditorAlignment, "toggle-editor-alignment");
    let root = on!(root, CmdToggleFocusMode, "toggle-focus-mode");
    let root = on!(root, CmdToggleLineNumbers, "toggle-line-numbers");
    let root = on!(root, CmdToggleVimMode, "toggle-vim-mode");
    let root = on!(root, CmdToggleSpellcheck, "toggle-spellcheck");
    let root = on!(root, CmdGoBack, "go-back");
    let root = on!(root, CmdGoForward, "go-forward");
    let root = on!(root, CmdOpenSettings, "open-settings");
    let root = on!(root, CmdOpenHotkeys, "open-hotkeys");
    let root = on!(root, CmdOpenHelp, "open-help");
    let root = on!(root, CmdOpenMcpLog, "open-mcp-log");
    let root = on!(root, CmdCheckForUpdates, "check-for-updates");
    let root = on!(root, CmdToggleAutosave, "toggle-autosave");
    let root = on!(root, CmdToggleGit, "toggle-git-integration");
    let root = on!(root, CmdShowGitPanel, "show-git-panel");
    let root = on!(root, CmdGitCommit, "git-commit");
    let root = on!(root, CmdGitPull, "git-pull");
    let root = on!(root, CmdGitPush, "git-push");
    let root = on!(root, CmdGitTimeMachine, "git-time-machine");
    let root = on!(root, CmdGitBlame, "git-blame");
    let root = on!(root, CmdGitStash, "git-stash");
    let root = on!(root, CmdOpenSync, "open-sync");
    let root = on!(root, CmdGitSyncNow, "git-sync-now");
    let root = on!(root, CmdRemoteSyncNow, "remote-sync-now");
    let root = on!(root, CmdFindInNote, "find-in-note");
    let root = on!(root, CmdReplaceInNote, "replace-in-note");
    let root = on!(root, CmdFindNext, "find-next");
    let root = on!(root, CmdFindPrevious, "find-previous");
    let root = on!(root, CmdReplaceInVault, "replace-in-vault");
    let root = on!(root, CmdToggleFold, "toggle-fold");
    let root = on!(root, CmdFoldAll, "fold-all");
    let root = on!(root, CmdUnfoldAll, "unfold-all");
    let root = on!(root, CmdFoldMore, "fold-more");
    let root = on!(root, CmdFoldLess, "fold-less");
    let root = on!(root, CmdPastePlain, "paste-as-plain-text");
    let root = on!(root, CmdQuickCapture, "quick-capture");
    let root = on!(root, CmdNewUniqueNote, "new-unique-note");
    let root = on!(root, CmdInsertTemplate, "insert-template");
    let root = on!(root, CmdInsertMathBlock, "insert-math-block");
    let root = on!(root, CmdInsertInlineMath, "insert-inline-math");
    let root = on!(root, CmdInsertDate, "insert-date");
    let root = on!(root, CmdInsertTime, "insert-time");
    let root = on!(root, CmdInsertDatetime, "insert-datetime");
    let root = on!(root, CmdInsertEmoji, "insert-emoji");
    let root = on!(root, CmdInsertFootnote, "insert-footnote");
    let root = on!(root, CmdInsertWikilink, "insert-wikilink");
    let root = on!(root, CmdInsertEmbed, "insert-embed");
    let root = on!(root, CmdInsertMermaid, "insert-mermaid");
    let root = on!(root, CmdImportNotes, "import-notes");
    let root = on!(root, CmdOpenDiagramEditor, "open-diagram-editor");
    let root = on!(root, CmdDiagramGallery, "diagram-gallery");
    let root = on!(root, CmdExportDiagramSvg, "export-diagram-svg");
    let root = on!(root, CmdExportDiagramPng, "export-diagram-png");
    let root = on!(root, CmdInsertDataviewQuery, "insert-dataview-query");
    let root = on!(root, CmdInsertTasksQuery, "insert-tasks-query");
    let root = on!(root, CmdShowWordCount, "show-word-count");
    let root = on!(root, CmdCreateNoteFromTemplate, "create-note-from-template");
    let root = on!(root, CmdShowCalendar, "show-calendar");
    let root = on!(root, CmdWeeklyNote, "weekly-note");
    let root = on!(root, CmdMonthlyNote, "monthly-note");
    let root = on!(root, CmdQuarterlyNote, "quarterly-note");
    let root = on!(root, CmdYearlyNote, "yearly-note");
    let root = root
        .on_action(cx.listener(|this, _: &PaletteNext, _, cx| this.palette_step(1, cx)))
        .on_action(cx.listener(|this, _: &PalettePrevious, _, cx| this.palette_step(-1, cx)))
        .on_action(
            cx.listener(|this, _: &PaletteConfirm, window, cx| this.palette_confirm(window, cx)),
        )
        .on_action(cx.listener(|this, _: &PaletteDismiss, _, cx| this.close_palette(cx)))
        .on_action(cx.listener(|this, _: &PalettePageNext, _, cx| this.palette_jump(12, cx)))
        .on_action(cx.listener(|this, _: &PalettePagePrevious, _, cx| this.palette_jump(-12, cx)))
        .on_action(cx.listener(|this, _: &PaletteFirst, _, cx| this.palette_jump(isize::MIN, cx)))
        .on_action(cx.listener(|this, _: &PaletteLast, _, cx| this.palette_jump(isize::MAX, cx)));
    let root = on!(root, CmdCreateTask, "create-task");
    let root = on!(root, CmdEditTask, "edit-task");
    let root = on!(root, CmdSplitRight, "split-right");
    let root = on!(root, CmdSplitDown, "split-down");
    let root = on!(root, CmdClosePane, "close-pane");
    let root = on!(root, CmdFocusOtherPane, "focus-other-pane");
    let root = on!(root, CmdSaveWorkspace, "save-workspace-layout");
    let root = on!(root, CmdLoadWorkspace, "load-workspace-layout");
    let root = on!(root, CmdManageWorkspaces, "manage-workspaces");
    let root = on!(root, CmdToggleTerminal, "toggle-terminal");
    let root = on!(root, CmdNewTerminal, "new-terminal");
    let root = on!(root, CmdNewTab, "new-tab");
    let root = on!(root, CmdNewNoteNewTab, "new-note-new-tab");
    let root = on!(root, CmdNewWindow, "new-window");
    let root = on!(root, CmdGoToTab1, "go-to-tab-1");
    let root = on!(root, CmdGoToTab2, "go-to-tab-2");
    let root = on!(root, CmdGoToTab3, "go-to-tab-3");
    let root = on!(root, CmdGoToTab4, "go-to-tab-4");
    let root = on!(root, CmdGoToTab5, "go-to-tab-5");
    let root = on!(root, CmdGoToTab6, "go-to-tab-6");
    let root = on!(root, CmdGoToTab7, "go-to-tab-7");
    let root = on!(root, CmdGoToTab8, "go-to-tab-8");
    let root = on!(root, CmdGoToLastTab, "go-to-last-tab");
    let root = on!(root, CmdInsertLink, "insert-link");
    let root = on!(root, CmdToggleComment, "toggle-comment");
    let root = on!(root, CmdAddProperty, "add-property");
    let root = on!(root, CmdToggleCheckbox, "toggle-checkbox");
    let root = on!(root, CmdDeleteLine, "delete-line");
    let root = on!(root, CmdToggleCode, "toggle-code");
    let root = on!(root, CmdReopenClosedTab, "reopen-closed-tab");
    let root = on!(root, CmdSetIcon, "set-icon");
    let root = on!(root, CmdLintCurrentFile, "lint-current-file");
    let root = on!(root, CmdLintVault, "lint-vault");
    let root = on!(root, CmdToggleBold, "toggle-bold");
    let root = on!(root, CmdToggleItalic, "toggle-italic");
    let root = on!(root, CmdToggleStrikethrough, "toggle-strikethrough");
    let root = on!(root, CmdToggleHighlight, "toggle-highlight");
    let root = on!(root, CmdToggleInlineCode, "toggle-inline-code");
    let root = on!(root, CmdToggleUnderline, "toggle-underline");
    let root = on!(root, CmdHeading1, "heading-1");
    let root = on!(root, CmdHeading2, "heading-2");
    let root = on!(root, CmdHeading3, "heading-3");
    let root = on!(root, CmdToggleBulletList, "toggle-bullet-list");
    let root = on!(root, CmdToggleNumberedList, "toggle-numbered-list");
    let root = on!(root, CmdToggleTaskList, "toggle-task-list");
    let root = on!(root, CmdToggleBlockquote, "toggle-blockquote");
    let root = on!(
        root,
        CmdToggleFormattingToolbar,
        "toggle-formatting-toolbar"
    );
    let root = on!(root, CmdCreateNoteToRight, "create-note-to-right");
    let root = on!(root, CmdCloseTabGroup, "close-tab-group");
    let root = on!(root, CmdCloseWindow, "close-window");
    let root = on!(root, CmdCopyPathAppUrl, "copy-path-app-url");
    let root = on!(root, CmdCopyPathVault, "copy-path-vault");
    on!(root, CmdToggleStats, "toggle-performance-overlay")
}

// ---- fuzzy filter -------------------------------------------------------------

/// Score `query` against a command, or `None` when it does not match.
/// Subsequence matching over title + category + keywords, rewarding
/// substring, word-start, and consecutive hits so the obvious command
/// floats to the top.
pub(crate) fn fuzzy_score(query: &str, command: &Command) -> Option<i32> {
    fuzzy_score_parts(query, command.title, command.category, command.keywords)
}

/// [`fuzzy_score`] over loose parts, for plugin commands.
pub(crate) fn fuzzy_score_parts(
    query: &str,
    title: &str,
    category: &str,
    keywords: &str,
) -> Option<i32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let title = title.to_lowercase();
    let haystack = format!("{} {} {}", title, category.to_lowercase(), keywords);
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

/// The command palette overlay: query field over fuzzy-filtered command
/// rows (icon, `Category: Title`, chord), on the Settings/Help scrim.
/// Twelve rows show; the window follows the active row. Filtering is
/// [`palette_filter`], so a subsequence query ("cmdpal", "wkly") finds
/// its command the way Obsidian's palette does.
pub(crate) fn render_palette(
    app: &NotesApp,
    theme: &Theme,
    window: &gpui::Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let query = app.palette.query.read(cx).content().to_string();
    let rows = palette_rows(app, &query);
    let active = if rows.is_empty() {
        0
    } else {
        app.palette.active.min(rows.len() - 1)
    };
    let visible = crate::layout::palette_visible_rows(f32::from(window.viewport_size().height));
    let start = active
        .saturating_sub(visible - 1)
        .min(rows.len().saturating_sub(visible));
    let overrides = app.hotkey_overrides();

    let mut list = stack::column().gap(px(theme::layout::space_2()));
    if rows.is_empty() {
        list = list.child(
            gpui::div()
                .px(px(theme::layout::space_10()))
                .py(px(theme::layout::space_8()))
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(theme.text_muted)
                .child(format!("No commands match “{query}” — try fewer letters")),
        );
    }
    for (offset, row) in rows.iter().skip(start).take(visible).enumerate() {
        let index = start + offset;
        let is_active = index == active;
        let id = row.id.clone();
        let chord = row
            .builtin
            .and_then(|command| effective_chord(command, overrides))
            .map(|chord| chord.display());
        list = list.child(
            gpui::div()
                .id(gpui::SharedString::from(format!("palette-row-{id}")))
                .flex()
                .items_center()
                .gap(px(theme::layout::space_10()))
                .px(px(theme::layout::space_10()))
                .py(px(theme::layout::space_7()))
                .rounded(px(theme::corner::radius(8.0)))
                .when(is_active, |row| row.bg(theme.element_hover))
                .cursor_pointer()
                .on_mouse_move(cx.listener(move |this, _, _, cx| this.palette_hover(index, cx)))
                .on_click(cx.listener(move |this, _, window, cx| this.palette_run(&id, window, cx)))
                .child(
                    ui::icons::icon(row.icon)
                        .size(crate::ui_tokens::icon_15())
                        .text_color(if is_active {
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
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .text_color(theme.text)
                        .child(row.display_title()),
                )
                .when(row.pinned, |row| {
                    row.child(
                        ui::icons::icon(glyph::Pin)
                            .size(crate::ui_tokens::icon_12())
                            .flex_none()
                            .text_color(theme.accent),
                    )
                })
                .when_some(chord, |row, chord| {
                    row.child(chord_chip(theme, &chord, false))
                }),
        );
    }

    // Same shell as the quick switcher (reference #22/#25): one
    // width, a close ✕ beside the field, a centred hint footer.
    let header = stack::row()
        .w_full()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .child(
            gpui::div()
                .flex_1()
                .min_w_0()
                .child(app.palette.query.clone()),
        )
        .child(
            app.tab_press(
                theme,
                "palette-close",
                gpui::div()
                    .id("palette-close")
                    .role(gpui::Role::Button)
                    .aria_label("Close command palette")
                    .flex_none()
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .rounded(px(theme::corner::radius(6.0)))
                    .cursor_pointer()
                    .tooltip(|window, cx| {
                        ui::tooltip::Tooltip::text("Close command palette (Esc)", window, cx)
                    })
                    .child(
                        ui::icons::icon(glyph::X)
                            .size(crate::ui_tokens::icon_15())
                            .text_color(theme.text_muted),
                    ),
                cx,
                |this, _window, cx| this.close_palette(cx),
            ),
        );
    let footer = if query.trim().is_empty() && !app.commander().palette.is_empty() {
        "Pinned commands first · ↑↓ navigate · PgUp/PgDn page · ↵ run · esc close".to_string()
    } else {
        format!(
            "{} commands · ↑↓ navigate · PgUp/PgDn page · ↵ run · esc close",
            rows.len()
        )
    };
    let card = gpui::div()
        .id("command-palette-card")
        .w(px(theme::layout::WIDTH_640))
        .max_w_full()
        .rounded(px(theme::corner::radius(12.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.modal_bg())
        .shadow(theme::hig::Elevation::Dialog.shadows())
        .p(px(theme::layout::space_12()))
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_10()))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(header)
        .child(list)
        .child(
            gpui::div()
                .w_full()
                .text_center()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(footer),
        );

    gpui::div()
        .id("command-palette-overlay")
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
            cx.listener(|this, _, _, cx| this.close_palette(cx)),
        )
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(card)
        .into_any_element()
}

fn chord_chip(theme: &Theme, label: &str, capturing: bool) -> AnyElement {
    gpui::div()
        .flex_none()
        .px(px(theme::layout::space_8()))
        .py(px(theme::layout::space_4()))
        .rounded(px(theme::corner::radius(6.0)))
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
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .text_color(if capturing {
            theme.on_accent
        } else {
            theme.text_muted
        })
        .child(label.to_string())
        .into_any_element()
}

// ---- hotkey filters, wrap helpers, which-key -------------------------------

/// Settings \u{2192} Hotkeys filter chips (Obsidian reference #8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HotkeyFilter {
    #[default]
    All,
    Assigned,
    AssignedByMe,
    Unassigned,
    Conflicts,
}

impl HotkeyFilter {
    pub(crate) const ALL: [Self; 5] = [
        Self::Conflicts,
        Self::All,
        Self::Assigned,
        Self::AssignedByMe,
        Self::Unassigned,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Assigned => "Assigned",
            Self::AssignedByMe => "Assigned by me",
            Self::Unassigned => "Unassigned",
            Self::Conflicts => "Conflicts",
        }
    }

    pub(crate) fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|filter| filter.id() == id)
            .unwrap_or_default()
    }

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Assigned => "assigned",
            Self::AssignedByMe => "assigned-by-me",
            Self::Unassigned => "unassigned",
            Self::Conflicts => "conflicts",
        }
    }
}

/// Commands whose effective chord is also another command's. Capture
/// refuses to create these, but a hand-edited or imported state file
/// can, and then only one of them can fire \u{2014} the Conflicts chip
/// exists to surface exactly that.
pub(crate) fn conflicting_ids(overrides: &Overrides) -> std::collections::HashSet<&'static str> {
    let mut seen: std::collections::HashMap<String, &'static str> =
        std::collections::HashMap::new();
    let mut out = std::collections::HashSet::new();
    for command in COMMANDS {
        if let Some(chord) = effective_chord(command, overrides) {
            match seen.get(&chord.canonical()) {
                Some(first) => {
                    out.insert(*first);
                    out.insert(command.id);
                }
                None => {
                    seen.insert(chord.canonical(), command.id);
                }
            }
        }
    }
    out
}

pub(crate) fn hotkey_filter_matches(
    filter: HotkeyFilter,
    command: &Command,
    overrides: &Overrides,
    conflicts: &std::collections::HashSet<&'static str>,
) -> bool {
    match filter {
        HotkeyFilter::All => true,
        HotkeyFilter::Assigned => effective_chord(command, overrides).is_some(),
        HotkeyFilter::AssignedByMe => overrides.contains_key(command.id),
        HotkeyFilter::Unassigned => effective_chord(command, overrides).is_none(),
        HotkeyFilter::Conflicts => conflicts.contains(command.id),
    }
}

pub(crate) fn visible_hotkey_commands(
    filter: HotkeyFilter,
    overrides: &Overrides,
) -> Vec<&'static Command> {
    let conflicts = conflicting_ids(overrides);
    COMMANDS
        .iter()
        .filter(|command| hotkey_filter_matches(filter, command, overrides, &conflicts))
        .collect()
}

pub(crate) fn hotkey_filter_count(filter: HotkeyFilter, overrides: &Overrides) -> usize {
    visible_hotkey_commands(filter, overrides).len()
}

/// `[selection](url)` with the url placeholder selected; an empty
/// selection puts the caret in the brackets. Returns the text to
/// splice over the selection and the byte range to select inside it.
pub(crate) fn link_wrap(selection: &str) -> (String, std::ops::Range<usize>) {
    if selection.is_empty() {
        ("[]()".to_string(), 1..1)
    } else {
        let text = format!("[{selection}](url)");
        let start = selection.len() + 3;
        (text, start..start + 3)
    }
}

/// `%%selection%%`, or the unwrap when the selection already is one.
/// An empty selection inserts the pair with the caret between.
pub(crate) fn comment_wrap(selection: &str) -> (String, std::ops::Range<usize>) {
    if selection.is_empty() {
        ("%%%%".to_string(), 2..2)
    } else if selection.len() >= 4 && selection.starts_with("%%") && selection.ends_with("%%") {
        let inner = &selection[2..selection.len() - 2];
        (inner.to_string(), 0..inner.len())
    } else {
        let text = format!("%%{selection}%%");
        (text, 2..2 + selection.len())
    }
}

/// How long the primary modifier must be held *alone* before the
/// which-key panel appears. Long enough that reaching for a chord
/// (Ctrl, then P a beat later) never flashes it.
pub(crate) const WHICHKEY_DELAY_MS: u64 = 600;

/// Hold-the-modifier which-key state machine (pure, unit-tested).
///
/// The panel is a hint for a modifier held alone, so anything that
/// proves the user is doing something else kills it for the rest of
/// that hold: pressing any key (a chord, Esc), adding another
/// modifier, or running a command moves to `Suppressed`, which only
/// a full release of the primary modifier clears. That is what
/// stops the panel sticking around after Ctrl+P, or reappearing
/// when Shift is released after Ctrl+Shift+P while Ctrl is still
/// down. Focus loss resets to `Idle` outright: on Wayland the
/// release can happen in another window and never reach us, which
/// is how the panel used to stick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum WhichKey {
    #[default]
    Idle,
    /// Primary held alone; timer armed with this generation.
    Pending(u64),
    Visible,
    /// Dismissed for the rest of this primary hold.
    Suppressed,
}

impl WhichKey {
    pub(crate) fn visible(self) -> bool {
        self == Self::Visible
    }

    /// Modifier state changed. Returns the generation to arm the
    /// show timer with, if this transition starts a fresh hold.
    pub(crate) fn modifiers(
        &mut self,
        primary_held: bool,
        primary_alone: bool,
        enabled: bool,
        generation: u64,
    ) -> Option<u64> {
        if !primary_held {
            *self = Self::Idle;
            return None;
        }
        if primary_alone {
            if *self == Self::Idle && enabled {
                *self = Self::Pending(generation);
                return Some(generation);
            }
        } else if matches!(self, Self::Pending(_) | Self::Visible) {
            // Another modifier joined: this is a chord, not a hold.
            *self = Self::Suppressed;
        }
        None
    }

    /// The show timer fired; only the still-current pending hold shows.
    pub(crate) fn timer_fired(&mut self, generation: u64) -> bool {
        if *self == Self::Pending(generation) {
            *self = Self::Visible;
            true
        } else {
            false
        }
    }

    /// Any key press, Esc, or command run: dismiss now and do not
    /// re-show until the primary modifier is fully released.
    /// Returns whether the panel was visible (caller repaints).
    pub(crate) fn dismiss(&mut self) -> bool {
        let was_visible = self.visible();
        if matches!(self, Self::Pending(_) | Self::Visible) {
            *self = Self::Suppressed;
        }
        was_visible
    }

    /// Window lost focus: the release may never arrive, so forget
    /// the hold entirely rather than leaving a sticky panel.
    pub(crate) fn focus_lost(&mut self) -> bool {
        let was_visible = self.visible();
        *self = Self::Idle;
        was_visible
    }
}

/// Rows for the hold-the-modifier which-key panel: bound commands in
/// registry order, capped \u{2014} it is a hint surface, not the
/// reference (that is Settings \u{2192} Hotkeys / Help).
pub(crate) fn whichkey_rows(overrides: &Overrides) -> Vec<(String, &'static str)> {
    let primary = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    let mut rows = Vec::new();
    let mut tab_family_shown = false;
    for command in COMMANDS {
        // The nine tab-jump chords collapse into one hint row;
        // spelling them out would crowd everything else off the panel.
        if command.id.starts_with("go-to-tab-") || command.id == "go-to-last-tab" {
            if !tab_family_shown && effective_chord(command, overrides).is_some() {
                tab_family_shown = true;
                rows.push((format!("{primary}+1\u{2013}9"), "Go to tab"));
            }
            continue;
        }
        if let Some(chord) = effective_chord(command, overrides) {
            rows.push((chord.display(), command.title));
        }
        if rows.len() >= 24 {
            break;
        }
    }
    rows
}

/// The which-key panel itself, painted bottom-centre while the
/// primary modifier is held (see `NotesApp::on_modifiers_changed`).
pub(crate) fn render_whichkey(app: &NotesApp, theme: &Theme) -> AnyElement {
    let rows = whichkey_rows(app.hotkey_overrides());
    let half = rows.len().div_ceil(2);
    let column = |rows: &[(String, &'static str)]| {
        let mut col = stack::column().gap(px(theme::layout::space_4()));
        for (chord, title) in rows {
            col = col.child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_10()))
                    .child(chord_chip(theme, chord, false))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(*title),
                    ),
            );
        }
        col
    };
    let primary = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    // Deliberately NOT occluded: a passive hint while a modifier
    // is held, not a modal — clicks must reach the app.
    gpui::div()
        .id("whichkey-panel")
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_end()
        .pb(px(theme::layout::space_56()))
        .child(
            gpui::div()
                .rounded(px(theme::corner::radius(12.0)))
                .border_1()
                .border_color(theme.border)
                .bg(theme.modal_bg())
.shadow(theme::hig::Elevation::Dialog.shadows())
                .p(px(theme::layout::space_16()))
                .flex()
                .flex_col()
                .gap(px(theme::layout::space_10()))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_faint)
                        .child(format!("{primary} shortcuts \u{b7} release to dismiss \u{b7} {primary}+P for every command")),
                )
                .child(
                    stack::row()
                        .gap(px(theme::layout::space_32()))
                        .child(column(&rows[..half]))
                        .child(column(&rows[half..])),
                ),
        )
        .into_any_element()
}

// ---- hotkeys settings UI --------------------------------------------------------

/// Settings → Hotkeys, Commander section (Wave 11): pinned commands
/// per surface with reorder/remove, macros with run/delete, and the
/// macro draft the ＋ buttons on command rows feed. Every control
/// writes through immediately; caps and validation messages land
/// in the same message line hotkey conflicts use.
fn commander_section(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let commander = app.commander();
    let mut col = stack::column().gap(px(theme::layout::space_0()));
    for surface in PinSurface::ALL {
        let pins = commander.pins(surface);
        col = col.child(
            gpui::div()
                .px(px(theme::layout::space_16()))
                .pt(px(theme::layout::space_16()))
                .pb(px(theme::layout::space_4()))
                .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(format!(
                    "{} ({}/{})",
                    surface.label(),
                    pins.len(),
                    surface.cap()
                )),
        );
        if pins.is_empty() {
            col = col.child(crate::settings::group_text_row(
                theme,
                "No commands pinned yet.",
            ));
        }
        for (index, id) in pins.iter().enumerate() {
            let Some(held) = command(id) else { continue };
            let last = pins.len() - 1;
            col = col.child(
                stack::row()
                    .w_full()
                    .items_center()
                    .gap(px(theme::layout::space_8()))
                    .px(px(theme::layout::space_16()))
                    .py(px(theme::layout::space_8()))
                    .child(
                        ui::icons::icon(held.icon)
                            .size(crate::ui_tokens::icon_14())
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text)
                            .child(held.title),
                    )
                    .when(index > 0, |row| {
                        row.child(small_button_owned(
                            theme,
                            SharedString::from(format!("commander-up-{}-{id}", surface.letter())),
                            "↑".to_string(),
                            cx.listener(move |this, _, _, cx| {
                                this.move_pin(surface, index, -1, cx)
                            }),
                        ))
                    })
                    .when(index < last, |row| {
                        row.child(small_button_owned(
                            theme,
                            SharedString::from(format!("commander-down-{}-{id}", surface.letter())),
                            "↓".to_string(),
                            cx.listener(move |this, _, _, cx| this.move_pin(surface, index, 1, cx)),
                        ))
                    })
                    .child(small_button_owned(
                        theme,
                        SharedString::from(format!("commander-unpin-{}-{id}", surface.letter())),
                        "Unpin".to_string(),
                        cx.listener(move |this, _, _, cx| this.toggle_pin(surface, held.id, cx)),
                    )),
            );
        }
    }

    col = col.child(
        gpui::div()
            .px(px(theme::layout::space_16()))
            .pt(px(theme::layout::space_16()))
            .pb(px(theme::layout::space_4()))
            .text_size(crate::ui_tokens::TEXT_SUBHEAD)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text)
            .child(format!("Macros ({}/{MAX_MACROS})", commander.macros.len())),
    );
    col = col.child(
        gpui::div()
            .px(px(theme::layout::space_16()))
            .pb(px(theme::layout::space_4()))
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .text_color(theme.text_muted)
            .child("A macro runs its commands in order, from the command palette. Steps run immediately."),
    );
    if commander.macros.is_empty() {
        col = col.child(crate::settings::group_text_row(theme, "No macros yet."));
    }
    for held in &commander.macros {
        let name = held.name.clone();
        let steps = held
            .steps
            .iter()
            .map(|step| {
                command(step)
                    .map(|held| held.title.to_string())
                    .unwrap_or_else(|| step.clone())
            })
            .collect::<Vec<_>>()
            .join(" → ");
        let run_name = name.clone();
        let delete_name = name.clone();
        col = col.child(
            stack::row()
                .w_full()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .px(px(theme::layout::space_16()))
                .py(px(theme::layout::space_8()))
                .child(
                    ui::icons::icon(glyph::Play)
                        .size(crate::ui_tokens::icon_14())
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .child(
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(theme::layout::space_2()))
                        .child(
                            gpui::div()
                                .truncate()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .text_color(theme.text)
                                .child(name),
                        )
                        .child(
                            gpui::div()
                                .truncate()
                                .text_size(crate::ui_tokens::TEXT_LABEL)
                                .text_color(theme.text_faint)
                                .child(steps),
                        ),
                )
                .child(small_button_owned(
                    theme,
                    SharedString::from(format!("commander-macro-run-{run_name}")),
                    "Run".to_string(),
                    cx.listener(move |this, _, window, cx| this.run_macro(&run_name, window, cx)),
                ))
                .child(small_button_owned(
                    theme,
                    SharedString::from(format!("commander-macro-delete-{delete_name}")),
                    "Delete".to_string(),
                    cx.listener(move |this, _, _, cx| this.delete_macro(&delete_name, cx)),
                )),
        );
    }

    // Macro draft: name field + steps added with ＋ on the rows below.
    col = col.child(
        gpui::div()
            .px(px(theme::layout::space_16()))
            .pt(px(theme::layout::space_16()))
            .pb(px(theme::layout::space_4()))
            .text_size(crate::ui_tokens::TEXT_SUBHEAD)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text)
            .child("New macro"),
    );
    col = col.child(
        stack::row()
            .w_full()
            .items_center()
            .flex_wrap()
            .gap(px(theme::layout::space_8()))
            .px(px(theme::layout::space_16()))
            .py(px(theme::layout::space_8()))
            .child(
                gpui::div()
                    .flex_1()
                    .min_w_0()
                    .child(app.macro_name_field().clone()),
            )
            .child(small_button(
                app,
                theme,
                "commander-macro-save",
                "Save macro",
                cx,
                |this, cx| this.save_macro_draft(cx),
            ))
            .child(small_button(
                app,
                theme,
                "commander-macro-clear",
                "Clear",
                cx,
                |this, cx| this.macro_draft_clear(cx),
            )),
    );
    let draft = app.macro_draft_steps();
    if draft.is_empty() {
        col = col.child(crate::settings::group_text_row(
            theme,
            "No steps yet \u{2014} add commands with \u{ff0b} on their rows below.",
        ));
    } else {
        let mut steps_row = stack::row()
            .w_full()
            .items_center()
            .flex_wrap()
            .gap(px(theme::layout::space_6()))
            .px(px(theme::layout::space_16()))
            .py(px(theme::layout::space_8()));
        for (index, step) in draft.iter().enumerate() {
            let title = command(step)
                .map(|held| held.title.to_string())
                .unwrap_or_else(|| step.clone());
            steps_row = steps_row.child(small_button_owned(
                theme,
                SharedString::from(format!("commander-draft-step-{index}")),
                format!("{}. {title} ✕", index + 1),
                cx.listener(move |this, _, _, cx| this.macro_draft_remove(index, cx)),
            ));
        }
        col = col.child(steps_row);
    }
    col.into_any_element()
}

fn small_button_owned(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    label: String,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(id.into())
        .flex_none()
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_5()))
        .rounded(px(theme::corner::radius(8.0)))
        .bg(theme.surface_raised)
        .border_1()
        .border_color(theme.border_faint)
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .text_color(theme.text_muted)
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

/// Settings → Hotkeys: the whole registry, click a chord to capture a new
/// one, reset/clear per command, pin to the ribbon, reset all.
pub(crate) fn render_hotkeys(
    app: &NotesApp,
    theme: &Theme,
    window: &Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let mut col = stack::column().gap(px(theme::layout::space_0()));
    col = col.child(crate::settings::group_header(
        theme,
        "Keyboard shortcuts",
        None,
        Some("Click a shortcut (or Tab to it and press Enter), then press the new keys. Esc cancels."),
    ));
    let mut head_rows: Vec<AnyElement> = vec![crate::settings::group_actions_row(
        theme,
        [small_button(
            app,
            theme,
            "hotkeys-reset-all",
            "Reset all hotkeys",
            cx,
            |this, cx| this.reset_all_hotkeys(cx),
        )],
    )];
    if let Some(message) = app.hotkey_message() {
        head_rows.push(crate::settings::group_text_row(theme, message.to_string()));
    }
    col = col.child(crate::settings::group_card(theme, head_rows));
    col = col.child(crate::settings::group_footnote(
        theme,
        "A chord needs Ctrl/Cmd or Alt, or a function key. On each row, R / T / S / P pin the command to the ribbon, titlebar, status bar or command palette; \u{ff0b} adds it to a macro.",
    ));

    // Commander (pinned commands & macros) is advanced and long:
    // folded unless something is pinned or the user opened it.
    let commander_open =
        !app.commander().is_empty() || crate::settings::disclosure_open(app, "hotkeys-commander");
    let mut commander_rows: Vec<AnyElement> = vec![crate::settings::disclosure_row(
        theme,
        "hotkeys-commander-toggle",
        "Pinned commands and macros",
        "Commands pinned to the ribbon, titlebar, status bar and palette, plus macros.",
        commander_open,
        cx.listener(|this, _, _, cx| this.toggle_disclosure("hotkeys-commander", cx)),
    )];
    if commander_open {
        commander_rows.push(commander_section(app, theme, cx));
    }
    col = col.child(crate::settings::group_header(
        theme,
        "Commander",
        None,
        None,
    ));
    col = col.child(crate::settings::group_card(theme, commander_rows));

    // Obsidian's filter chips, with live counts; Conflicts turns red
    // when a chord is claimed twice. Chips are keyboard-focusable
    // (keys worker) and the text field filters within the chip
    // (settings worker) — one implementation, both features.
    let overrides = app.hotkey_overrides();
    let conflicts = hotkey_conflicts(overrides);
    let active_filter = app.hotkey_filter();
    let query = app.hotkey_filter_query(cx);
    let mut chips = stack::row().flex_wrap().gap(px(theme::layout::space_6()));
    for filter in HotkeyFilter::ALL {
        let count = hotkey_filter_count(filter, overrides);
        let selected = filter == active_filter;
        let danger = filter == HotkeyFilter::Conflicts && count > 0;
        let hover = theme.element_hover;
        let handle = app.key_focus_handle(&format!("hotkey-filter-{}", filter.id()), cx);
        chips = chips.child(
            ui::focus::focusable(
                theme,
                &handle,
                gpui::div()
                    .id(SharedString::from(format!("hotkey-filter-{}", filter.id())))
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_4()))
                    .rounded(px(theme::corner::radius(999.0)))
                    .border_1()
                    .border_color(if selected {
                        theme.accent
                    } else {
                        theme.border_faint
                    })
                    .bg(if selected {
                        theme.element_active
                    } else {
                        theme.surface_raised
                    })
                    .hover(move |style| style.bg(hover))
                    .cursor_pointer()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(if danger {
                        theme.danger
                    } else if selected {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .child(format!("{} {count}", filter.label()))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.set_hotkey_filter(filter, cx)),
                    ),
            )
            .on_action(cx.listener(move |this, _: &ui::focus::Activate, _, cx| {
                this.set_hotkey_filter(filter, cx)
            })),
        );
    }
    col = col.child(crate::settings::group_header(theme, "Commands", None, None));
    col = col.child(crate::settings::group_card(
        theme,
        [
            chips
                .px(px(theme::layout::space_16()))
                .py(px(theme::layout::space_12()))
                .into_any_element(),
            gpui::div()
                .w_full()
                .px(px(theme::layout::space_16()))
                .pb(px(theme::layout::space_12()))
                .child(app.hotkey_filter_field())
                .into_any_element(),
        ],
    ));

    let mut shown = 0usize;
    let mut category = "";
    let mut category_rows: Vec<AnyElement> = Vec::new();
    for command in COMMANDS {
        if !hotkey_matches(command, overrides, active_filter, &query, &conflicts) {
            continue;
        }
        shown += 1;
        if command.category != category {
            if !category_rows.is_empty() {
                col = col.child(crate::settings::group_card(
                    theme,
                    std::mem::take(&mut category_rows),
                ));
            }
            category = command.category;
            col = col.child(crate::settings::group_header(theme, category, None, None));
        }
        category_rows.push(hotkey_row(
            app,
            theme,
            command,
            conflicts.get(command.id),
            window,
            cx,
        ));
    }
    if !category_rows.is_empty() {
        col = col.child(crate::settings::group_card(theme, category_rows));
    }
    if shown == 0 {
        col = col.child(crate::settings::group_card(
            theme,
            [crate::settings::group_text_row(
                theme,
                if active_filter == HotkeyFilter::Conflicts && query.trim().is_empty() {
                    "No conflicts \u{2014} every shortcut is unique."
                } else {
                    "No commands match this filter."
                },
            )],
        ));
    }
    col.into_any_element()
}

fn hotkey_row(
    app: &NotesApp,
    theme: &Theme,
    command: &'static Command,
    conflicts_with: Option<&Vec<&'static str>>,
    window: &Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let overrides = app.hotkey_overrides();
    let capturing = app.capturing_command() == Some(command.id);
    let overridden = overrides.contains_key(command.id);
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
            // Obsidian's word for it, with the add affordance.
            None => "Blank +".to_string(),
        }
    };
    let hover = theme.element_hover;
    let chord_handle = app.key_focus_handle(&format!("hotkey-chord-{id}"), cx);
    let chord_button = ui::focus::focusable(
        theme,
        &chord_handle,
        gpui::div()
            .id(SharedString::from(format!("hotkey-chord-{id}")))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .rounded(px(theme::corner::radius(6.0)))
            .border_1()
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(move |this, _, _, cx| this.begin_capture(id, cx)))
            .child(chord_chip(theme, &chord_label, capturing)),
    )
    .on_action(cx.listener(move |this, _: &ui::focus::Activate, _, cx| this.begin_capture(id, cx)));

    let mut controls = stack::row()
        .items_center()
        .gap(px(theme::layout::space_6()))
        .child(chord_button);
    if overridden && !capturing {
        controls = controls.child(small_button(
            app,
            theme,
            SharedString::from(format!("hotkey-reset-{id}")),
            "Reset",
            cx,
            move |this, cx| this.reset_hotkey(id, cx),
        ));
    }
    if effective_chord(command, overrides).is_some() && !capturing {
        controls = controls.child(small_button(
            app,
            theme,
            SharedString::from(format!("hotkey-clear-{id}")),
            "Clear",
            cx,
            move |this, cx| this.clear_hotkey(id, cx),
        ));
    }
    // Commander toggles: one per surface, lit when pinned there.
    // Keyboard-focusable like every other hotkey-row control.
    for surface in PinSurface::ALL {
        let on = app.commander().is_pinned(surface, id);
        let hover = theme.element_hover;
        let handle = app.key_focus_handle(&format!("hotkey-pin-{}-{id}", surface.letter()), cx);
        controls = controls.child(
            ui::focus::focusable(
                theme,
                &handle,
                gpui::div()
                    .id(SharedString::from(format!(
                        "hotkey-pin-{}-{id}",
                        surface.letter()
                    )))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(crate::ui_tokens::icon_box(24.0))
                    .rounded(px(theme::corner::radius(6.0)))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .bg(if on {
                        theme.element_active
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(move |style| style.bg(hover))
                    .cursor_pointer()
                    .tooltip(move |window, cx| {
                        ui::tooltip::Tooltip::text(
                            if on {
                                format!("Unpin from {}", surface.label().to_lowercase())
                            } else {
                                format!("Pin to {}", surface.label().to_lowercase())
                            },
                            window,
                            cx,
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_pin(surface, id, cx)))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(if on { theme.text } else { theme.text_faint })
                            .child(surface.letter()),
                    ),
            )
            .on_action(cx.listener(move |this, _: &ui::focus::Activate, _, cx| {
                this.toggle_pin(surface, id, cx)
            })),
        );
    }
    let add_hover = theme.element_hover;
    let add_handle = app.key_focus_handle(&format!("hotkey-macro-add-{id}"), cx);
    controls = controls.child(
        ui::focus::focusable(
            theme,
            &add_handle,
            gpui::div()
                .id(SharedString::from(format!("hotkey-macro-add-{id}")))
                .flex()
                .items_center()
                .justify_center()
                .size(crate::ui_tokens::icon_box(24.0))
                .rounded(px(theme::corner::radius(6.0)))
                .border_1()
                .border_color(gpui::transparent_black())
                .hover(move |style| style.bg(add_hover))
                .cursor_pointer()
                .tooltip(|window, cx| {
                    ui::tooltip::Tooltip::text("Add to macro draft (Commander, above)", window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| this.macro_draft_add(id, cx)))
                .child(
                    ui::icons::icon(glyph::Plus)
                        .size(crate::ui_tokens::icon_13())
                        .text_color(theme.text_faint),
                ),
        )
        .on_action(
            cx.listener(move |this, _: &ui::focus::Activate, _, cx| this.macro_draft_add(id, cx)),
        ),
    );

    stack::row()
        .w_full()
        .min_h(px(theme::layout::HEIGHT_52))
        .items_center()
        .gap(px(theme::layout::space_16()))
        .px(px(theme::layout::space_16()))
        .py(px(theme::layout::space_10()))
        .child(
            ui::icons::icon(command.icon)
                .size(crate::ui_tokens::icon_15())
                .text_color(theme.text_muted),
        )
        .child(
            stack::column()
                .flex_1()
                .min_w_0()
                .gap(px(theme::layout::space_3()))
                .child(
                    gpui::div()
                        .truncate()
                        .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                        .text_color(theme.text)
                        .child(command.title),
                )
                .child(
                    gpui::div()
                        .truncate()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_muted)
                        .child(command.description),
                )
                .when_some(conflicts_with, |col, others| {
                    col.child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.danger)
                            .child(format!("Conflicts with {}", others.join(", "))),
                    )
                }),
        )
        .child(controls)
        .into_any_element()
}

/// A small settings button that is also a Tab stop: Enter/Space
/// presses it (`ui::focus::Activate`), the ring is `theme.ring`.
fn small_button(
    app: &NotesApp,
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    cx: &mut Context<NotesApp>,
    activate: impl Fn(&mut NotesApp, &mut Context<NotesApp>) + Clone + 'static,
) -> AnyElement {
    let element_id = id.into();
    let handle = app.key_focus_handle(&format!("button-{element_id:?}"), cx);
    let hover = theme.element_hover;
    let click = activate.clone();
    ui::focus::focusable(
        theme,
        &handle,
        gpui::div()
            .id(element_id)
            .px(px(theme::layout::space_10()))
            .py(px(theme::layout::space_5()))
            .rounded(px(theme::corner::radius(8.0)))
            .bg(theme.surface_raised)
            .border_1()
            .border_color(theme.border_faint)
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .text_color(theme.text_muted)
            .hover(move |style| style.bg(hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| click(this, cx)))
            .child(label),
    )
    .on_action(cx.listener(move |this, _: &ui::focus::Activate, _, cx| activate(this, cx)))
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
    fn hotkey_conflicts_and_filters_follow_overrides() {
        let clean = Overrides::new();
        assert!(hotkey_conflicts(&clean).is_empty());
        // Rebind the palette onto quick-switcher's chord.
        let switcher = command("quick-switcher").expect("switcher");
        let chord = default_chord(switcher).expect("default chord");
        let mut overrides = Overrides::new();
        overrides.insert("open-command-palette".to_string(), chord.canonical());
        let conflicts = hotkey_conflicts(&overrides);
        assert!(conflicts.contains_key("open-command-palette"));
        assert!(conflicts.contains_key("quick-switcher"));
        let palette = command("open-command-palette").expect("palette");
        assert!(hotkey_matches(
            palette,
            &overrides,
            HotkeyFilter::Conflicts,
            "",
            &conflicts
        ));
        assert!(hotkey_matches(
            palette,
            &overrides,
            HotkeyFilter::AssignedByMe,
            "",
            &conflicts
        ));
        assert!(!hotkey_matches(
            switcher,
            &overrides,
            HotkeyFilter::AssignedByMe,
            "",
            &conflicts
        ));
        // Unbind: Blank side of the filter.
        overrides.insert("open-command-palette".to_string(), String::new());
        let conflicts = hotkey_conflicts(&overrides);
        assert!(conflicts.is_empty());
        assert!(hotkey_matches(
            palette,
            &overrides,
            HotkeyFilter::Unassigned,
            "palette",
            &conflicts
        ));
        assert!(!hotkey_matches(
            palette,
            &overrides,
            HotkeyFilter::Assigned,
            "",
            &conflicts
        ));
    }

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
        // Zoom chords: Ctrl/Cmd + = / - / 0.
        for (id, chord) in [
            ("zoom-in", "primary-="),
            ("zoom-out", "primary--"),
            ("zoom-reset", "primary-0"),
        ] {
            assert_eq!(
                default_chord(command(id).unwrap()),
                Chord::parse(chord),
                "{id}"
            );
        }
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

    /// The Obsidian-identical default binding table (Wave 11 final
    /// audit, `context/bindings-audit.md`): every chord Obsidian ships
    /// for a command MindVault has, pinned so a future registry edit
    /// cannot silently drift from it. `primary` is Ctrl on
    /// Windows/Linux, Cmd on macOS.
    #[test]
    fn obsidian_default_binding_table() {
        let table: &[(&str, Option<&str>)] = &[
            ("open-command-palette", Some("primary-p")),
            ("quick-switcher", Some("primary-o")),
            ("new-note", Some("primary-n")),
            ("new-note-new-tab", Some("primary-shift-n")),
            ("new-tab", Some("primary-t")),
            ("close-tab", Some("primary-w")),
            ("reopen-closed-tab", Some("primary-shift-t")),
            ("next-tab", Some("ctrl-tab")),
            ("previous-tab", Some("ctrl-shift-tab")),
            ("go-to-tab-1", Some("primary-1")),
            ("go-to-tab-2", Some("primary-2")),
            ("go-to-tab-3", Some("primary-3")),
            ("go-to-tab-4", Some("primary-4")),
            ("go-to-tab-5", Some("primary-5")),
            ("go-to-tab-6", Some("primary-6")),
            ("go-to-tab-7", Some("primary-7")),
            ("go-to-tab-8", Some("primary-8")),
            ("go-to-last-tab", Some("primary-9")),
            ("show-search", Some("primary-shift-f")),
            ("graph-global", Some("primary-g")),
            ("find-in-note", Some("primary-f")),
            ("replace-in-note", Some("primary-h")),
            ("open-settings", Some("primary-,")),
            ("go-back", Some("alt-left")),
            ("go-forward", Some("alt-right")),
            ("toggle-reading-view", Some("primary-e")),
            ("insert-link", Some("primary-k")),
            ("toggle-comment", Some("primary-/")),
            ("add-property", Some("primary-;")),
            ("toggle-checkbox", Some("primary-l")),
            ("delete-line", Some("primary-shift-k")),
            ("save-note", Some("primary-s")),
            // Obsidian ships these unbound; binding them would shadow
            // an editor chord or invent a default Obsidian does not have.
            ("toggle-code", None),
            ("toggle-bookmark", None),
            ("show-tags", None),
            ("new-window", None),
        ];
        for (id, chord) in table {
            let command = command(id).unwrap_or_else(|| panic!("{id} registered"));
            assert_eq!(
                default_chord(command),
                chord.and_then(Chord::parse),
                "{id} default chord"
            );
        }
        // No default chord may collide with an editor-level chord the
        // editor crate binds in its own (deeper) context: the global
        // binding would be shadowed while editing, which is how
        // Ctrl+E reading-toggle was unreachable before Wave 11.
        let editor_chords = [
            "primary-b",
            "primary-i",
            "primary-z",
            "primary-shift-z",
            "primary-a",
            "primary-c",
            "primary-x",
            "primary-v",
            "primary-shift-v",
            "primary-]",
            "primary-[",
            "primary-shift-x",
            "primary-shift-h",
        ];
        for command in COMMANDS {
            if let Some(chord) = default_chord(command) {
                assert!(
                    !editor_chords.contains(&chord.canonical().as_str()),
                    "{} default {} is shadowed by the editor",
                    command.id,
                    chord.canonical()
                );
            }
        }
    }

    #[test]
    fn hotkey_filters_and_conflicts() {
        let overrides = Overrides::new();
        let all = hotkey_filter_count(HotkeyFilter::All, &overrides);
        let assigned = hotkey_filter_count(HotkeyFilter::Assigned, &overrides);
        let unassigned = hotkey_filter_count(HotkeyFilter::Unassigned, &overrides);
        assert_eq!(all, COMMANDS.len());
        assert_eq!(assigned + unassigned, all);
        assert_eq!(hotkey_filter_count(HotkeyFilter::Conflicts, &overrides), 0);
        assert_eq!(
            hotkey_filter_count(HotkeyFilter::AssignedByMe, &overrides),
            0
        );

        // A hand-edited state file can double-bind a chord; both
        // commands surface under Conflicts, and the rebind counts as
        // assigned-by-me.
        let mut overrides = Overrides::new();
        overrides.insert("new-folder".to_string(), "primary-n".to_string());
        let conflicts = conflicting_ids(&overrides);
        assert!(conflicts.contains("new-note"));
        assert!(conflicts.contains("new-folder"));
        assert_eq!(hotkey_filter_count(HotkeyFilter::Conflicts, &overrides), 2);
        assert_eq!(
            hotkey_filter_count(HotkeyFilter::AssignedByMe, &overrides),
            1
        );
        let visible = visible_hotkey_commands(HotkeyFilter::Conflicts, &overrides);
        assert_eq!(visible.len(), 2);
    }

    #[test]
    fn link_and_comment_wraps() {
        assert_eq!(link_wrap(""), ("[]()".to_string(), 1..1));
        assert_eq!(link_wrap("note"), ("[note](url)".to_string(), 7..10));
        assert_eq!(comment_wrap(""), ("%%%%".to_string(), 2..2));
        assert_eq!(comment_wrap("hi"), ("%%hi%%".to_string(), 2..4));
        assert_eq!(comment_wrap("%%hi%%"), ("hi".to_string(), 0..2));
        // A lone %% pair with nothing inside unwraps to empty.
        assert_eq!(comment_wrap("%%%%"), (String::new(), 0..0));
    }

    #[test]
    fn whichkey_rows_are_bound_only() {
        let rows = whichkey_rows(&Overrides::new());
        assert!(!rows.is_empty() && rows.len() <= 24);
        assert!(
            rows.iter()
                .any(|(_, title)| *title == "Open command palette")
        );
    }

    #[test]
    fn whichkey_only_shows_after_a_lone_hold() {
        let mut wk = WhichKey::default();
        // Ctrl down alone arms; timer shows.
        assert_eq!(wk.modifiers(true, true, true, 1), Some(1));
        assert!(wk.timer_fired(1));
        assert!(wk.visible());
        // Release hides and resets.
        assert_eq!(wk.modifiers(false, false, true, 2), None);
        assert_eq!(wk, WhichKey::Idle);
        // Disabled in settings: never arms.
        assert_eq!(wk.modifiers(true, true, false, 3), None);
        assert_eq!(wk, WhichKey::Idle);
        assert!(!wk.timer_fired(3));
    }

    #[test]
    fn whichkey_never_sticks_or_retriggers_after_a_chord() {
        // Ctrl+P: key press while pending suppresses the timer.
        let mut wk = WhichKey::default();
        assert_eq!(wk.modifiers(true, true, true, 1), Some(1));
        wk.dismiss();
        assert!(!wk.timer_fired(1));
        // Still holding Ctrl: no re-arm.
        assert_eq!(wk.modifiers(true, true, true, 2), None);
        // Full release, fresh hold: arms again.
        wk.modifiers(false, false, true, 3);
        assert_eq!(wk.modifiers(true, true, true, 4), Some(4));

        // Visible, then Esc/command: gone for this hold.
        assert!(wk.timer_fired(4));
        assert!(wk.dismiss());
        assert!(!wk.visible());
        assert_eq!(wk.modifiers(true, true, true, 5), None);

        // Ctrl+Shift+P then releasing Shift+P, Ctrl still down:
        // the panel must not pop up.
        let mut wk = WhichKey::default();
        assert_eq!(wk.modifiers(true, true, true, 1), Some(1));
        assert_eq!(wk.modifiers(true, false, true, 2), None);
        assert_eq!(wk, WhichKey::Suppressed);
        assert_eq!(wk.modifiers(true, true, true, 3), None);
        assert!(!wk.timer_fired(1));
    }

    #[test]
    fn whichkey_focus_loss_forgets_the_hold() {
        // Wayland: release happens in another window, never seen.
        let mut wk = WhichKey::default();
        wk.modifiers(true, true, true, 1);
        assert!(wk.timer_fired(1));
        assert!(wk.focus_lost());
        assert_eq!(wk, WhichKey::Idle);
        // A stale timer from before the focus loss cannot show it.
        let mut wk = WhichKey::default();
        wk.modifiers(true, true, true, 7);
        wk.focus_lost();
        assert!(!wk.timer_fired(7));
    }

    #[test]
    fn palette_rows_read_category_colon_title() {
        assert_eq!(
            category_title("Editor", "Toggle bold"),
            "Editor: Toggle bold"
        );
        // Plugin rows already carry the prefix; never double it.
        assert_eq!(
            category_title("Dataview", "Dataview: Refresh"),
            "Dataview: Refresh"
        );
        assert_eq!(category_title("", "Bare"), "Bare");
        // A title merely containing the category still prefixes.
        assert_eq!(
            category_title("Git", "Open Git panel"),
            "Git: Open Git panel"
        );
    }

    #[test]
    fn palette_filter_is_fuzzy_and_covers_wave3_features() {
        // The palette never lists itself.
        let all = palette_filter("");
        assert_eq!(all.len(), COMMANDS.len() - 1);
        assert!(all.iter().all(|c| c.id != "open-command-palette"));

        // Wave 3 features are registered commands, findable by
        // subsequence queries a substring filter would miss.
        for (query, id) in [
            ("qckcap", "quick-capture"),
            ("uniq", "new-unique-note"),
            ("instmpl", "insert-template"),
            ("wkly", "weekly-note"),
            ("calndr", "show-calendar"),
            ("findnote", "find-in-note"),
        ] {
            let hits = palette_filter(query);
            assert!(
                hits.iter().any(|c| c.id == id),
                "{query} should surface {id}: {:?}",
                hits.iter().map(|c| c.id).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn commander_pins_toggle_cap_move_and_clean() {
        let mut commander = Commander::default();
        assert!(commander.is_empty());
        assert_eq!(
            commander.toggle_pin(PinSurface::Palette, "daily-note"),
            Ok(true)
        );
        assert!(commander.is_pinned(PinSurface::Palette, "daily-note"));
        // Same command may pin to several surfaces independently.
        assert_eq!(
            commander.toggle_pin(PinSurface::Ribbon, "daily-note"),
            Ok(true)
        );
        assert_eq!(
            commander.toggle_pin(PinSurface::Palette, "daily-note"),
            Ok(false)
        );
        assert!(commander.toggle_pin(PinSurface::Ribbon, "nope").is_err());
        // Cap is honest, not a silent drop.
        for held in COMMANDS.iter().take(MAX_BAR_PINS) {
            let _ = commander.toggle_pin(PinSurface::Titlebar, held.id);
        }
        let extra = COMMANDS[MAX_BAR_PINS].id;
        if !commander.is_pinned(PinSurface::Titlebar, extra) {
            assert!(commander.toggle_pin(PinSurface::Titlebar, extra).is_err());
        }
        // Reorder, bounded at both ends.
        let first = commander.titlebar[0].clone();
        assert!(!commander.move_pin(PinSurface::Titlebar, 0, -1));
        assert!(commander.move_pin(PinSurface::Titlebar, 0, 1));
        assert_eq!(commander.titlebar[1], first);
        // Clean drops unknown/duplicate pins and bad macros.
        commander.palette = vec!["daily-note".into(), "daily-note".into(), "ghost".into()];
        commander.macros = vec![
            Macro {
                name: " Good ".into(),
                steps: vec!["save-note".into(), "daily-note".into()],
            },
            Macro {
                name: "good".into(),
                steps: vec!["save-note".into()],
            },
            Macro {
                name: "Bad".into(),
                steps: vec!["ghost".into()],
            },
        ];
        commander.clean();
        assert_eq!(commander.palette, vec!["daily-note".to_string()]);
        assert_eq!(commander.macros.len(), 1);
        assert_eq!(commander.macros[0].name, "Good");
    }

    #[test]
    fn macro_validation_is_honest() {
        let mut commander = Commander::default();
        let steps = vec!["save-all-notes".to_string(), "daily-note".to_string()];
        assert!(commander.add_macro("", &steps).is_err());
        assert!(commander.add_macro("One", &steps[..1]).is_err());
        assert!(
            commander
                .add_macro("Nested", &["macro:Other".into(), "daily-note".into()])
                .is_err()
        );
        assert!(
            commander
                .add_macro("Ghost", &["ghost".into(), "daily-note".into()])
                .is_err()
        );
        assert!(commander.add_macro("Save + daily", &steps).is_ok());
        assert!(commander.add_macro("save + daily", &steps).is_err());
        assert_eq!(commander.macros[0].id(), "macro:Save + daily");
    }

    #[test]
    fn copy_path_variants_spell_three_ways() {
        use std::path::Path;
        let vault = Path::new("/home/user/My Vault");
        let path = Path::new("/home/user/My Vault/Projects/Road map.md");
        assert_eq!(
            copy_path_text(CopyPath::System, "My Vault", Some(vault), path).as_deref(),
            Some("/home/user/My Vault/Projects/Road map.md")
        );
        assert_eq!(
            copy_path_text(CopyPath::Vault, "My Vault", Some(vault), path).as_deref(),
            Some("Projects/Road map.md")
        );
        assert_eq!(
            copy_path_text(CopyPath::AppUrl, "My Vault", Some(vault), path).as_deref(),
            Some("mindvault://open?vault=My%20Vault&file=Projects/Road%20map.md")
        );
        // Outside the vault only the system spelling exists.
        let outside = Path::new("/tmp/elsewhere.md");
        assert!(copy_path_text(CopyPath::Vault, "My Vault", Some(vault), outside).is_none());
        assert!(copy_path_text(CopyPath::AppUrl, "My Vault", None, path).is_none());
        assert!(copy_path_text(CopyPath::System, "My Vault", None, outside).is_some());
    }

    #[test]
    fn formatting_and_inventory_commands_registered() {
        for id in [
            "toggle-bold",
            "toggle-italic",
            "heading-1",
            "toggle-bullet-list",
            "toggle-blockquote",
            "toggle-formatting-toolbar",
            "create-note-to-right",
            "close-tab-group",
            "close-window",
            "copy-path-app-url",
            "copy-path-vault",
        ] {
            assert!(command(id).is_some(), "{id} registered");
        }
        // Font-size search reaches the zoom commands (reference #22).
        assert!(
            filter_commands("decrease font size")
                .iter()
                .any(|held| held.id == "zoom-out")
        );
    }
}
