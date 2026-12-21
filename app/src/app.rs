//! The app shell, laid out the way Obsidian lays a vault out: a window
//! titlebar the app paints itself, the ribbon, the file explorer, the tab
//! strip and the document, and the outline/backlinks panel on the right.
//!
//! Everything here is the host's: the shell owns the vault, the tabs and the
//! panels, and hands the editor crate only the document it is editing.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use editor::{Document, DocumentEvent, Editor, Mode};
use gpui::{
    AnyElement, App, AppContext as _, Context, DragMoveEvent, Entity, FocusHandle, Focusable,
    KeyBinding, PathPromptOptions, Point, Render, ScrollHandle, SharedString, Window, actions,
    prelude::*, px,
};
use markdown::{Cursor, Part, Selection};
use motion::Painter;
use theme::{AppExt as _, Appearance, Selection as RowSelection, TextStyle, Theme, Typeset};
use ui::context_menu::{ContextMenu, Place, SecondaryPress as _};
use ui::icons::{Icon, glyph};
use ui::input::{FieldEvent, TextField};
use ui::menu;
use ui::scroll::{self, Axes};
use ui::stack;
use ui::tabs::{self, Close, Label, Reorder, Strip};
use ui::titlebar::{self, DragState};
use ui::tooltip::Tooltip;
use ui::tree::{self, Direction, Row};
use ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Controls as _, Icons as _, Layout as _, SplitStyle,
    Status as _,
};

use crate::autosave::{Autosave, Wakeup};
use crate::{frontmatter, shell};

actions!(
    bezel_notes,
    [
        ToggleLeftSidebar,
        ToggleRightSidebar,
        NewNote,
        CloseNote,
        QuickSwitch,
        ToggleSource,
        SaveNote,
        OpenSearchResult,
        SearchNextResult,
        SearchPreviousResult,
        OpenSettings,
        CloseSettings,
        CommitProperty,
        CancelProperty,
        SubmitCapture,
        SubmitTemplatePrompt,
    ]
);

/// The text field's key context, so `enter` can mean "open the first match"
/// only while the field is the one holding the keyboard.
const SEARCH_CONTEXT: &str = "BezelNotesSearch";

/// How often dirty buffers are written to the crash-recovery file at
/// most. One second bounds crash loss to about a second of typing
/// without writing the file on every keystroke.
const RECOVERY_SYNC_INTERVAL: Duration = Duration::from_secs(1);
/// Commits per history page (initial load + each load-more).
const HISTORY_PAGE: usize = 200;
/// The property edit fields' key context, so `enter` commits and
/// `escape` cancels only while a property field holds the keyboard.
const PROPERTY_CONTEXT: &str = "BezelNotesProperty";

const SIDEBAR_MIN: f32 = 190.0;
const SIDEBAR_MAX: f32 = 460.0;
/// Below this inspector width the four text tabs (Outline / Backlinks /
/// Links / Properties + close) no longer fit — at the 250px default
/// they squeezed/overflowed — so the tab bar goes icon-only with
/// tooltips. Above it, labels return.
const INSPECTOR_LABEL_MIN_WIDTH: f32 = 340.0;

fn inspector_icon_only(right_width: f32) -> bool {
    right_width < INSPECTOR_LABEL_MIN_WIDTH
}
const RIBBON_WIDTH: f32 = 46.0;

/// Host icon names a plugin may ask for in `ribbon.add`; unknown
/// names fall back to sparkles rather than failing the registration.
fn plugin_icon(name: &str) -> &'static [u8] {
    match name {
        "zap" => glyph::Zap,
        "check" => glyph::Check,
        "calendar" => glyph::CalendarDays,
        "book" => glyph::BookOpen,
        "bookmark" => glyph::Bookmark,
        "clock" => glyph::Clock,
        "code" => glyph::Code,
        "file" => glyph::FileText,
        "graph" => glyph::GitGraph,
        "search" => glyph::Search,
        "settings" => glyph::Settings,
        "tag" => glyph::Tag,
        "command" => glyph::Command,
        _ => glyph::Sparkles,
    }
}

/// One markdown file. `folder` indexes [`NotesApp::folders`]; `None` is a note
/// at the vault root.
pub(crate) struct Note {
    pub(crate) title: String,
    /// The markdown body only. YAML frontmatter lives in `frontmatter`,
    /// so the editor never sees it and editing can never rewrite it.
    pub(crate) source: String,
    /// The verbatim frontmatter block, fences included, exactly as read
    /// from disk; `None` when the note has none. Rejoined with the body
    /// on every write (see [`Note::full_source`]) so saving a note can
    /// never delete its properties.
    pub(crate) frontmatter: Option<String>,
    folder: Option<usize>,
    pub(crate) path: Option<PathBuf>,
}

impl Note {
    /// The complete file contents: frontmatter (if any) plus body.
    /// Every path that writes a note to disk or the clipboard as a
    /// whole note must use this, not `source` alone.
    fn full_source(&self) -> String {
        frontmatter::join(self.frontmatter.as_deref(), &self.source)
    }
}

/// What one in-memory lint pass did (see `NotesApp::lint_note_in_memory`).
#[derive(Default)]
struct LintNoteResult {
    changed: bool,
    skipped_kanban: bool,
    rename_to_stem: Option<String>,
}

/// What a search hit opens: a note in the editor, a PDF in the
/// attachment preview (extracted text + open-in-default-app).
#[derive(Clone)]
enum SearchTarget {
    Note(usize),
    Pdf(PathBuf),
}

/// Text with search-match ranges painted in the accent wash
/// (GPUI `StyledText` highlights, Bezel theme colours).
fn highlighted_text(
    theme: &Theme,
    text: &str,
    ranges: &[(usize, usize)],
    style: TextStyle,
    color: gpui::Hsla,
) -> AnyElement {
    let highlight = gpui::HighlightStyle {
        color: Some(theme.text),
        background_color: Some(theme.accent.opacity(0.35)),
        font_weight: Some(gpui::FontWeight::SEMIBOLD),
        ..Default::default()
    };
    gpui::div()
        .flex_1()
        .min_w_0()
        .text_style(style)
        .text_color(color)
        .child(
            gpui::StyledText::new(text.to_string())
                .with_highlights(ranges.iter().map(|&(a, b)| (a..b, highlight))),
        )
        .into_any_element()
}

struct Folder {
    name: String,
    path: Option<PathBuf>,
    parent: Option<usize>,
}

/// One non-markdown file in the vault (image, PDF, audio, …). Attachments
/// are listed in the explorer but are not notes: they never enter search,
/// the vault index, or tabs. `folder` indexes [`NotesApp::folders`].
pub(crate) struct AttachmentFile {
    name: String,
    pub(crate) path: PathBuf,
    folder: Option<usize>,
    kind: crate::attachments::Kind,
}

/// One open tab's editing state. The document is shared with the editor and
/// keeps its own undo history, so switching tabs does not lose a stroke.
#[derive(Clone)]
pub(crate) struct OpenNote {
    pub(crate) document: Entity<Document>,
    pub(crate) editor: Entity<Editor>,
    scroll: ScrollHandle,
}

/// The second editor pane, when the editor is split (see `layout.rs`).
///
/// Swap model: [`NotesApp::tabs`] is always the *focused* pane's strip,
/// so every existing "active note" path (save, outline, menus, status
/// bar) follows keyboard focus with no changes; `other` holds the
/// unfocused pane's strip and focusing the other pane swaps the two.
/// `focused_second` records which visual side (right/down vs
/// left/up) the focused strip is on, for paint and persistence.
/// Two panes maximum: nested splits are not supported yet.
struct SplitPane {
    axis: crate::layout::SplitAxis,
    ratio: f32,
    focused_second: bool,
    other: Strip<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Outline,
    Backlinks,
    Links,
    Properties,
}

/// What the Links pane paints, cached between frames: scanning every
/// note body for unlinked mentions is vault-sized work, and the pane
/// repaints on every keystroke in the current note. The key names
/// everything the rows depend on — the note and its names, its live
/// body, the index revision, and the live buffers that override the
/// index — so a hit is exact, not approximate.
#[derive(Clone, PartialEq)]
struct LinksCacheKey {
    note: usize,
    title: String,
    aliases: Vec<String>,
    source_hash: u64,
    index_revision: u64,
    index_building: bool,
    notes: Vec<(String, Option<PathBuf>)>,
    live: Vec<(usize, u64)>,
}

#[derive(Clone)]
struct MentionRow {
    source: usize,
    mention: crate::links_pane::Mention,
}

#[derive(Clone, Default)]
struct LinksData {
    outgoing: Vec<crate::links_pane::OutgoingGroup>,
    mentions: Vec<MentionRow>,
    /// Mentions before the display cap.
    mentions_total: usize,
}

struct LinksCache {
    key: LinksCacheKey,
    data: LinksData,
}

/// What the unfiltered explorer rows depend on: sort order, which
/// folders are expanded, and a fingerprint of every name/structure
/// the rows are built from. Filtered rows also depend on note bodies
/// and the index, so they are not cached (search typing is not the
/// per-frame path; the plain explorer is).
#[derive(Clone, PartialEq)]
struct TreeCacheKey {
    sort_alpha: bool,
    /// Order-independent expanded-set summary: (len, sum, xor) of
    /// per-folder hashes, so no sorted Vec is built per frame.
    expanded: (usize, u64, u64),
    fingerprint: u64,
}

/// What the Tags pane data depends on: the index revision (saved
/// notes), note identity/order, and the exact live buffers (dirty or
/// file-less notes) the index has not seen.
#[derive(Clone, PartialEq)]
struct TagsCacheKey {
    index_revision: u64,
    fingerprint: u64,
    live: Vec<(usize, u64, u64)>,
}

struct TagsCache {
    key: TagsCacheKey,
    per_note: std::rc::Rc<Vec<Vec<String>>>,
    tree: std::rc::Rc<Vec<crate::tags::TagNode>>,
}

/// FNV-1a over a byte stream, for cache fingerprints. Not a security
/// hash; it only has to notice a rename/reorder between frames.
fn fingerprint_bytes(hash: u64, bytes: &[u8]) -> u64 {
    let mut hash = hash;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn fingerprint_usize(hash: u64, value: usize) -> u64 {
    fingerprint_bytes(hash, &(value as u64).to_le_bytes())
}

/// Which view the left sidebar is showing. Obsidian's titlebar carries the
/// switcher: the file explorer, search and bookmarks share one panel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeftView {
    Files,
    Search,
    Bookmarks,
    Tags,
    Calendar,
    Git,
}

/// What a sidebar divider is being dragged by. Two markers, because the two
/// dividers set different widths off the same pointer.
struct LeftDrag;
struct RightDrag;

/// What one visible row of the explorer stands for. The tree paints the row;
/// only the app knows what is under it.
#[derive(Clone, Copy)]
enum TreeKind {
    Folder(usize),
    Note(usize),
    Attachment(usize),
}

/// One visible row, flattened: the library's depth-annotated row plus the
/// thing it points at.
#[derive(Clone)]
struct TreeEntry {
    row: Row,
    kind: TreeKind,
    label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExplorerMenu {
    Note(usize),
    Folder(usize),
    Attachment(usize),
}

/// What the delete-confirmation dialog is asking about. The name and path
/// are snapshotted when the dialog opens so confirming can verify the index
/// still points at the same note/folder (hotkeys still fire behind it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingDeleteKind {
    Note(usize),
    Folder(usize),
}

#[derive(Clone, Debug)]
struct PendingDelete {
    kind: PendingDeleteKind,
    name: String,
    path: Option<PathBuf>,
}

/// The file-recovery dialog's state: snapshots of one note, listed
/// newest first. Title/path are snapshotted when the dialog opens so a
/// restore can verify the note index still points at the same file
/// (hotkeys and the watcher still fire behind the modal).
/// What one canvas context menu stands for: where the press landed on
/// the board, and what was under it.
#[derive(Clone, Debug, PartialEq)]
struct CanvasMenuKey {
    at: (i64, i64),
    item: Option<canvas::Item>,
}

struct SnapshotBrowser {
    note: usize,
    title: String,
    path: PathBuf,
    entries: Vec<crate::recovery::SnapshotEntry>,
    /// Feedback line inside the dialog (snapshot taken / why not).
    message: Option<String>,
}

/// One property value being edited in the properties pane. One field
/// at a time: clicking a value swaps it for this field, enter (or the
/// check button) commits, escape (or the cross) cancels.
struct PropEdit {
    note: usize,
    index: usize,
    /// Verified against the note's frontmatter at commit time, so an
    /// external change mid-edit cannot redirect the write to another key.
    key: String,
    kind: crate::properties::PropKind,
    field: Entity<TextField>,
}

/// The add-property form in the properties pane.
struct PropAdd {
    note: usize,
    kind: crate::properties::PropKind,
    /// Checkbox value, when `kind` is Checkbox (a toggle, not a field).
    checked: bool,
    key_field: Entity<TextField>,
    value_field: Entity<TextField>,
}

pub struct NotesApp {
    pub(crate) notes: Vec<Note>,
    folders: Vec<Folder>,
    /// Non-markdown vault files, for the explorer (see `attachments.rs`).
    pub(crate) attachments: Vec<AttachmentFile>,
    /// The image attachment being previewed in the editor area, if any.
    attachment_preview: Option<PathBuf>,
    /// Settings text field for the attachments folder.
    attachments_field: Entity<TextField>,
    /// Settings text field for the drawings folder.
    drawings_field: Entity<TextField>,
    pub(crate) vault_path: Option<PathBuf>,
    vault_name: String,
    /// Recently opened vaults, most recent first (global state; see
    /// `vault_config`). Drives the vault switcher.
    recent_vaults: Vec<PathBuf>,
    /// This vault's configured attachments folder, vault-relative;
    /// `None` means the default `attachments/` (per-vault state).
    attachments_folder: Option<String>,
    expanded: HashSet<usize>,
    pub(crate) open: HashMap<usize, OpenNote>,
    tabs: Strip<usize>,
    /// The unfocused second pane, when split (see [`SplitPane`]).
    split: Option<SplitPane>,
    /// Second editor for a note active in both panes at once: same
    /// document, own editor/scroll, so the two panes do not fight
    /// over one editor entity. `(note, open)`, created lazily by
    /// `ensure_split_editor`.
    split_editor: Option<(usize, OpenNote)>,
    /// Two-step discard guard for closing a pane with dirty notes
    /// that exist only in that pane (mirrors the tab close guard).
    pane_close_guard_armed: bool,
    /// Named workspaces for this vault + the one last saved/loaded.
    workspaces: Vec<crate::layout::Workspace>,
    active_workspace: Option<String>,
    workspace_switcher_open: bool,
    workspace_name_field: Entity<TextField>,
    workspace_focus_next: bool,
    dirty: HashSet<usize>,
    /// Why the last save failed, shown in the status bar until a save
    /// succeeds. `None` means the last save (if any) landed.
    save_error: Option<String>,
    /// Debounced autosave scheduler (see `crate::autosave`). `dirty` stays
    /// the source of truth for unsaved notes; this only tracks deadlines.
    autosave: Autosave,
    /// The armed autosave timer. Replacing it drops (cancels) the old one.
    autosave_task: Option<gpui::Task<()>>,
    /// Last save failure / close-guard message, shown in the status bar.
    /// There is no toast/dialog mechanism in the app, so this is the honest
    /// surface for "your edit was not saved".
    save_status: Option<String>,
    /// Tab whose close was blocked once by the unsaved-changes guard.
    /// Closing it again discards the unsaved changes (there is no modal
    /// Save/Discard/Cancel dialog to ask with). Any edit disarms it.
    close_guard_armed: Option<usize>,
    /// Same two-step discard, for closing the whole window.
    window_close_guard_armed: bool,
    /// Set when the user confirmed discarding via a second window close,
    /// so the quit flush does not resurrect the discarded edits.
    discard_on_quit: bool,
    /// `on_window_should_close` is registered once, on first render
    /// (`new` has no window).
    window_close_hook_installed: bool,
    bookmarked: HashSet<usize>,
    /// The notes visited, and where in them back/forward stands.
    history: Vec<usize>,
    history_at: usize,
    pub(crate) left_open: bool,
    right_open: bool,
    pub(crate) left_view: LeftView,
    right_tab: RightTab,
    left_width: f32,
    right_width: f32,
    search: Entity<TextField>,
    filter: String,
    /// Ranked-search engine (BM25 + Obsidian operators, `search.rs`).
    /// Interior mutability because the panel renders from `&self` yet
    /// a render may need to sync the index (watcher updates land via
    /// the vault index revision) and persist it.
    search_engine: std::cell::RefCell<crate::search::SearchEngine>,
    /// Keyboard cursor into the current search results (↑/↓ + Enter).
    search_cursor: usize,
    sort_alpha: bool,
    drag: DragState,
    reorder: Reorder<usize>,
    /// Tab-drag reorder state for the second visual pane's strip.
    reorder_other: Reorder<usize>,
    /// Where this view's hover fades are painted: the library's one handle for
    /// asking for another frame.
    painter: Painter,
    /// The explorer's keyboard, and where in the flattened rows it stands.
    tree_focus: FocusHandle,
    tree_cursor: usize,
    /// The tab to focus on the next frame. Focus needs a window, and `new`
    /// has none.
    pending_focus: Option<usize>,
    /// Focus the search field once the frame that shows it has been laid out.
    focus_search_next: bool,
    window_title: String,
    theme_name: &'static str,
    /// Live custom-theme overrides + named saved themes (global
    /// state; see `themes.rs`). Every editor change reinstalls the
    /// palette and persists immediately.
    custom_theme: crate::themes::CustomTheme,
    saved_themes: Vec<crate::themes::CustomTheme>,
    active_custom_theme: Option<String>,
    /// Settings → Appearance theme-editor widgets: one colour
    /// picker per override slot, the save-name field, which picker
    /// is open, and the last save/import/export outcome.
    theme_pickers: [Entity<ui::color::ColorPicker>; 3],
    theme_name_field: Entity<TextField>,
    theme_open_slot: Option<crate::themes::ColorSlot>,
    theme_message: Option<String>,
    settings: crate::settings::SettingsState,
    /// Linter rules for this vault (see `linter.rs`), persisted in
    /// `.mindvault/state.json`; every Settings → Linter control
    /// writes through immediately.
    linter: crate::linter::LinterConfig,
    /// Notes whose next document edit is the linter formatting on
    /// save (or a vault lint about to save): the edit syncs the
    /// buffer but must not re-mark the note dirty.
    lint_suppressed: HashSet<usize>,
    pdf_export: crate::pdf_export::PdfExportState,
    mermaid_viewer: Option<String>,
    mermaid_viewer_zoom: f32,
    mermaid_viewer_pan: gpui::Point<gpui::Pixels>,
    mermaid_viewer_drag: Option<(gpui::Point<gpui::Pixels>, gpui::Point<gpui::Pixels>)>,
    explorer_menu: ContextMenu<Self, ExplorerMenu>,
    editor_menu: ContextMenu<Self, ()>,
    tabs_menu: ContextMenu<Self, ()>,
    file_list_scroll: gpui::UniformListScrollHandle,
    readable_line_length: bool,
    /// Honest status message shown in the status bar (e.g. for features
    /// that are not implemented yet); click to dismiss.
    notice: Option<String>,
    help_open: bool,
    git_status: crate::git::GitStatusMap,
    /// Bumped per refresh request; a background load landing with a
    /// stale generation (vault switched, newer request) is dropped.
    git_status_generation: u64,
    /// Background git-status load in flight / one more requested
    /// while it ran. Coalesces save bursts into at most one running
    /// + one trailing `git status`, never on the UI thread. (No
    /// timer debounce: it also keeps working where timers are
    /// fake-clock driven, e.g. the headless screenshot harness.)
    git_status_loading: bool,
    git_status_pending: bool,
    /// Source-control panel state (see `git_panel.rs`).
    pub(crate) git_panel: crate::git_panel::GitPanelState,
    /// External-change watcher for the open vault (see `watcher.rs`).
    watcher: Option<crate::watcher::VaultWatcher>,
    /// Bumped on every vault switch so a stale drain loop exits.
    watcher_generation: u64,
    own_writes: crate::watcher::OwnWrites,
    /// Hash of each note file as last loaded or saved by the app, by path.
    /// The baseline external changes and saves are checked against.
    disk_hashes: HashMap<PathBuf, u64>,
    /// Notes with unsaved edits whose file also changed on disk.
    conflicts: HashSet<usize>,
    /// Open/dirty notes whose file was deleted or moved on disk.
    missing: HashSet<usize>,
    watcher_status: Option<String>,
    version_history: Option<VersionHistoryState>,
    history_tab_active: bool,
    /// The delete awaiting confirmation, if the dialog is up.
    pending_delete: Option<PendingDelete>,
    /// Vault-wide index over every `.md` file (see `vault_index.rs`), so
    /// search and backlinks cover notes that were never opened. Built on
    /// a background thread per vault, then updated incrementally.
    pub(crate) index: crate::vault_index::VaultIndex,
    /// Bumped on every vault switch so a stale background build is dropped.
    index_generation: u64,
    /// True while the background build for the current vault is running.
    index_building: bool,
    /// Paths changed while a build was running; reconciled from disk
    /// when the build lands so its snapshot cannot clobber them.
    index_pending: HashSet<PathBuf>,
    /// Why this vault is only partly loaded/indexed (scan or index
    /// caps), shown persistently in the status bar. `None` when the
    /// whole vault is covered — a capped vault must never look
    /// fully searched.
    vault_truncation: Option<String>,
    /// Watcher changes waiting for the next drain tick: a storm
    /// (git checkout, sync client) is processed in bounded slices
    /// per tick instead of freezing the UI for the whole batch.
    watcher_queue: std::collections::VecDeque<crate::watcher::VaultChange>,
    /// Status-bar backlink count cache: (note, index revision,
    /// notes len, live-buffer fingerprint, count). Recomputing
    /// backlinks scans every link in the vault; doing it per frame
    /// cost ~100ms at 10k notes in a debug build.
    backlinks_count_cache: std::cell::RefCell<Option<(usize, u64, usize, u64, usize)>>,
    /// Transient status-bar message: `(text, is_error)`. Click dismisses it.
    status_message: Option<(String, bool)>,
    /// File-recovery (snapshot list / restore) dialog, when open.
    snapshot_browser: Option<SnapshotBrowser>,
    /// When dirty buffers were last written to the crash-recovery file.
    /// Syncs are throttled to about one per second (see
    /// `schedule_recovery_sync`); `None` means never this session.
    recovery_last_sync: Option<Instant>,
    /// Trailing recovery-sync timer, armed when an edit lands inside
    /// the throttle window so the last second of typing is not lost.
    recovery_task: Option<gpui::Task<()>>,
    /// Tag selected in the Tags pane; the pane lists its notes.
    selected_tag: Option<String>,
    /// Collapsed tag-tree nodes, by lowercased tag path.
    collapsed_tags: HashSet<String>,
    /// Property value being edited / add-property form, if open.
    prop_edit: Option<PropEdit>,
    prop_add: Option<PropAdd>,
    /// Focus the property field once the frame that shows it is laid out.
    focus_prop_next: bool,
    /// The graph pane, when open (see `graph_view.rs`). It replaces
    /// the editor area; navigating to a note closes it.
    graph: Option<crate::graph_view::GraphState>,
    /// Persisted per-vault graph settings; the open pane mirrors
    /// these and every control writes through (see `graph.rs`).
    graph_settings: crate::graph::GraphSettings,
    /// The canvas pane, when a `.canvas` file is open (see
    /// `canvas_pane.rs`). Replaces the editor area, like the graph.
    canvas_pane: Option<crate::canvas_pane::CanvasPane>,
    /// The armed debounced canvas save; replacing it cancels the old.
    canvas_autosave_task: Option<gpui::Task<()>>,
    /// Focus the board on the next frame (opening needs a window).
    focus_canvas_next: bool,
    /// Board context menu, opened on the render after the event.
    /// The base pane, when a `.base` file is open (see `bases.rs`).
    /// Replaces the editor area, like the canvas. View edits write
    /// through to the file at once, so it holds no dirty state.
    base_pane: Option<crate::bases::BasePane>,
    /// The drawing pane, when a `.excalidraw.md` file is open (see
    /// `excalidraw.rs`). Replaces the editor area, like the canvas.
    drawing_pane: Option<crate::excalidraw::DrawingPane>,
    /// The armed debounced drawing save; replacing it cancels the old.
    drawing_autosave_task: Option<gpui::Task<()>>,
    /// Focus the drawing board on the next frame.
    focus_drawing_next: bool,
    /// One-shot: the next `show` of a drawing note opens its markdown
    /// face instead of the drawing pane (the pane's Markdown button).
    drawing_markdown_bypass: bool,
    canvas_menu: ContextMenu<Self, CanvasMenuKey>,
    canvas_menu_key: Option<CanvasMenuKey>,
    pending_canvas_menu: Option<(Point<gpui::Pixels>, Point<f32>, Option<canvas::Item>)>,
    /// The kanban board, when the active note is one (see
    /// `kanban.rs`). Board face replaces the editor area, like the
    /// canvas; markdown face is the ordinary editor.
    pub(crate) kanban: Option<crate::kanban::KanbanState>,
    /// The graph header's filter field. Lives here because entities
    /// are created in `new`; the text mirrors `GraphState::query`.
    graph_filter: Entity<TextField>,
    /// Command palette overlay state (see `commands.rs`): the query
    /// field and active row of the app-layer fuzzy palette.
    pub(crate) palette_open: bool,
    pub(crate) palette: crate::commands::PaletteState,
    /// Find/replace bar state (see `find_replace.rs`).
    pub(crate) find: crate::find_replace::FindState,
    /// Persisted hotkey overrides + ribbon pins (global state).
    hotkey_overrides: crate::commands::Overrides,
    pinned_commands: Vec<String>,
    /// Command whose chord is being captured in Settings → Hotkeys.
    capturing_command: Option<&'static str>,
    /// Feedback line in Settings → Hotkeys (conflicts, confirmations).
    hotkey_message: Option<String>,
    /// Templates folder setting, vault-relative (see `templates.rs`),
    /// and its settings text field. Persisted per vault.
    templates_folder: String,
    templates_field: Entity<TextField>,
    /// Periodic-note configuration (per vault; see `periodic.rs`),
    /// its settings text fields (folder/format per period), and the
    /// per-period template comboboxes.
    periodic: crate::periodic::PeriodicConfig,
    periodic_fields: Vec<(
        crate::periodic::Period,
        crate::periodic::PeriodField,
        Entity<TextField>,
    )>,
    periodic_template_boxes: Vec<(crate::periodic::Period, Entity<ui::combobox::Combobox>)>,
    /// Which month the calendar pane shows, and whether the template
    /// picker overlay is up.
    calendar: crate::calendar_view::CalendarState,
    template_picker_open: bool,
    /// Dynamic-template (`<% tp.* %>`) state: whether templates in
    /// this vault may run shell commands (per-vault, off by
    /// default), and a template run paused on a prompt/suggester
    /// dialog. See `templater.rs`.
    templater_allow_execution: bool,
    template_prompt: Option<crate::templater::PendingTemplate>,
    /// Last periodic note opened (period + a date in it), for
    /// previous/next navigation when the active note's name does not
    /// parse as a default-format period note.
    last_period: Option<(crate::periodic::Period, chrono::NaiveDate)>,
    /// Quick capture dialog + per-vault choices (see `quick_capture.rs`).
    capture: crate::quick_capture::CaptureState,
    /// False until the persisted state has been restored once. Guards
    /// `persist_state`: startup installs a default theme (which would
    /// otherwise write default settings over the global state file
    /// before it is even loaded, wiping theme/hotkeys/recents/…).
    persist_ready: bool,
    /// True while `restore_persisted_state` runs, so restore echoes
    /// (theme install, field contents) never write half-restored
    /// state back over the files being restored from.
    restoring_state: bool,
    /// Create/edit task dialog, when open (see `tasks.rs`).
    pub(crate) task_dialog: Option<crate::tasks::TaskDialog>,
    /// The Links pane's rows as last computed (see [`LinksCacheKey`]).
    /// Interior mutability because painting takes `&self`.
    links_cache: std::cell::RefCell<Option<LinksCache>>,
    /// Developer performance overlay (see `perf.rs`); mounted only
    /// while `settings.show_stats` is on.
    perf: crate::perf::PerfOverlay,
    /// Explorer rows as last flattened, keyed by everything they
    /// depend on (see [`TreeCacheKey`]). Painting takes `&self`, and
    /// the virtual list asks again inside its row closure, so this
    /// turns two quadratic rebuilds per frame into one fingerprint.
    tree_cache: std::cell::RefCell<Option<(TreeCacheKey, std::rc::Rc<Vec<TreeEntry>>)>>,
    /// Tags pane data as last aggregated (see [`TagsCacheKey`]).
    tags_cache: std::cell::RefCell<Option<TagsCache>>,
    /// Status-bar word/char counts for `(note, document revision)`,
    /// so painting never clones the whole document to count it.
    status_counts: std::cell::RefCell<Option<(usize, u64, usize, usize)>>,
    /// Iconize assignments for this vault (see `iconize.rs`),
    /// persisted in `.mindvault/state.json`.
    pub(crate) file_icons: crate::iconize::IconMap,
    /// Folded sections per note (vault-relative path -> roots),
    /// persisted in `.mindvault/state.json`; see `folding.rs`.
    note_folds: crate::folding::FoldMap,
    /// Bezel's icon picker entity + what it is editing, when the
    /// overlay is up.
    pub(crate) icon_picker: Entity<ui::icon_picker::IconPicker>,
    pub(crate) icon_target: Option<crate::iconize::IconTarget>,
    /// Named-glyph lookup cache for explorer rows: `Icon::named`
    /// scans the whole Lucide set, painting must not.
    icon_cache: std::cell::RefCell<std::collections::HashMap<String, Option<Icon>>>,
    /// Integrated terminal panel (see `terminal_panel.rs`).
    pub(crate) terminal: crate::terminal_panel::TerminalPanel,
    /// Plugin host v1 (see `plugins.rs` / `context/plugin-api.md`):
    /// QuickJS plugins from `<vault>/.mindvault/plugins/`, disabled
    /// by default, capability-gated. `plugin_settings` is this
    /// vault's persisted decisions (safe mode, enable, grants, data).
    plugins: crate::plugins::PluginHost,
    plugin_settings: crate::plugins::PluginVaultSettings,
    /// Host-rendered text fields for plugin settings, keyed
    /// `"<plugin-id>:<key>"`; rebuilt on every plugin (re)load.
    plugin_setting_fields: HashMap<String, Entity<TextField>>,
    /// Recently closed tabs, most recent last: (path, title) so a
    /// reopen survives index shifts from deletes. Session state.
    closed_tabs: Vec<(Option<PathBuf>, String)>,
}

use diff_view::{DiffDisplayRow, DiffNoticeTone, DiffRow, DiffViewMode};

#[derive(Clone, Debug)]
struct VersionHistoryState {
    _note: usize,
    title: String,
    path: std::path::PathBuf,
    commits: Vec<crate::git::FileCommit>,
    selected: Option<usize>,
    /// No raw diff string is kept: parsed rows (Arc-shared with the
    /// display rows) are the only copy.
    rows: Vec<DiffRow>,
    /// A load-more page is in flight.
    loading_more: bool,
    /// `None` until the first background probe lands.
    is_repo: Option<bool>,
    commit_scroll: gpui::UniformListScrollHandle,
    display: Vec<DiffDisplayRow>,
    mode: DiffViewMode,
    loading: bool,
    show_commits: bool,
    scanned_commits: usize,
    total_commits: Option<usize>,
    progress_label: String,
    additions: usize,
    deletions: usize,
}

impl NotesApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Read global state before anything can persist over it: the
        // first theme install below must already carry the saved
        // custom overrides, radius and font size.
        let initial_global = crate::vault_config::load_global();
        let mut initial_custom = initial_global.custom_theme.clone();
        initial_custom.sanitize();
        let mut initial_saved = initial_global.saved_themes.clone();
        for saved in &mut initial_saved {
            saved.sanitize();
        }
        let search = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Search…  (tag:  path:  /regex/)")
                .with_key_context(SEARCH_CONTEXT)
        });
        cx.subscribe(&search, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                this.filter = field.read(cx).content().to_string();
                this.search_cursor = 0;
                cx.notify();
            }
        })
        .detach();
        let workspace_name_field =
            cx.new(|cx| TextField::new(cx).with_placeholder("Workspace name…"));
        let graph_filter = cx.new(|cx| TextField::new(cx).with_placeholder("Filter notes…"));
        cx.subscribe(&graph_filter, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let query = field.read(cx).content().to_string();
                this.graph_filter_changed(query, cx);
            }
        })
        .detach();
        let palette = crate::commands::PaletteState::new(cx);
        cx.subscribe(&palette.query, |this, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                this.palette.active = 0;
                cx.notify();
            }
        })
        .detach();
        let icon_picker =
            cx.new(|cx| ui::icon_picker::IconPicker::new(ui::icons::CATEGORIES, None, cx));
        cx.subscribe(&icon_picker, |this, _, event, cx| match event {
            ui::icon_picker::IconPickerEvent::Picked(name) => {
                let name = name.to_string();
                this.apply_icon_pick(&name, cx);
            }
            ui::icon_picker::IconPickerEvent::Dismissed => {
                this.close_icon_picker(cx);
            }
        })
        .detach();
        let terminal = crate::terminal_panel::TerminalPanel::new(cx);
        let find = crate::find_replace::FindState::new(cx);
        cx.subscribe(&find.query, |this, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                this.find_query_changed(cx);
            }
        })
        .detach();
        let capture = crate::quick_capture::CaptureState::new(cx);
        // Unique-note settings fields write through on every change.
        for field in [&capture.unique_format, &capture.unique_folder] {
            cx.subscribe(field, |this, _, event, cx| {
                if let FieldEvent::Changed(_) = event {
                    this.unique_fields_changed(cx);
                }
            })
            .detach();
        }
        // Quit cannot be cancelled in GPUI, so this is a flush, not a guard:
        // every path-backed dirty note is written synchronously before the
        // app exits. Notes with no file yet (or whose write fails) cannot be
        // saved here; they stay in the crash-recovery file and are restored
        // on the next launch instead of being lost. The flush itself is
        // skipped only when the user explicitly confirmed discarding
        // unsaved changes, and then the recovery sync below clears those
        // buffers too, so a deliberate discard is not resurrected.
        cx.on_app_quit(|this, cx| {
            if !this.discard_on_quit {
                this.save_all_dirty(cx);
            }
            this.sync_recovery_now(cx);
            async {}
        })
        .detach();

        // Pasted/dropped pictures are stored in the vault (see
        // `attachments.rs`); without this the editor has nowhere to put
        // screenshot bytes and drops them.
        crate::attachments::install(cx);
        let attachments_field =
            cx.new(|cx| TextField::new(cx).with_placeholder(crate::attachments::DEFAULT_FOLDER));
        cx.subscribe(&attachments_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                // Restore sets the setting before the field, so an equal
                // value is the restore echoing back, not a user edit —
                // persisting then would clobber state mid-restore.
                if value != this.settings.attachments_folder {
                    this.attachments_folder = Some(value.clone());
                    this.settings.attachments_folder = value;
                    this.refresh_attachment_targets(cx);
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();

        // Drawings folder settings field, same write-through pattern.
        let drawings_field =
            cx.new(|cx| TextField::new(cx).with_placeholder(crate::excalidraw::DEFAULT_FOLDER));
        cx.subscribe(&drawings_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                if value != this.settings.drawings_folder {
                    this.settings.drawings_folder = value;
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();

        // Templates folder + periodic-note settings fields. Editing any
        // of them writes through to the per-vault config immediately
        // (persist_state); restore sets the config before the field
        // contents, so the change echo compares equal and is a no-op.
        let templates_field =
            cx.new(|cx| TextField::new(cx).with_placeholder(crate::templates::DEFAULT_FOLDER));
        templates_field.update(cx, |field, cx| {
            field.set_content(crate::templates::DEFAULT_FOLDER, cx)
        });
        cx.subscribe(&templates_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                if value != this.templates_folder {
                    this.templates_folder = value;
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();
        // Theme-editor colour pickers. Dragging one writes the exact
        // colour through immediately (live preview + persist).
        let picker_color = |slot: crate::themes::ColorSlot| {
            initial_custom
                .color(slot)
                .and_then(crate::themes::parse_hex)
                .unwrap_or_else(|| match slot {
                    crate::themes::ColorSlot::Accent => gpui::hsla(0.72, 0.65, 0.72, 1.0),
                    crate::themes::ColorSlot::Background => gpui::hsla(0.0, 0.0, 0.12, 1.0),
                    crate::themes::ColorSlot::Text => gpui::hsla(0.0, 0.0, 0.92, 1.0),
                })
        };
        let theme_pickers: [Entity<ui::color::ColorPicker>; 3] =
            crate::themes::ColorSlot::ALL.map(|slot| {
                let picker =
                    cx.new(|cx| ui::color::ColorPicker::new(picker_color(slot), false, cx));
                cx.subscribe(&picker, move |this, _, event, cx| {
                    let ui::color::ColorPickerEvent::Changed(color) = event;
                    this.set_custom_color(slot, Some(crate::themes::to_hex(*color)), cx);
                })
                .detach();
                picker
            });
        let theme_name_field = cx.new(|cx| TextField::new(cx).with_placeholder("Theme name"));
        if let Some(active) = &initial_global.active_custom_theme {
            let active = active.clone();
            theme_name_field.update(cx, |field, cx| field.set_content(active, cx));
        }
        let mut periodic_fields = Vec::new();
        for period in crate::periodic::Period::ALL {
            for kind in [
                crate::periodic::PeriodField::Folder,
                crate::periodic::PeriodField::Format,
            ] {
                let placeholder = match kind {
                    crate::periodic::PeriodField::Folder => "(vault root)",
                    crate::periodic::PeriodField::Format => period.default_format(),
                };
                let field = cx.new(|cx| TextField::new(cx).with_placeholder(placeholder));
                cx.subscribe(&field, move |this, field, event, cx| {
                    if let FieldEvent::Changed(_) = event {
                        let value = field.read(cx).content().to_string();
                        if value != this.periodic.get(period).field(kind) {
                            this.periodic.get_mut(period).set_field(kind, value);
                            this.persist_state(cx);
                            cx.notify();
                        }
                    }
                })
                .detach();
                periodic_fields.push((period, kind, field));
            }
        }
        // Placeholder comboboxes; rebuilt with the real template list
        // on vault restore and when the Templates settings tab shows.
        let periodic_template_boxes = crate::periodic::Period::ALL
            .into_iter()
            .map(|period| {
                (
                    period,
                    cx.new(|cx| ui::combobox::Combobox::new(vec!["(none)".into()], "Template", cx)),
                )
            })
            .collect();

        let mut this = Self {
            notes: Vec::new(),
            folders: Vec::new(),
            attachments: Vec::new(),
            attachment_preview: None,
            attachments_field,
            drawings_field,
            vault_path: None,
            vault_name: "No vault opened".into(),
            recent_vaults: Vec::new(),
            attachments_folder: None,
            expanded: HashSet::new(),
            open: HashMap::new(),
            tabs: Strip::new(),
            split: None,
            split_editor: None,
            pane_close_guard_armed: false,
            workspaces: Vec::new(),
            active_workspace: None,
            workspace_switcher_open: false,
            workspace_name_field,
            workspace_focus_next: false,
            dirty: HashSet::new(),
            save_error: None,
            autosave: Autosave::default(),
            autosave_task: None,
            save_status: None,
            close_guard_armed: None,
            window_close_guard_armed: false,
            discard_on_quit: false,
            window_close_hook_installed: false,
            bookmarked: HashSet::new(),
            history: Vec::new(),
            history_at: 0,
            left_open: true,
            right_open: true,
            left_view: LeftView::Files,
            right_tab: RightTab::Outline,
            left_width: 342.0,
            right_width: 250.0,
            search,
            filter: String::new(),
            search_engine: std::cell::RefCell::new(crate::search::SearchEngine::default()),
            search_cursor: 0,
            sort_alpha: false,
            drag: DragState::default(),
            reorder: Reorder::new(),
            reorder_other: Reorder::new(),
            painter: Painter::of(cx),
            tree_focus: cx.focus_handle(),
            tree_cursor: 0,
            pending_focus: None,
            focus_search_next: false,
            window_title: "MindVault".into(),
            // Respect an appearance mode that has already been set (e.g. by ui::init
            // in the shot example via SHOT_APPEARANCE). Do not force-install a theme
            // so the host-controlled mode is preserved.
            theme_name: {
                let shot = std::env::var("SHOT_APPEARANCE").ok();
                shot.as_deref()
                    .and_then(|v| {
                        if v == "light" {
                            Some("DBDelve Light")
                        } else if v == "dark" {
                            Some("DBDelve Dark")
                        } else {
                            None
                        }
                    })
                    .unwrap_or("DBDelve Dark")
            },
            custom_theme: initial_custom,
            saved_themes: initial_saved,
            active_custom_theme: initial_global.active_custom_theme.clone(),
            theme_pickers,
            theme_name_field,
            theme_open_slot: None,
            theme_message: None,
            settings: crate::settings::SettingsState::default(),
            pdf_export: crate::pdf_export::PdfExportState::new(cx),
            mermaid_viewer: None,
            mermaid_viewer_zoom: 1.0,
            mermaid_viewer_pan: gpui::Point::default(),
            mermaid_viewer_drag: None,
            explorer_menu: ContextMenu::default(),
            editor_menu: ContextMenu::default(),
            tabs_menu: ContextMenu::default(),
            file_list_scroll: gpui::UniformListScrollHandle::default(),
            readable_line_length: false,
            notice: None,
            help_open: false,
            git_status: crate::git::GitStatusMap::default(),
            git_status_generation: 0,
            git_status_loading: false,
            git_status_pending: false,
            git_panel: crate::git_panel::GitPanelState::new(cx),
            watcher: None,
            watcher_generation: 0,
            own_writes: crate::watcher::OwnWrites::default(),
            disk_hashes: HashMap::new(),
            conflicts: HashSet::new(),
            missing: HashSet::new(),
            watcher_status: None,
            version_history: None,
            history_tab_active: false,
            pending_delete: None,
            index: crate::vault_index::VaultIndex::default(),
            index_generation: 0,
            index_building: false,
            index_pending: HashSet::new(),
            vault_truncation: None,
            watcher_queue: std::collections::VecDeque::new(),
            backlinks_count_cache: std::cell::RefCell::new(None),
            status_message: None,
            snapshot_browser: None,
            recovery_last_sync: None,
            recovery_task: None,
            selected_tag: None,
            collapsed_tags: HashSet::new(),
            prop_edit: None,
            prop_add: None,
            focus_prop_next: false,
            graph: None,
            graph_settings: crate::graph::GraphSettings::default(),
            linter: crate::linter::LinterConfig::default(),
            lint_suppressed: HashSet::new(),
            base_pane: None,
            canvas_pane: None,
            canvas_autosave_task: None,
            focus_canvas_next: false,
            drawing_pane: None,
            drawing_autosave_task: None,
            focus_drawing_next: false,
            drawing_markdown_bypass: false,
            canvas_menu: ContextMenu::default(),
            canvas_menu_key: None,
            pending_canvas_menu: None,
            kanban: None,
            graph_filter,
            palette_open: false,
            palette,
            find,
            hotkey_overrides: crate::commands::Overrides::new(),
            pinned_commands: Vec::new(),
            capturing_command: None,
            hotkey_message: None,
            templates_folder: crate::templates::DEFAULT_FOLDER.to_string(),
            templates_field,
            periodic: crate::periodic::PeriodicConfig::default(),
            periodic_fields,
            periodic_template_boxes,
            calendar: crate::calendar_view::CalendarState::default(),
            template_picker_open: false,
            templater_allow_execution: false,
            template_prompt: None,
            last_period: None,
            capture,
            persist_ready: false,
            restoring_state: false,
            task_dialog: None,
            links_cache: std::cell::RefCell::new(None),
            perf: crate::perf::PerfOverlay::new(cx),
            tree_cache: std::cell::RefCell::new(None),
            tags_cache: std::cell::RefCell::new(None),
            status_counts: std::cell::RefCell::new(None),
            file_icons: crate::iconize::IconMap::new(),
            note_folds: crate::folding::FoldMap::new(),
            icon_picker,
            icon_target: None,
            icon_cache: std::cell::RefCell::new(std::collections::HashMap::new()),
            terminal,
            plugins: crate::plugins::PluginHost::default(),
            plugin_settings: crate::plugins::PluginVaultSettings::default(),
            plugin_setting_fields: HashMap::new(),
            closed_tabs: Vec::new(),
        };
        // PDF export numeric fields write through on every change,
        // like every other setting; the restore echo is swallowed by
        // the `restoring_state` guard in `persist_state`.
        for field in [
            this.pdf_export.font_size.clone(),
            this.pdf_export.line_height.clone(),
            this.pdf_export.margin_top.clone(),
            this.pdf_export.margin_right.clone(),
            this.pdf_export.margin_bottom.clone(),
            this.pdf_export.margin_left.clone(),
        ] {
            cx.subscribe(&field, |this, _, event, cx| {
                if let FieldEvent::Changed(_) = event {
                    this.persist_state(cx);
                }
            })
            .detach();
        }
        let handle = cx.entity().downgrade();
        let wikilink_handle = handle.clone();
        markdown::fence::mermaid::set_viewer(cx, move |code, _, cx| {
            if let Some(app) = handle.upgrade() {
                app.update(cx, |this, cx| {
                    this.mermaid_viewer = Some(code);
                    this.mermaid_viewer_zoom = 1.0;
                    this.mermaid_viewer_pan = gpui::Point::default();
                    this.mermaid_viewer_drag = None;
                    cx.notify();
                });
            }
        });
        // Wikilink clicks and the `[[` popup reach this app through here.
        // The ```tasks fence renderer, which claims the one
        // block-renderer slot and chains dataview to dataview.rs;
        // other languages paint as code.
        crate::tasks::install(wikilink_handle.clone(), cx);
        crate::wikilinks::install(wikilink_handle, cx);
        // While Settings → Hotkeys is capturing a chord, keystrokes are
        // intercepted before any binding can fire them (rebinding Ctrl+S
        // must not save). Inert the rest of the time.
        let capture_handle = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event, _window, cx| {
            if let Some(app) = capture_handle.upgrade() {
                let consumed =
                    app.update(cx, |this, cx| this.capture_keystroke(&event.keystroke, cx));
                if consumed {
                    cx.stop_propagation();
                }
            }
        })
        .detach();
        // Only install a theme if we didn't just set one from SHOT_APPEARANCE.
        // If SHOT_APPEARANCE was set, the host (shot example) already handled
        // appearance mode via ui::init, and we should not override it.
        let shot_app = std::env::var("SHOT_APPEARANCE").ok();
        if shot_app.is_none() {
            this.settings.glass_opacity = initial_global.glass_opacity.min(100);
            let name = initial_global
                .theme_name
                .as_deref()
                .filter(|name| crate::themes::find_def(name).is_some())
                .unwrap_or("DBDelve Dark")
                .to_string();
            // No persist here: restore below re-reads the global
            // file, and writing defaults over it first would lose
            // the very settings being restored.
            this.install_theme_inner(&name, cx, false);
        }
        let global = crate::vault_config::load_global();
        this.recent_vaults = crate::vault_config::recent_vault_paths(&global);
        // Testing default: the repository's `tenp_vault` when it is checked
        // out beside this crate, otherwise the vault last opened.
        let default_vault = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tenp_vault");
        let vault_path = default_vault.is_dir().then_some(default_vault).or_else(|| {
            global
                .vault_path
                .as_ref()
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
        });
        if let Some(path) = vault_path {
            this.load_vault_from_path_with_restore(path, true, cx);
            if !this.persist_ready {
                // The vault failed to load before its state was
                // restored; still restore the global preferences (and
                // unblock write-through) instead of running on defaults
                // that a later persist would stamp over the real file.
                this.restore_persisted_state(&global, None, cx);
            }
        } else {
            this.restore_persisted_state(&global, None, cx);
            // No vault: still restore any untitled buffers a previous
            // session left in the crash-recovery file.
            this.apply_recovery(cx);
        }
        // Screenshot hooks for the headless shot example (cf. SHOT_APPEARANCE):
        // SHOT_PALETTE=1 opens the command palette, SHOT_HOTKEYS=1 opens
        // Settings on the Hotkeys tab.
        // SHOT_SEARCH=<query> opens the search panel seeded with the
        // query, for the shot example (ranked results + snippets).
        if let Ok(query) = std::env::var("SHOT_SEARCH") {
            this.left_open = true;
            this.left_view = LeftView::Search;
            this.filter = query.clone();
            this.search
                .update(cx, |field, cx| field.set_content(query, cx));
        }
        if std::env::var_os("SHOT_PALETTE").is_some() {
            this.palette_open = true;
        }
        if std::env::var_os("SHOT_HOTKEYS").is_some() {
            this.settings.open = true;
            this.settings.tab = crate::settings::SettingsTab::Hotkeys;
        }
        // SHOT_MCP=1: Settings → General with the MCP toggles seeded
        // on, so the capability switches photograph without a
        // compositor. Seeded in memory after restore; run the shot
        // against a seeded/temp vault (a later write-through would
        // otherwise persist the seeded toggles).
        if std::env::var_os("SHOT_MCP").is_some() {
            this.settings.open = true;
            this.settings.tab = crate::settings::SettingsTab::General;
            this.settings.mcp_enabled = true;
            this.settings.mcp_allow_write = true;
        }
        // SHOT_LINTER=1: Settings → Linter with a seeded rule set
        // (format-on-save + YAML on) so the toggles photograph
        // without a compositor. In-memory only: nothing persists.
        if std::env::var_os("SHOT_LINTER").is_some() {
            this.settings.open = true;
            this.settings.tab = crate::settings::SettingsTab::Linter;
            this.linter.format_on_save = true;
            this.linter.yaml_title = true;
            this.linter.yaml_date = true;
            this.linter.yaml_tags = true;
            this.linter.heading_capitalization = true;
            this.linter.emphasis_style_enabled = true;
        }
        // SHOT_PLUGINS=1: Settings -> Plugins, for the plugin-host
        // screenshot (seeded vault with the example plugin enabled).
        if std::env::var_os("SHOT_PLUGINS").is_some() {
            this.settings.open = true;
            this.settings.tab = crate::settings::SettingsTab::Plugins;
        }
        // SHOT_THEMES=1: Settings → Appearance with a seeded custom
        // theme (violet accent, slate tint, rounder corners) so the
        // theme editor photographs without a compositor. In-memory
        // only: nothing here persists.
        if std::env::var_os("SHOT_THEMES").is_some() {
            this.seed_theme_editor_shot(cx);
        }
        // SHOT_STATS=1 shows the performance overlay for its screenshot
        // without flipping the persisted toggle.
        if std::env::var_os("SHOT_STATS").is_some() {
            this.settings.show_stats = true;
        }
        // Headless screenshot hook, like SHOT_APPEARANCE: with
        // MINDVAULT_OPEN_QUICK_CAPTURE=1 the capture dialog opens at
        // startup, so `cargo run -p markdown-editor --example shot`
        // can photograph it without a compositor.
        if std::env::var_os("MINDVAULT_OPEN_QUICK_CAPTURE").is_some() {
            this.open_quick_capture(cx);
        }
        // Headless screenshot hook: SHOT_TEMPLATE=<name> inserts that
        // template (by relative name or stem) into the active note,
        // so a template with a prompt photographs its dialog.
        if let Ok(name) = std::env::var("SHOT_TEMPLATE")
            && let Some(vault) = this.vault_path.clone()
            && let Some(template) =
                crate::templates::find_template(&vault, &this.templates_folder, &name)
        {
            this.insert_template(&template.path, cx);
        }
        // SHOT_FIND=<query> opens the find/replace bar seeded with the
        // query (empty value: just open it), for the shot example.
        if let Ok(query) = std::env::var("SHOT_FIND") {
            if !query.is_empty() {
                this.find
                    .query
                    .update(cx, |field, cx| field.set_content(query, cx));
            }
            this.open_find(true, cx);
        }
        if std::env::var_os("MINDVAULT_OPEN_CREATE_TASK").is_some() {
            this.open_create_task(cx);
        }
        // SHOT_TABS=<count>[:<active position>] seeds that many
        // in-memory notes with long titles (every third dirty) as the
        // whole tab strip, active defaulting to the last tab — the
        // tab-overflow stress shot. In-memory only: nothing persists
        // (run against a temp HOME/vault regardless).
        if let Ok(spec) = std::env::var("SHOT_TABS") {
            let (count, active_at) = match spec.split_once(':') {
                Some((count, at)) => (
                    count.parse::<usize>().unwrap_or(0),
                    at.parse::<usize>().ok(),
                ),
                None => (spec.parse::<usize>().unwrap_or(0), None),
            };
            if count > 0 {
                let first = this.notes.len();
                for i in 0..count {
                    let title = format!(
                        "Overflow probe {:02} — a deliberately long note title that must truncate",
                        i + 1
                    );
                    this.notes.push(Note {
                        source: format!("# {title}\n\nTab-overflow stress seed.\n"),
                        title,
                        frontmatter: None,
                        folder: None,
                        path: None,
                    });
                    if i % 3 == 2 {
                        this.dirty.insert(first + i);
                    }
                }
                this.tabs = Strip::from_iter(first..first + count);
                let active = first + active_at.unwrap_or(count - 1).min(count - 1);
                this.tabs.activate(&active);
                this.ensure_open(active, cx);
                this.pending_focus = Some(active);
            }
        }
        // Headless screenshot hook: SHOT_SPLIT=right|down splits the
        // editor and opens another note in the new pane (SHOT_SPLIT=dup
        // keeps the duplicated active note); SHOT_WORKSPACES=1 opens
        // the workspace switcher.
        if let Ok(split) = std::env::var("SHOT_SPLIT") {
            let axis = if split == "down" {
                crate::layout::SplitAxis::Down
            } else {
                crate::layout::SplitAxis::Right
            };
            this.split_pane(axis, cx);
            if split != "dup"
                && let Some(active) = this.active_note()
                && let Some(other) = (0..this.notes.len()).find(|note| *note != active)
            {
                this.show(other, cx);
            }
        }
        if std::env::var_os("SHOT_WORKSPACES").is_some() {
            this.open_workspace_switcher(cx);
        }
        // Headless screenshot hook, like the above:
        // MINDVAULT_OPEN_CANVAS=/path/to/board.canvas opens that canvas
        // at startup so the shot example can photograph the pane.
        if let Some(path) = std::env::var_os("MINDVAULT_OPEN_CANVAS") {
            this.open_canvas_path(PathBuf::from(path), cx);
        }
        // Headless screenshot hook, like the above:
        // MINDVAULT_OPEN_DRAWING=/path/to/Sketch.excalidraw.md opens
        // that drawing at startup so the shot example can photograph it.
        if let Some(path) = std::env::var_os("MINDVAULT_OPEN_DRAWING") {
            this.open_drawing_path(PathBuf::from(path), cx);
        }
        // SHOT_GRAPH=global|local opens the graph pane (controls panel
        // shown, tag + attachment nodes on, labels forced visible) so
        // the shot example can photograph labels/groups/legend.
        // In-memory only: nothing here persists.
        if let Ok(mode) = std::env::var("SHOT_GRAPH") {
            this.graph_settings.show_tags = true;
            this.graph_settings.show_attachments = true;
            this.graph_settings.label_fade = 0.0;
            let mode = if mode == "local" {
                crate::graph_view::GraphMode::Local
            } else {
                crate::graph_view::GraphMode::Global
            };
            this.open_graph(mode, cx);
            if let Some(state) = &mut this.graph {
                state.show_controls = true;
            }
        }
        // Headless screenshot hook, like the above:
        // MINDVAULT_OPEN_KANBAN=/path/to/board.md opens that board.
        if let Some(path) = std::env::var_os("MINDVAULT_OPEN_KANBAN") {
            this.kanban_seed_path(PathBuf::from(path), cx);
        } else {
            // A restored active note that is a board opens as one.
            this.kanban_sync(cx);
        }
        // Headless screenshot hook, like the above:
        // MINDVAULT_OPEN_BASE=/path/to/Books.base opens that base.
        if let Some(path) = std::env::var_os("MINDVAULT_OPEN_BASE") {
            this.open_base_path(PathBuf::from(path), cx);
        }
        // SHOT_ICONIZE=1 seeds explorer icons in memory only (never
        // persisted) so the shot example can photograph them.
        if std::env::var_os("SHOT_ICONIZE").is_some() {
            this.seed_iconize_shot();
        }
        // SHOT_TERMINAL=1 opens the terminal panel (spawning a shell
        // in the vault) without persisting the open state;
        // SHOT_TERMINAL_CMD is typed into it.
        // SHOT_GIT=1 opens the Git panel (SHOT_GIT=commit also opens
        // the commit dialog) against the seeded vault, like SHOT_MCP.
        if let Ok(mode) = std::env::var("SHOT_GIT") {
            this.show_git_panel(cx);
            if mode == "commit" {
                this.open_git_commit_dialog(cx);
            }
        }
        if std::env::var_os("SHOT_TERMINAL").is_some() {
            this.terminal.open = true;
            this.ensure_terminal_tab(cx);
            if let Ok(command) = std::env::var("SHOT_TERMINAL_CMD") {
                this.terminal_type(&format!("{command}\r"));
            }
        }
        // Scenario-audit hooks (Wave 6): SHOT_HISTORY=1 opens version
        // history for the active (else first) note; SHOT_TAGS=1
        // opens the tags panel; SHOT_SETTINGS=1 opens Settings.
        // (SHOT_SEARCH is handled with the earlier hooks above.)
        if std::env::var_os("SHOT_HISTORY").is_some()
            && let Some(note) =
                this.active_note()
                    .or(if this.notes.is_empty() { None } else { Some(0) })
        {
            this.open_version_history_for_note(note, cx);
        }
        if std::env::var_os("SHOT_TAGS").is_some() {
            // Direct assignment, like the other SHOT_* hooks:
            // show_in_left would persist the seeded view.
            this.left_open = true;
            this.left_view = LeftView::Tags;
        }
        if std::env::var_os("SHOT_SETTINGS").is_some() {
            this.settings.open = true;
        }
        // SHOT_FOLDING=1 seeds an in-memory note with a folded heading
        // section and a folded list, indent guides on, caret on the
        // first heading so its chevron shows. In-memory only: the note
        // has no path, so its folds persist nowhere.
        if std::env::var_os("SHOT_FOLDING").is_some() {
            let source = "# Project Atlas\n\nAn overview paragraph that stays visible.\n\n## Research\n\nHidden research notes under a folded heading.\n\n### Sources\n\nHidden sources too.\n\n## Plan\n\n- Kickoff\n  - Book the venue\n    - Compare three halls\n    - Check capacity\n  - Send invitations\n- Build\n  - Prototype\n    - Wireframe the editor\n    - Fold the long sections\n  - Review\n- Ship\n\n## Notes\n\nVisible closing notes.\n";
            let note = this.notes.len();
            this.notes.push(Note {
                source: source.to_string(),
                title: "Project Atlas".to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            this.tabs = Strip::from_iter([note]);
            this.ensure_open(note, cx);
            this.pending_focus = Some(note);
            if let Some(open) = this.open.get(&note) {
                let editor = open.editor.clone();
                editor.update(cx, |editor, cx| {
                    // Fold "Research" (block 2) and "Build" (the list
                    // item whose children carry the indent guides).
                    let blocks = editor.doc().blocks.clone();
                    let roots: Vec<usize> = blocks
                        .iter()
                        .enumerate()
                        .filter(|(_, block)| {
                            block
                                .text_at(markdown::Part::Body)
                                .is_some_and(|text| {
                                    text.text == "Research" || text.text == "Build"
                                })
                        })
                        .map(|(ix, _)| ix)
                        .collect();
                    editor.set_folded_blocks(roots, cx);
                    editor.select(
                        markdown::Selection::at(markdown::Cursor::new(
                            0,
                            markdown::Part::Body,
                            0,
                        )),
                        cx,
                    );
                });
            }
        }
        this
    }

    /// Bind the app's chords. Called once at startup, before the first window.
    ///
    /// Written per platform rather than with `secondary-`: the static
    /// `KeyBinding::new` parses without an OS, so only the concrete modifier
    /// is a valid chord there.
    pub fn init(cx: &mut App) {
        tree::init(cx);
        // Canvas key bindings; after `editor::init` (the host's job,
        // done before this in both main and the shot example), as the
        // canvas binds escape over the editor's own.
        canvas::init(cx);
        // Command chords come from the registry plus the persisted
        // overrides, so a rebind survives restart without a second list.
        let global = crate::vault_config::load_global();
        crate::commands::bind_all(
            cx,
            &crate::commands::clean_overrides(&global.hotkey_overrides),
        );
        cx.bind_keys([
            KeyBinding::new("enter", OpenSearchResult, Some(SEARCH_CONTEXT)),
            KeyBinding::new("down", SearchNextResult, Some(SEARCH_CONTEXT)),
            KeyBinding::new("up", SearchPreviousResult, Some(SEARCH_CONTEXT)),
            KeyBinding::new("enter", CommitProperty, Some(PROPERTY_CONTEXT)),
            KeyBinding::new("escape", CancelProperty, Some(PROPERTY_CONTEXT)),
            KeyBinding::new(
                "enter",
                crate::kanban::CommitKanbanEdit,
                Some(crate::kanban::KANBAN_CONTEXT),
            ),
            KeyBinding::new(
                "escape",
                crate::kanban::CancelKanbanEdit,
                Some(crate::kanban::KANBAN_CONTEXT),
            ),
            KeyBinding::new("escape", CloseSettings, None),
            // The find bar's fields: Enter steps, Shift+Enter steps
            // back, Escape closes — only while a find field is focused.
            KeyBinding::new(
                "enter",
                crate::find_replace::FindNext,
                Some(crate::find_replace::FIND_CONTEXT),
            ),
            KeyBinding::new(
                "shift-enter",
                crate::find_replace::FindPrevious,
                Some(crate::find_replace::FIND_CONTEXT),
            ),
            KeyBinding::new(
                "escape",
                crate::find_replace::CloseFind,
                Some(crate::find_replace::FIND_CONTEXT),
            ),
            #[cfg(target_os = "macos")]
            KeyBinding::new(
                "cmd-enter",
                SubmitCapture,
                Some(crate::quick_capture::CAPTURE_CONTEXT),
            ),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new(
                "ctrl-enter",
                SubmitCapture,
                Some(crate::quick_capture::CAPTURE_CONTEXT),
            ),
            // The template prompt field: Enter answers the question.
            KeyBinding::new(
                "enter",
                SubmitTemplatePrompt,
                Some(crate::templater::PROMPT_CONTEXT),
            ),
        ]);
    }

    // ---- settings --------------------------------------------------------

    pub(crate) fn painter(&self) -> Painter {
        self.painter
    }

    pub(crate) fn settings(&self) -> &crate::settings::SettingsState {
        &self.settings
    }

    pub(crate) fn settings_mut(&mut self) -> &mut crate::settings::SettingsState {
        &mut self.settings
    }

    pub(crate) fn theme_name(&self) -> &'static str {
        self.theme_name
    }

    pub(crate) fn custom_theme(&self) -> &crate::themes::CustomTheme {
        &self.custom_theme
    }

    pub(crate) fn saved_themes(&self) -> &[crate::themes::CustomTheme] {
        &self.saved_themes
    }

    pub(crate) fn active_custom_theme(&self) -> Option<&str> {
        self.active_custom_theme.as_deref()
    }

    pub(crate) fn theme_message(&self) -> Option<&str> {
        self.theme_message.as_deref()
    }

    pub(crate) fn theme_name_field(&self) -> Entity<TextField> {
        self.theme_name_field.clone()
    }

    pub(crate) fn theme_picker(
        &self,
        slot: crate::themes::ColorSlot,
    ) -> Entity<ui::color::ColorPicker> {
        self.theme_pickers[slot as usize].clone()
    }

    pub(crate) fn theme_open_slot(&self) -> Option<crate::themes::ColorSlot> {
        self.theme_open_slot
    }

    pub(crate) fn vault_name(&self) -> &str {
        &self.vault_name
    }

    pub(crate) fn vault_path(&self) -> Option<&Path> {
        self.vault_path.as_deref()
    }

    pub(crate) fn recent_vaults(&self) -> &[PathBuf] {
        &self.recent_vaults
    }

    /// Open the vault switcher (Settings → General, vault list).
    pub(crate) fn open_vault_switcher(&mut self, cx: &mut Context<Self>) {
        self.settings.open = true;
        self.settings.tab = crate::settings::SettingsTab::General;
        cx.notify();
    }

    /// Switch to another vault from the switcher. Reuses the normal
    /// vault-load path, which flushes dirty notes first and aborts the
    /// switch (with a status-bar reason) if any cannot be saved.
    pub(crate) fn switch_to_vault(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.vault_path.as_deref() == Some(path.as_path()) {
            self.settings.open = false;
            cx.notify();
            return;
        }
        if !path.is_dir() {
            self.show_notice(
                format!("Vault folder no longer exists: {}", path.display()),
                cx,
            );
            return;
        }
        self.settings.open = false;
        self.load_vault_from_path(path, cx);
    }

    /// Open the folder picker to add/switch to another vault.
    pub(crate) fn open_another_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.open = false;
        self.open_vault_picker(window, cx);
    }

    /// Forget a recent vault (the folder itself is untouched).
    pub(crate) fn remove_recent_vault(&mut self, path: &Path, cx: &mut Context<Self>) {
        let mut recents: Vec<String> = self
            .recent_vaults
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        crate::vault_config::remove_recent(&mut recents, path);
        self.recent_vaults = recents.iter().map(PathBuf::from).collect();
        self.persist_state(cx);
        cx.notify();
    }

    // ---- leak-check harness (examples/leak_check.rs) -------------------
    // Doc-hidden and only used by the harness; they drive the real
    // show/close paths so the numbers are the real app paths, not a model.

    #[doc(hidden)]
    pub fn leak_check_open_all(&mut self, cx: &mut Context<Self>) {
        for note in 0..self.notes.len() {
            self.show(note, cx);
        }
    }

    #[doc(hidden)]
    pub fn leak_check_close_all(&mut self, cx: &mut Context<Self>) {
        let tabs: Vec<usize> = self.tabs.tabs().to_vec();
        for note in tabs {
            self.close(note, cx);
        }
    }

    /// One soak cycle (examples/leak_check.rs `--soak-minutes` /
    /// `--cycles`): open a rotating window of notes as tabs, toggle a
    /// marker line in the active note through the real document-edit
    /// path (undo step + dirty + autosave-on-close), run a search,
    /// close the oldest tabs back down, and every tenth cycle leave
    /// the global graph open so the harness's next draw paints it
    /// (the following cycle's `show` leaves it, as navigation does).
    /// Content oscillates instead of growing, so retained-source
    /// growth over a soak is the app's, not the fixture's.
    #[doc(hidden)]
    pub fn leak_check_cycle(&mut self, cycle: usize, cx: &mut Context<Self>) {
        if self.notes.is_empty() {
            return;
        }
        let count = self.notes.len();
        for k in 0..3 {
            self.show((cycle * 3 + k) % count, cx);
        }
        if let Some(note) = self.active_note()
            && let Some(open) = self.open.get(&note)
        {
            let document = open.document.clone();
            let (revision, current) = {
                let document = document.read(cx);
                (document.revision(), document.source())
            };
            const MARKER: &str = "\nsoak-marker\n";
            let next = match current.strip_suffix(MARKER) {
                Some(stripped) => stripped.to_string(),
                None => format!("{current}{MARKER}"),
            };
            if let Some(edit) = editor::SourceEdit::between(&current, &next) {
                let _ = document.update(cx, |document, cx| document.apply(revision, &[edit], cx));
            }
        }
        // Search through the real engine path (sync + query), rotating
        // terms so result sets differ per cycle.
        const TERMS: [&str; 4] = ["quick", "vault index", "tag:perf", "Note"];
        self.filter = TERMS[cycle % TERMS.len()].to_string();
        let _ = self.search_results();
        self.filter.clear();
        // Tab churn: keep at most six tabs, closing oldest first
        // (dirty ones save on close, autosave being on).
        while self.tabs.tabs().len() > 6 {
            let Some(&oldest) = self
                .tabs
                .tabs()
                .iter()
                .find(|&&note| Some(note) != self.active_note())
            else {
                break;
            };
            let before = self.tabs.tabs().len();
            self.close(oldest, cx);
            if self.tabs.tabs().len() >= before {
                break; // close was guarded; do not spin
            }
        }
        if cycle % 10 == 9 {
            self.open_graph(crate::graph_view::GraphMode::Global, cx);
        }
    }

    #[doc(hidden)]
    pub fn leak_check_counts(&self, cx: &App) -> crate::perf::LeakCheckCounts {
        crate::perf::LeakCheckCounts {
            notes: self.notes.len(),
            open: self.open.len(),
            tabs: self.tabs.tabs().len(),
            retained_source_bytes: self
                .notes
                .iter()
                .enumerate()
                .filter(|(index, _)| !self.open.contains_key(index))
                .map(|(_, note)| {
                    note.source.len() + note.frontmatter.as_deref().map_or(0, str::len)
                })
                .sum(),
            history: self.history.len(),
            attachment_targets: crate::attachments::target_count(cx),
            undo_depth: self
                .open
                .values()
                .map(|open| {
                    let (undo, redo) = open.document.read(cx).undo_depth();
                    undo + redo
                })
                .sum(),
            disk_hashes: self.disk_hashes.len(),
            icon_cache: self.icon_cache.borrow().len(),
        }
    }

    pub(crate) fn readable_line_length(&self) -> bool {
        self.readable_line_length
    }

    pub(crate) fn toggle_readable_line_length(&mut self, cx: &mut Context<Self>) {
        self.readable_line_length = !self.readable_line_length;
        self.persist_state(cx);
        cx.notify();
    }

    /// The fold settings every editor paints with, from the Settings
    /// toggles.
    fn fold_settings(&self) -> editor::FoldSettings {
        editor::FoldSettings {
            options: markdown::FoldOptions {
                heading: self.settings.fold_heading,
                indent: self.settings.fold_indent,
            },
            indent_guides: self.settings.show_indent_guides,
        }
    }

    /// Push the fold settings into every open editor (both panes).
    fn apply_fold_settings(&mut self, cx: &mut Context<Self>) {
        let settings = self.fold_settings();
        let editors: Vec<Entity<Editor>> = self
            .open
            .values()
            .map(|open| open.editor.clone())
            .chain(
                self.split_editor
                    .iter()
                    .map(|(_, open)| open.editor.clone()),
            )
            .collect();
        for editor in editors {
            editor.update(cx, |editor, cx| editor.set_fold_settings(settings, cx));
        }
    }

    /// Settings → Editor "Fold heading", written through immediately
    /// like every other toggle, and applied to open editors at once.
    pub(crate) fn toggle_fold_heading(&mut self, cx: &mut Context<Self>) {
        self.settings.fold_heading = !self.settings.fold_heading;
        self.apply_fold_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Settings → Editor "Fold indent".
    pub(crate) fn toggle_fold_indent(&mut self, cx: &mut Context<Self>) {
        self.settings.fold_indent = !self.settings.fold_indent;
        self.apply_fold_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Settings → Editor "Show indentation guides".
    pub(crate) fn toggle_indent_guides(&mut self, cx: &mut Context<Self>) {
        self.settings.show_indent_guides = !self.settings.show_indent_guides;
        self.apply_fold_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// A note's folds changed in its editor: capture them into the
    /// per-note map and write through. Notes without a file have
    /// nowhere to persist to; their folds live in the editor only.
    fn note_folds_changed(
        &mut self,
        note: usize,
        editor: &Entity<Editor>,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.notes.get(note).and_then(|note| note.path.clone()) else {
            return;
        };
        let folds = crate::folding::capture(editor.read(cx));
        let key = match self.vault_path.as_deref() {
            Some(vault) => crate::vault_config::relativize(vault, &path),
            None => path.to_string_lossy().to_string(),
        };
        if folds.is_empty() {
            self.note_folds.remove(&key);
        } else {
            self.note_folds.insert(key, folds);
        }
        self.persist_state(cx);
    }

    /// The persisted folds for a note, by vault-relative path (legacy
    /// absolute keys still resolve).
    fn persisted_folds(&self, note: usize) -> Vec<crate::folding::PersistedFold> {
        let Some(path) = self.notes.get(note).and_then(|note| note.path.as_deref()) else {
            return Vec::new();
        };
        let relative = match self.vault_path.as_deref() {
            Some(vault) => crate::vault_config::relativize(vault, path),
            None => path.to_string_lossy().to_string(),
        };
        self.note_folds
            .get(&relative)
            .or_else(|| self.note_folds.get(&path.to_string_lossy().to_string()))
            .cloned()
            .unwrap_or_default()
    }

    /// Follow a note/folder rename so its folds move with it.
    fn folds_renamed(&mut self, from: &Path, to: &Path) {
        let Some(vault) = self.vault_path.as_deref() else {
            return;
        };
        let from = crate::vault_config::relativize(vault, from);
        let to = crate::vault_config::relativize(vault, to);
        crate::folding::rename_prefix(&mut self.note_folds, &from, &to);
    }

    /// Run a fold command on the active editor, Obsidian's five:
    /// toggle / fold all / unfold all / fold more / fold less.
    fn fold_command(&mut self, command: &str, cx: &mut Context<Self>) {
        let Some(open) = self.active_open() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let editor = open.editor.clone();
        editor.update(cx, |editor, cx| match command {
            "toggle-fold" => {
                editor.toggle_fold(cx);
            }
            "fold-all" => editor.fold_all(cx),
            "unfold-all" => editor.unfold_all(cx),
            "fold-more" => {
                editor.fold_more(cx);
            }
            "fold-less" => {
                editor.fold_less(cx);
            }
            _ => {}
        });
        cx.notify();
    }

    /// Flip the developer performance overlay and write it through
    /// to the global state immediately, like every other toggle.
    pub(crate) fn toggle_stats(&mut self, cx: &mut Context<Self>) {
        self.settings.show_stats = !self.settings.show_stats;
        self.persist_state(cx);
        cx.notify();
    }

    /// Search panel: snippet context on/off, written through.
    pub(crate) fn toggle_search_context(&mut self, cx: &mut Context<Self>) {
        self.settings.search_show_context = !self.settings.search_show_context;
        self.persist_state(cx);
        cx.notify();
    }

    /// Search panel: relevance vs title sort, written through.
    pub(crate) fn toggle_search_sort(&mut self, cx: &mut Context<Self>) {
        self.settings.search_sort_title = !self.settings.search_sort_title;
        self.persist_state(cx);
        cx.notify();
    }

    /// Hand the keyboard back to the active editor tab.
    pub(crate) fn refocus_editor(&mut self) {
        self.pending_focus = self.tabs.active().copied();
    }

    /// In-memory Iconize seed for the headless screenshot: a few
    /// coloured icons across folders/notes/attachments, plus one
    /// inheriting folder. Never persisted.
    fn seed_iconize_shot(&mut self) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let seed = [
            ("rocket", Some("#e5484d"), true),
            ("star", Some("#ffb224"), false),
            ("heart", Some("#d6409f"), false),
            ("leaf", Some("#46a758"), false),
            ("music", Some("#8e4ec6"), false),
            ("camera", Some("#0090ff"), false),
        ];
        let mut paths: Vec<PathBuf> = Vec::new();
        paths.extend(
            self.folders
                .iter()
                .filter_map(|folder| folder.path.clone())
                .take(2),
        );
        paths.extend(
            self.notes
                .iter()
                .filter_map(|note| note.path.clone())
                .take(4),
        );
        paths.extend(
            self.attachments
                .iter()
                .map(|attachment| attachment.path.clone())
                .take(1),
        );
        // Expand the seeded folders so inherited icons show.
        for (index, folder) in self.folders.iter().enumerate() {
            if folder
                .path
                .as_ref()
                .is_some_and(|path| paths.contains(path))
            {
                self.expanded.insert(index);
            }
        }
        for (path, (icon, color, inherit)) in paths.iter().zip(seed) {
            if let Some(rel) = crate::iconize::rel_key(&vault, path) {
                self.file_icons.insert(
                    rel,
                    crate::iconize::IconEntry {
                        icon: Some(icon.to_string()),
                        color: color.map(str::to_string),
                        inherit,
                    },
                );
            }
        }
    }

    /// Show an honest status message in the status bar.
    pub(crate) fn show_notice(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some(message.into());
        cx.notify();
    }

    fn open_help(&mut self, cx: &mut Context<Self>) {
        self.help_open = true;
        cx.notify();
    }

    fn close_help(&mut self, cx: &mut Context<Self>) {
        if self.help_open {
            self.help_open = false;
            cx.notify();
        }
    }

    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings.open = true;
        cx.notify();
    }

    pub(crate) fn close_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings.open {
            self.settings.open = false;
            cx.notify();
        }
        self.close_help(cx);
    }

    pub(crate) fn pdf_export_state(&self) -> &crate::pdf_export::PdfExportState {
        &self.pdf_export
    }

    pub(crate) fn pdf_export_state_mut(&mut self) -> &mut crate::pdf_export::PdfExportState {
        &mut self.pdf_export
    }

    pub(crate) fn open_pdf_export(&mut self, cx: &mut Context<Self>) {
        self.pdf_export.open = true;
        self.pdf_export.error = None;
        self.pdf_export.status = None;
        cx.notify();
    }

    pub(crate) fn close_pdf_export(&mut self, cx: &mut Context<Self>) {
        if self.pdf_export.open && !self.pdf_export.exporting {
            self.pdf_export.open = false;
            self.pdf_export.picking_body_font = false;
            self.pdf_export.picking_code_font = false;
            cx.notify();
        }
    }

    fn close_mermaid_viewer(&mut self, cx: &mut Context<Self>) {
        if self.mermaid_viewer.take().is_some() {
            self.mermaid_viewer_zoom = 1.0;
            self.mermaid_viewer_pan = gpui::Point::default();
            self.mermaid_viewer_drag = None;
            cx.notify();
        }
    }

    // ---- commands: palette, hotkeys, ribbon pins -------------------------

    pub(crate) fn hotkey_overrides(&self) -> &crate::commands::Overrides {
        &self.hotkey_overrides
    }

    pub(crate) fn pinned_commands(&self) -> &[String] {
        &self.pinned_commands
    }

    pub(crate) fn capturing_command(&self) -> Option<&'static str> {
        self.capturing_command
    }

    pub(crate) fn hotkey_message(&self) -> Option<&str> {
        self.hotkey_message.as_deref()
    }

    /// Open the palette with a fresh query, keyboard in the field.
    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = true;
        self.palette.active = 0;
        self.palette
            .query
            .update(cx, |field, cx| field.set_content("", cx));
        let handle = self.palette.query.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(crate) fn close_palette(&mut self, cx: &mut Context<Self>) {
        if self.palette_open {
            self.palette_open = false;
            cx.notify();
        }
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open {
            self.close_palette(cx);
        } else {
            self.open_palette(window, cx);
        }
    }

    /// Run a registered command by id. Every id in `commands::COMMANDS`
    /// has an arm here dispatching to the existing app method; an unknown
    /// id says so instead of failing silently.
    pub(crate) fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Plugin commands: `plugin:<plugin-id>:<command-id>` (see
        // `plugins.rs`). The palette and ribbon dispatch through here
        // exactly like built-in commands.
        if let Some(rest) = id.strip_prefix("plugin:") {
            if let Some((plugin_id, command_id)) = rest.split_once(':') {
                let (plugin_id, command_id) = (plugin_id.to_string(), command_id.to_string());
                self.run_plugin_command(&plugin_id, &command_id, cx);
            } else {
                self.show_notice(format!("Unknown command: {id}"), cx);
            }
            return;
        }
        match id {
            "open-command-palette" => self.toggle_palette(window, cx),
            "new-note" => self.add_note(cx),
            "new-folder" => self.add_folder(cx),
            "daily-note" => self.open_daily_note(cx),
            "save-note" => self.save_active(cx),
            "save-all-notes" => {
                let errors = self.save_all_dirty(cx);
                if errors.is_empty() {
                    self.save_status = None;
                    self.refresh_git_status(cx);
                    self.show_notice("All notes saved", cx);
                } else {
                    self.save_status = Some(errors.join("; "));
                    cx.notify();
                }
                self.schedule_recovery_sync(cx);
            }
            "close-tab" => {
                if let Some(note) = self.tabs.active().copied() {
                    self.close(note, cx);
                }
            }
            "close-all-tabs" => {
                for note in self.all_tab_notes() {
                    self.close(note, cx);
                }
            }
            "next-tab" => self.cycle_tab(1, cx),
            "previous-tab" => self.cycle_tab(-1, cx),
            "duplicate-note" => {
                self.with_active_note(cx, |this, note, cx| this.duplicate_note(note, cx))
            }
            "rename-note" => {
                if let Some(note) = self.active_note() {
                    self.prompt_rename_note(note, window, cx);
                } else {
                    self.show_notice("Open a note first", cx);
                }
            }
            "delete-note" => {
                self.with_active_note(cx, |this, note, cx| this.request_delete_note(note, cx))
            }
            "toggle-bookmark" => {
                self.with_active_note(cx, |this, note, cx| this.toggle_bookmark(note, cx))
            }
            "copy-note-path" => {
                self.with_active_note(cx, |this, note, cx| this.copy_note_path(note, cx))
            }
            "reveal-note" => self.with_active_note(cx, |this, note, cx| {
                this.reveal_note_in_system_explorer(note, cx)
            }),
            "open-note-default-app" => {
                self.with_active_note(cx, |this, note, cx| this.open_note_in_default_app(note, cx))
            }
            "merge-note" => {
                if let Some(note) = self.active_note() {
                    self.merge_note_with_picker(note, window, cx);
                } else {
                    self.show_notice("Open a note first", cx);
                }
            }
            "export-pdf" => self.open_pdf_export(cx),
            "version-history" => self.with_active_note(cx, |this, note, cx| {
                this.open_version_history_for_note(note, cx)
            }),
            "file-recovery" => {
                self.with_active_note(cx, |this, note, cx| this.open_snapshot_browser(note, cx))
            }
            "open-vault" => self.open_vault_picker(window, cx),
            "switch-vault" => self.open_vault_switcher(cx),
            "quick-switcher" | "show-search" => self.focus_search(window, cx),
            "show-files" => self.show_in_left(LeftView::Files, cx),
            "show-bookmarks" => self.show_in_left(LeftView::Bookmarks, cx),
            "show-tags" => self.show_in_left(LeftView::Tags, cx),
            "show-outline" => self.show_in_right(RightTab::Outline, cx),
            "show-backlinks" => self.show_in_right(RightTab::Backlinks, cx),
            "show-properties" => self.show_in_right(RightTab::Properties, cx),
            "graph-global" => self.open_graph(crate::graph_view::GraphMode::Global, cx),
            "graph-local" => self.open_graph(crate::graph_view::GraphMode::Local, cx),
            "graph-controls" => self.graph_toggle_controls(cx),
            "graph-animate" => self.graph_animate(cx),
            "graph-fit" => self.graph_fit(cx),
            "new-canvas" => self.create_canvas(cx),
            "new-drawing" => self.create_drawing(cx),
            "open-drawing" => self.open_drawing_command(cx),
            "export-drawing-svg" => self.drawing_export(false, cx),
            "export-drawing-png" => self.drawing_export(true, cx),
            "new-kanban-board" => self.kanban_create_board(cx),
            "toggle-kanban-board" => self.kanban_toggle(cx),
            "open-canvas" => self.open_canvas_command(cx),
            "new-base" => self.create_base(cx),
            "open-base" => self.open_base_command(cx),
            "toggle-left-sidebar" => {
                self.left_open = !self.left_open;
                self.persist_state(cx);
                cx.notify();
            }
            "toggle-right-sidebar" => {
                self.right_open = !self.right_open;
                self.persist_state(cx);
                cx.notify();
            }
            "toggle-source-mode" => self.toggle_source(cx),
            "toggle-readable-line-length" => self.toggle_readable_line_length(cx),
            "go-back" => self.back(cx),
            "go-forward" => self.forward(cx),
            "open-settings" => self.open_settings(cx),
            "open-hotkeys" => {
                self.settings.open = true;
                self.settings.tab = crate::settings::SettingsTab::Hotkeys;
                cx.notify();
            }
            "open-help" => self.open_help(cx),
            "toggle-terminal" => self.toggle_terminal(cx),
            "new-terminal" => self.new_terminal_tab(cx),
            "new-tab" => self.add_note(cx),
            "reopen-closed-tab" => self.reopen_closed_tab(cx),
            "set-icon" => {
                if let Some(note) = self.active_note() {
                    let path = self.note_path(note);
                    let label = self.note_title(note);
                    self.open_icon_picker(path.as_deref(), label, false, window, cx);
                } else {
                    self.show_notice("Open a note first", cx);
                }
            }
            "toggle-performance-overlay" => {
                self.toggle_stats(cx);
                let state = if self.settings.show_stats {
                    "Performance overlay on"
                } else {
                    "Performance overlay off"
                };
                self.show_notice(state, cx);
            }
            "toggle-autosave" => {
                self.toggle_autosave(cx);
                let state = if self.settings.autosave_enabled {
                    "Autosave on"
                } else {
                    "Autosave off"
                };
                self.show_notice(state, cx);
            }
            "toggle-fold" | "fold-all" | "unfold-all" | "fold-more" | "fold-less" => {
                self.fold_command(id, cx)
            }
            "find-in-note" => self.open_find(false, cx),
            "replace-in-note" => self.open_find(true, cx),
            "find-next" => self.find_step(1, cx),
            "find-previous" => self.find_step(-1, cx),
            "quick-capture" => {
                if self.capture.open {
                    self.close_quick_capture(cx);
                } else {
                    self.open_quick_capture(cx);
                }
            }
            "new-unique-note" => match self.create_unique_note(None, cx) {
                Ok(note) => {
                    let title = self.note_title(note);
                    self.show(note, cx);
                    self.show_notice(format!("Created unique note {title}"), cx);
                }
                Err(error) => self.show_notice(error, cx),
            },
            "insert-template" => self.open_template_picker(cx),
            "create-note-from-template" => self.open_template_picker(cx),
            "show-calendar" => self.show_in_left(LeftView::Calendar, cx),
            "weekly-note" => self.open_period_note_current(crate::periodic::Period::Weekly, cx),
            "monthly-note" => self.open_period_note_current(crate::periodic::Period::Monthly, cx),
            "quarterly-note" => {
                self.open_period_note_current(crate::periodic::Period::Quarterly, cx)
            }
            "yearly-note" => self.open_period_note_current(crate::periodic::Period::Yearly, cx),
            "lint-current-file" => self.lint_current_file(cx),
            "lint-vault" => self.lint_vault(cx),
            "show-git-panel" => self.show_git_panel(cx),
            "git-commit" => self.open_git_commit_dialog(cx),
            "git-pull" => {
                self.show_git_panel(cx);
                self.git_pull(cx);
            }
            "git-push" => {
                self.show_git_panel(cx);
                self.git_push(cx);
            }
            "toggle-git-integration" => {
                self.toggle_git_integration(cx);
                let state = if self.settings.git_integration_enabled {
                    "Git integration on"
                } else {
                    "Git integration off"
                };
                self.show_notice(state, cx);
            }
            "create-task" => self.open_create_task(cx),
            "edit-task" => self.open_edit_task_at_cursor(cx),
            "split-right" => self.split_pane(crate::layout::SplitAxis::Right, cx),
            "split-down" => self.split_pane(crate::layout::SplitAxis::Down, cx),
            "close-pane" => self.close_pane(cx),
            "focus-other-pane" => self.focus_other_pane(cx),
            "save-workspace-layout" | "load-workspace-layout" | "manage-workspaces" => {
                self.open_workspace_switcher(cx)
            }
            other => self.show_notice(format!("Unknown command: {other}"), cx),
        }
    }

    fn with_active_note(
        &mut self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, usize, &mut Context<Self>),
    ) {
        match self.active_note() {
            Some(note) => action(self, note, cx),
            None => self.show_notice("Open a note first", cx),
        }
    }

    fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        if (self.canvas_pane.is_some() || self.drawing_pane.is_some()) && !self.leave_panes(cx) {
            return;
        }
        if self.tabs.cycle(step) {
            if let Some(note) = self.tabs.active().copied() {
                self.graph = None;
                self.kanban_sync(cx);
                self.base_pane = None;
                self.pending_focus = Some(note);
                self.persist_state(cx);
            }
            cx.notify();
        }
    }

    /// Ctrl+Shift+T: reopen the most recently closed tab that is not
    /// already open (Obsidian's reopen-closed-tab).
    fn reopen_closed_tab(&mut self, cx: &mut Context<Self>) {
        while let Some((path, title)) = self.closed_tabs.pop() {
            let found = self.notes.iter().position(|note| match &path {
                Some(path) => note.path.as_ref() == Some(path),
                None => note.path.is_none() && note.title == title,
            });
            if let Some(note) = found {
                self.show(note, cx);
                return;
            }
        }
        self.show_notice("No closed tab to reopen", cx);
    }

    // ---- split panes & workspaces ---------------------------------------
    //
    // Two panes, swap model (see `SplitPane`): `tabs` is the focused
    // pane, `split.other` the unfocused one. Every mutation below
    // persists immediately (write-through), so the layout on disk is
    // always the layout on screen. Not yet: nested splits, dragging a
    // tab between panes (ui::docking/ui::drag), stacked tabs.

    /// Every note with a tab in either pane, focused pane first.
    fn all_tab_notes(&self) -> Vec<usize> {
        let mut notes: Vec<usize> = self.tabs.tabs().to_vec();
        if let Some(split) = &self.split {
            for note in split.other.tabs() {
                if !notes.contains(note) {
                    notes.push(*note);
                }
            }
        }
        notes
    }

    fn note_in_other_pane(&self, note: usize) -> bool {
        self.split
            .as_ref()
            .is_some_and(|split| split.other.contains(&note))
    }

    /// The two strips in visual order: (first/left-or-top, second).
    fn visual_strips(&self) -> (Strip<usize>, Option<Strip<usize>>) {
        match &self.split {
            None => (self.tabs.clone(), None),
            Some(split) if split.focused_second => (split.other.clone(), Some(self.tabs.clone())),
            Some(split) => (self.tabs.clone(), Some(split.other.clone())),
        }
    }

    /// Split the editor: the new pane duplicates the active note (as
    /// Obsidian does) and takes focus. Splitting again only changes
    /// the direction — nested panes are not supported yet.
    pub(crate) fn split_pane(&mut self, axis: crate::layout::SplitAxis, cx: &mut Context<Self>) {
        if let Some(split) = &mut self.split {
            if split.axis == axis {
                self.show_notice("Already split — nested panes are not supported yet", cx);
                return;
            }
            split.axis = axis;
            self.persist_state(cx);
            cx.notify();
            return;
        }
        let mut new_pane = Strip::new();
        if let Some(active) = self.tabs.active().copied() {
            self.ensure_open(active, cx);
            new_pane.open(active);
        }
        let other = std::mem::replace(&mut self.tabs, new_pane);
        self.split = Some(SplitPane {
            axis,
            ratio: 0.5,
            focused_second: true,
            other,
        });
        self.graph = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        self.pane_close_guard_armed = false;
        self.pending_focus = self.tabs.active().copied();
        self.ensure_split_editor(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Focus the pane on the given visual side (`true` = right/down).
    fn focus_pane(&mut self, second: bool, cx: &mut Context<Self>) {
        let Some(split) = &mut self.split else {
            return;
        };
        if split.focused_second == second {
            return;
        }
        std::mem::swap(&mut self.tabs, &mut split.other);
        split.focused_second = second;
        self.pane_close_guard_armed = false;
        self.pending_focus = self.tabs.active().copied();
        self.ensure_split_editor(cx);
        self.persist_state(cx);
        cx.notify();
    }

    fn focus_other_pane(&mut self, cx: &mut Context<Self>) {
        match &self.split {
            Some(split) => {
                let second = !split.focused_second;
                self.focus_pane(second, cx);
            }
            None => self.show_notice("No second pane — split right or down first", cx),
        }
    }

    /// Close the pane on the given visual side. Notes that only live
    /// in that pane are committed and dropped, guarded like tab
    /// close when dirty; notes also open in the surviving pane stay.
    fn close_pane_at(&mut self, second: bool, cx: &mut Context<Self>) {
        if self.split.is_none() {
            self.show_notice("Only one pane is open", cx);
            return;
        }
        self.focus_pane(second, cx);
        let Some(split) = &self.split else {
            return;
        };
        let exclusive: Vec<usize> = self
            .tabs
            .tabs()
            .iter()
            .copied()
            .filter(|note| !split.other.contains(note))
            .collect();
        let dirty: Vec<usize> = exclusive
            .iter()
            .copied()
            .filter(|note| self.dirty.contains(note))
            .collect();
        if !dirty.is_empty() && !self.pane_close_guard_armed {
            if self.autosave.enabled() {
                let failures: Vec<String> = dirty
                    .iter()
                    .filter_map(|note| self.save_note(*note, cx).err())
                    .collect();
                if failures.is_empty() {
                    self.refresh_git_status(cx);
                } else {
                    self.pane_close_guard_armed = true;
                    self.save_status = Some(format!(
                        "{}. Close the pane again to discard the unsaved changes.",
                        failures.join("; ")
                    ));
                    cx.notify();
                    return;
                }
            } else {
                self.pane_close_guard_armed = true;
                self.show_notice(
                    "This pane has unsaved changes (autosave is off). Save first, or close the pane again to discard them.",
                    cx,
                );
                return;
            }
        }
        for note in &exclusive {
            self.commit(*note, cx);
            self.open.remove(note);
            self.dirty.remove(note);
            self.autosave.cancel(*note);
        }
        if let Some(split) = self.split.take() {
            self.tabs = split.other;
        }
        self.split_editor = None;
        self.pane_close_guard_armed = false;
        self.pending_focus = self.tabs.active().copied();
        self.schedule_recovery_sync(cx);
        self.persist_state(cx);
        cx.notify();
    }

    fn close_pane(&mut self, cx: &mut Context<Self>) {
        match &self.split {
            Some(split) => {
                let second = split.focused_second;
                self.close_pane_at(second, cx);
            }
            None => self.show_notice("Only one pane is open", cx),
        }
    }

    /// When the same note is in front of both panes, give the
    /// unfocused pane its own editor entity over the shared
    /// document, so cursor/scroll/mode do not fight. The focused
    /// pane always paints `open[note].editor`.
    fn ensure_split_editor(&mut self, cx: &mut Context<Self>) {
        let Some(split) = &self.split else {
            return;
        };
        let focused = self.tabs.active().copied();
        let unfocused = split.other.active().copied();
        let (Some(note), true) = (focused, focused.is_some() && focused == unfocused) else {
            return;
        };
        if self
            .split_editor
            .as_ref()
            .is_some_and(|(cached, _)| *cached == note)
        {
            return;
        }
        self.ensure_open(note, cx);
        let Some(document) = self.open.get(&note).map(|open| open.document.clone()) else {
            return;
        };
        let scroll = ScrollHandle::new();
        let base = self.note_dir(note);
        let editor = cx.new({
            let document = document.clone();
            let scroll = scroll.clone();
            move |cx| {
                let editor = Editor::for_document(document, cx).with_scroll(scroll);
                match base {
                    Some(base) => editor.with_base(base),
                    None => editor,
                }
            }
        });
        self.register_editor_target(note, editor.entity_id(), cx);
        let fold_settings = self.fold_settings();
        let persisted = self.persisted_folds(note);
        editor.update(cx, |editor, cx| {
            editor.set_fold_settings(fold_settings, cx);
            let roots = crate::folding::restore(&editor.doc().blocks, &persisted);
            editor.set_folded_blocks(roots, cx);
        });
        cx.subscribe(&editor, move |this, editor, event: &editor::EditorEvent, cx| {
            if matches!(event, editor::EditorEvent::FoldsChanged) {
                this.note_folds_changed(note, &editor, cx);
            }
        })
        .detach();
        self.split_editor = Some((
            note,
            OpenNote {
                document,
                editor,
                scroll,
            },
        ));
    }

    fn left_view_name(&self) -> &'static str {
        match self.left_view {
            LeftView::Files => "files",
            LeftView::Search => "search",
            LeftView::Bookmarks => "bookmarks",
            LeftView::Tags => "tags",
            LeftView::Calendar => "calendar",
            LeftView::Git => "git",
        }
    }

    fn right_tab_name(&self) -> &'static str {
        match self.right_tab {
            RightTab::Outline => "outline",
            RightTab::Backlinks => "backlinks",
            RightTab::Links => "links",
            RightTab::Properties => "properties",
        }
    }

    /// Snapshot the live layout in persisted (vault-relative) form.
    fn capture_layout(&self, relativize: &dyn Fn(&Path) -> String) -> crate::layout::Layout {
        let pane = |strip: &Strip<usize>| crate::layout::PaneLayout {
            tabs: strip
                .tabs()
                .iter()
                .filter_map(|note| self.notes.get(*note))
                .filter_map(|note| note.path.as_deref().map(relativize))
                .collect(),
            active: strip
                .active()
                .and_then(|note| self.notes.get(*note))
                .and_then(|note| note.path.as_deref().map(relativize)),
        };
        let (first, second) = self.visual_strips();
        crate::layout::Layout {
            first: pane(&first),
            second: second.as_ref().map(pane),
            axis: self
                .split
                .as_ref()
                .map(|split| split.axis)
                .unwrap_or(crate::layout::SplitAxis::Right),
            ratio: self
                .split
                .as_ref()
                .map(|split| crate::layout::clamp_ratio(split.ratio))
                .unwrap_or(0.5),
            focused_second: self
                .split
                .as_ref()
                .is_some_and(|split| split.focused_second),
            left_open: self.left_open,
            left_width: self.left_width,
            left_view: Some(self.left_view_name().to_string()),
            right_open: self.right_open,
            right_width: self.right_width,
            right_tab: Some(self.right_tab_name().to_string()),
        }
        .sanitized()
    }

    /// Apply a persisted layout: panes/tabs (paths that no longer
    /// resolve are skipped), sidebars, focus. Used by vault restore
    /// and by loading a named workspace.
    fn apply_layout(&mut self, layout: &crate::layout::Layout, cx: &mut Context<Self>) {
        let layout = layout.clone().sanitized();
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let strip_for =
            |this: &mut Self, pane: &crate::layout::PaneLayout, cx: &mut Context<Self>| {
                let mut strip = Strip::new();
                for stored in &pane.tabs {
                    let resolved = crate::vault_config::resolve_stored_path(&vault, stored);
                    if let Some(note) = this.note_index_for_path(&resolved) {
                        this.ensure_open(note, cx);
                        strip.open(note);
                    }
                }
                if let Some(active) = pane.active.as_deref() {
                    let resolved = crate::vault_config::resolve_stored_path(&vault, active);
                    if let Some(note) = this.note_index_for_path(&resolved)
                        && strip.contains(&note)
                    {
                        strip.open(note);
                    }
                }
                strip
            };
        let first = strip_for(self, &layout.first, cx);
        let second = layout
            .second
            .as_ref()
            .map(|pane| strip_for(self, pane, cx))
            .filter(|strip| !strip.is_empty());
        match second {
            Some(second) if layout.focused_second => {
                self.tabs = second;
                self.split = Some(SplitPane {
                    axis: layout.axis,
                    ratio: layout.ratio,
                    focused_second: true,
                    other: first,
                });
            }
            Some(second) => {
                self.tabs = first;
                self.split = Some(SplitPane {
                    axis: layout.axis,
                    ratio: layout.ratio,
                    focused_second: false,
                    other: second,
                });
            }
            None => {
                self.tabs = first;
                self.split = None;
            }
        }
        self.left_open = layout.left_open;
        self.left_width = layout.left_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.right_open = layout.right_open;
        self.right_width = layout.right_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.left_view = match layout.left_view.as_deref() {
            Some("search") => LeftView::Search,
            Some("bookmarks") => LeftView::Bookmarks,
            Some("tags") => LeftView::Tags,
            Some("calendar") => LeftView::Calendar,
            Some("git") => LeftView::Git,
            _ => LeftView::Files,
        };
        self.right_tab = match layout.right_tab.as_deref() {
            Some("backlinks") => RightTab::Backlinks,
            Some("links") => RightTab::Links,
            Some("properties") => RightTab::Properties,
            _ => RightTab::Outline,
        };
        self.graph = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        self.pane_close_guard_armed = false;
        self.split_editor = None;
        self.pending_focus = self.tabs.active().copied();
        self.ensure_split_editor(cx);
    }

    // ---- workspaces ------------------------------------------------------

    pub(crate) fn open_workspace_switcher(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault to use workspaces", cx);
            return;
        }
        let name = self.active_workspace.clone().unwrap_or_default();
        self.workspace_name_field
            .update(cx, |field, cx| field.set_content(name, cx));
        self.workspace_switcher_open = true;
        self.workspace_focus_next = true;
        cx.notify();
    }

    fn close_workspace_switcher(&mut self, cx: &mut Context<Self>) {
        if self.workspace_switcher_open {
            self.workspace_switcher_open = false;
            cx.notify();
        }
    }

    /// Save the live layout under the name in the switcher's field
    /// (overwriting a same-named workspace), write-through.
    fn save_workspace(&mut self, cx: &mut Context<Self>) {
        let name = self.workspace_name_field.read(cx).content().to_string();
        if name.trim().is_empty() {
            self.show_notice("Name the workspace first", cx);
            return;
        }
        let relativize = |path: &Path| match self.vault_path.as_deref() {
            Some(vault) => crate::vault_config::relativize(vault, path),
            None => path.to_string_lossy().to_string(),
        };
        let layout = self.capture_layout(&relativize);
        match crate::layout::upsert_workspace(&mut self.workspaces, &name, layout) {
            Some(stored) => {
                self.active_workspace = Some(stored.clone());
                self.workspace_switcher_open = false;
                self.persist_state(cx);
                self.show_notice(format!("Workspace \u{201c}{stored}\u{201d} saved"), cx);
            }
            None => self.show_notice("Name the workspace first", cx),
        }
    }

    fn load_workspace(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(workspace) = self
            .workspaces
            .iter()
            .find(|workspace| workspace.name == name)
            .cloned()
        else {
            return;
        };
        self.apply_layout(&workspace.layout, cx);
        self.active_workspace = Some(workspace.name.clone());
        self.workspace_switcher_open = false;
        self.persist_state(cx);
        self.show_notice(
            format!("Workspace \u{201c}{}\u{201d} loaded", workspace.name),
            cx,
        );
    }

    fn delete_workspace(&mut self, name: &str, cx: &mut Context<Self>) {
        if crate::layout::remove_workspace(&mut self.workspaces, name) {
            if self.active_workspace.as_deref() == Some(name) {
                self.active_workspace = None;
            }
            self.persist_state(cx);
            cx.notify();
        }
    }

    /// After note indices were remapped (delete note/folder), remap
    /// the unfocused pane the same way and collapse a pane that
    /// lost its last tab. `map` returns the new index, or `None`
    /// for a removed note.
    fn remap_other_pane(&mut self, map: &dyn Fn(usize) -> Option<usize>) {
        self.split_editor = None;
        let Some(split) = &mut self.split else {
            return;
        };
        let order: Vec<usize> = split.other.tabs().iter().filter_map(|n| map(*n)).collect();
        let active = split.other.active().copied().and_then(map);
        let mut strip = Strip::from_iter(order.clone());
        if let Some(active) = active.or_else(|| order.last().copied()) {
            strip.open(active);
        }
        split.other = strip;
        if split.other.is_empty() {
            self.split = None;
        } else if self.tabs.is_empty() {
            if let Some(split) = self.split.take() {
                self.tabs = split.other;
            }
        }
    }

    fn save_active(&mut self, cx: &mut Context<Self>) {
        if self.canvas_pane.is_some() {
            self.canvas_save_now(cx);
            return;
        }
        if let Some(note) = self.tabs.active().copied() {
            match self.save_note(note, cx) {
                Ok(()) => {
                    self.save_status = None;
                    self.save_error = None;
                    self.refresh_git_status(cx);
                    self.maybe_git_auto_commit_on_save(cx);
                }
                Err(error) => self.save_status = Some(error),
            }
            self.schedule_recovery_sync(cx);
            cx.notify();
        }
    }

    // ---- hotkey capture / rebind ------------------------------------------

    pub(crate) fn begin_capture(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.capturing_command = Some(id);
        self.hotkey_message = None;
        cx.notify();
    }

    /// Feed a keystroke to an in-progress capture. Returns true when the
    /// keystroke was consumed (the interceptor then stops it reaching any
    /// binding or the editor).
    fn capture_keystroke(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.capturing_command else {
            return false;
        };
        if keystroke.key == "escape" && !keystroke.modifiers.modified() {
            self.capturing_command = None;
            self.hotkey_message = Some("Rebinding cancelled.".to_string());
            cx.notify();
            return true;
        }
        let Some(chord) = crate::commands::Chord::from_keystroke(keystroke) else {
            return true; // modifiers only: keep waiting
        };
        if !chord.is_bindable() {
            self.hotkey_message = Some(
                "Add Ctrl/Cmd or Alt, or use a function key — a bare key would block typing."
                    .to_string(),
            );
            cx.notify();
            return true;
        }
        if self.apply_rebind(id, Some(chord), cx) {
            self.capturing_command = None;
            cx.notify();
        }
        true
    }

    /// Set `id`'s chord (`None` = unbound), checking conflicts first.
    /// Returns false (with a message) when another command holds the chord.
    fn apply_rebind(
        &mut self,
        id: &'static str,
        new: Option<crate::commands::Chord>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(command) = crate::commands::command(id) else {
            return false;
        };
        if let Some(chord) = &new
            && let Some(other) = crate::commands::conflict(&self.hotkey_overrides, id, chord)
        {
            self.hotkey_message = Some(format!(
                "{} is already bound to “{}”. Unbind or rebind that command first.",
                chord.display(),
                other.title
            ));
            cx.notify();
            return false;
        }
        let old = crate::commands::effective_chord(command, &self.hotkey_overrides);
        if new == crate::commands::default_chord(command) {
            self.hotkey_overrides.remove(id);
        } else {
            self.hotkey_overrides.insert(
                id.to_string(),
                new.as_ref()
                    .map(|chord| chord.canonical())
                    .unwrap_or_default(),
            );
        }
        crate::commands::rebind(cx, command, old.as_ref(), new.as_ref());
        self.hotkey_message = Some(match &new {
            Some(chord) => format!("{} → {}", command.title, chord.display()),
            None => format!("{} unbound", command.title),
        });
        self.persist_state(cx);
        cx.notify();
        true
    }

    pub(crate) fn reset_hotkey(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if let Some(command) = crate::commands::command(id) {
            let default = crate::commands::default_chord(command);
            self.apply_rebind(id, default, cx);
        }
    }

    pub(crate) fn clear_hotkey(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.apply_rebind(id, None, cx);
    }

    pub(crate) fn reset_all_hotkeys(&mut self, cx: &mut Context<Self>) {
        let olds: Vec<(
            &'static crate::commands::Command,
            Option<crate::commands::Chord>,
        )> = crate::commands::COMMANDS
            .iter()
            .filter(|command| self.hotkey_overrides.contains_key(command.id))
            .map(|command| {
                (
                    command,
                    crate::commands::effective_chord(command, &self.hotkey_overrides),
                )
            })
            .collect();
        self.hotkey_overrides.clear();
        self.capturing_command = None;
        for (command, old) in olds {
            let default = crate::commands::default_chord(command);
            crate::commands::rebind(cx, command, old.as_ref(), default.as_ref());
        }
        self.hotkey_message = Some("All hotkeys reset to defaults.".to_string());
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_pinned(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if let Some(at) = self.pinned_commands.iter().position(|pinned| pinned == id) {
            self.pinned_commands.remove(at);
            self.hotkey_message = None;
        } else if self.pinned_commands.len() >= crate::commands::MAX_PINNED {
            self.hotkey_message = Some(format!(
                "The ribbon holds at most {} pinned commands. Unpin one first.",
                crate::commands::MAX_PINNED
            ));
            cx.notify();
            return;
        } else {
            self.pinned_commands.push(id.to_string());
            self.hotkey_message = None;
        }
        self.persist_state(cx);
        cx.notify();
    }

    // ---- graph -----------------------------------------------------------

    pub(crate) fn graph_state(&self) -> Option<&crate::graph_view::GraphState> {
        self.graph.as_ref()
    }

    pub(crate) fn graph_filter_field(&self) -> &Entity<TextField> {
        &self.graph_filter
    }

    pub(crate) fn is_index_building(&self) -> bool {
        self.index_building
    }

    fn active_note_path(&self) -> Option<PathBuf> {
        self.active_note()
            .and_then(|note| self.notes.get(note))
            .and_then(|note| note.path.clone())
    }

    /// Open the graph pane (ribbon: global; editor nav: local), or
    /// close it when that same view is already up.
    pub(crate) fn open_graph(
        &mut self,
        mode: crate::graph_view::GraphMode,
        cx: &mut Context<Self>,
    ) {
        use crate::graph_view::{GraphMode, GraphState};
        if self.graph.as_ref().is_some_and(|state| state.mode == mode) {
            self.graph_close(cx);
            return;
        }
        if self.vault_path.is_none() {
            self.show_notice("Open a vault to see its graph", cx);
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        let center = match mode {
            GraphMode::Global => self
                .graph
                .as_ref()
                .and_then(|state| state.center.clone())
                .or_else(|| self.active_note_path()),
            GraphMode::Local => match self.active_note_path() {
                Some(path) => Some(path),
                None => {
                    self.show_notice("Open a note to see its local graph", cx);
                    return;
                }
            },
        };
        // Preserve the filter text and controls panel when switching
        // views; settings themselves are the persisted per-vault ones.
        // A fresh open starts with an empty filter, field included.
        let mut state = GraphState::new(mode, center, self.graph_settings.clone());
        match &self.graph {
            Some(previous) => {
                state.query = previous.query.clone();
                state.show_controls = previous.show_controls;
            }
            None => {
                self.graph_filter
                    .update(cx, |field, cx| field.set_content("", cx));
            }
        }
        self.graph = Some(state);
        self.base_pane = None;
        self.history_tab_active = false;
        self.rebuild_graph(true, cx);
    }

    pub(crate) fn graph_close(&mut self, cx: &mut Context<Self>) {
        if self.graph.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn graph_set_mode(
        &mut self,
        mode: crate::graph_view::GraphMode,
        cx: &mut Context<Self>,
    ) {
        use crate::graph_view::GraphMode;
        if mode == GraphMode::Local {
            // Centre on the active note; keep the previous centre
            // when there is none (the graph pane replaced the editor,
            // so the active note is usually the one we came from).
            if let Some(path) = self.active_note_path()
                && let Some(state) = &mut self.graph
            {
                state.center = Some(path);
            }
            if self
                .graph
                .as_ref()
                .is_some_and(|state| state.center.is_none())
            {
                self.show_notice("Open a note to see its local graph", cx);
                return;
            }
        }
        if let Some(state) = &mut self.graph {
            state.mode = mode;
        }
        self.rebuild_graph(true, cx);
    }

    pub(crate) fn graph_set_depth(&mut self, depth: usize, cx: &mut Context<Self>) {
        self.graph_apply_settings(crate::graph_view::GraphChange::Rebuild, cx, |settings| {
            settings.depth = depth;
        });
        // Depth changes reframe like a mode switch.
        if let Some(state) = &mut self.graph {
            state.zoom = 1.0;
            state.pan = (0.0, 0.0);
        }
        cx.notify();
    }

    pub(crate) fn graph_toggle_controls(&mut self, cx: &mut Context<Self>) {
        match &mut self.graph {
            Some(state) => {
                state.show_controls = !state.show_controls;
                cx.notify();
            }
            None => self.open_graph(crate::graph_view::GraphMode::Global, cx),
        }
    }

    /// Apply one graph-settings edit: sanitize, mirror into the open
    /// pane, write through to the vault state file immediately, then
    /// rebuild / reheat / just repaint as the change requires.
    pub(crate) fn graph_apply_settings(
        &mut self,
        change: crate::graph_view::GraphChange,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut crate::graph::GraphSettings),
    ) {
        edit(&mut self.graph_settings);
        self.graph_settings = self.graph_settings.clone().sanitized();
        if let Some(state) = &mut self.graph {
            state.settings = self.graph_settings.clone();
        }
        self.persist_state(cx);
        match change {
            crate::graph_view::GraphChange::Rebuild => self.rebuild_graph(false, cx),
            crate::graph_view::GraphChange::Forces => {
                let generation = match &mut self.graph {
                    Some(state) => {
                        state.sim.set_forces(state.settings.forces());
                        state.generation += 1;
                        state.generation
                    }
                    None => return,
                };
                cx.notify();
                self.spawn_graph_settle(generation, cx);
            }
            crate::graph_view::GraphChange::Display => cx.notify(),
        }
    }

    /// Timelapse-lite: reveal nodes hub-first over ~1s (the layout
    /// itself is already settled underneath).
    pub(crate) fn graph_animate(&mut self, cx: &mut Context<Self>) {
        let generation = match &mut self.graph {
            Some(state) if !state.graph.is_empty() => {
                state.reveal = Some(0.0);
                state.reveal_generation += 1;
                state.reveal_generation
            }
            _ => {
                self.show_notice("Open the graph to animate it", cx);
                return;
            }
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let done = this
                    .update(cx, |this, cx| {
                        let Some(state) = &mut this.graph else {
                            return true;
                        };
                        if state.reveal_generation != generation {
                            return true;
                        }
                        let next = state.reveal.unwrap_or(1.0) + 0.018;
                        state.reveal = if next >= 1.0 { None } else { Some(next) };
                        cx.notify();
                        state.reveal.is_none()
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Open whatever a graph node / relations row points at: a note
    /// opens, an unresolved target is created (Obsidian-style), a tag
    /// jumps to the tags pane, an attachment is named in a notice.
    pub(crate) fn graph_open_node(
        &mut self,
        kind: crate::graph::NodeKind,
        title: String,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        use crate::graph::NodeKind;
        match kind {
            NodeKind::Note => match self.note_index_for_path(&path) {
                Some(note) => {
                    self.graph = None;
                    self.show(note, cx);
                }
                None => {
                    self.show_notice("That note is no longer in the vault", cx);
                    self.rebuild_graph(false, cx);
                }
            },
            NodeKind::Unresolved => {
                self.graph = None;
                self.create_note_for_wikilink(&title, cx);
            }
            NodeKind::Tag => {
                self.graph = None;
                self.selected_tag = Some(title.trim_start_matches('#').to_string());
                self.show_in_left(LeftView::Tags, cx);
            }
            NodeKind::Attachment => {
                self.show_notice(format!("Attachment: {title}"), cx);
            }
        }
    }

    pub(crate) fn graph_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.graph {
            state.fit();
            cx.notify();
        }
    }

    pub(crate) fn graph_refresh(&mut self, cx: &mut Context<Self>) {
        self.rebuild_graph(false, cx);
    }

    fn graph_filter_changed(&mut self, query: String, cx: &mut Context<Self>) {
        let changed = match &mut self.graph {
            Some(state) if state.query != query => {
                state.query = query;
                true
            }
            _ => false,
        };
        if changed {
            self.rebuild_graph(false, cx);
        }
    }

    /// Rebuild the drawn graph from the vault index and restart the
    /// layout. `reset_view` recentres pan/zoom (mode/depth changes);
    /// a plain refresh or filter edit keeps the current framing.
    fn rebuild_graph(&mut self, reset_view: bool, cx: &mut Context<Self>) {
        use crate::graph::{Graph, MAX_GRAPH_NODES, Simulation};
        use crate::graph_view::GraphMode;
        let Some(state) = &mut self.graph else {
            return;
        };
        let full = Graph::build(&self.index);
        let scoped = match state.mode {
            GraphMode::Global => full.clone(),
            GraphMode::Local => match state
                .center
                .as_deref()
                .and_then(|path| full.node_index(path))
            {
                Some(center) => full.local(center, state.settings.depth),
                None => full.cleared(),
            },
        };
        // The orphans toggle only applies globally: in a local graph
        // the centre may legitimately be the only, unlinked node.
        let mut filters = state.settings.filters();
        if state.mode == GraphMode::Local {
            filters.show_orphans = true;
        }
        let filtered = scoped.filtered_with(&state.query, &filters);
        let center_in_filtered = state
            .center
            .as_deref()
            .and_then(|path| filtered.node_index(path));
        let (graph, hidden) = filtered.capped(MAX_GRAPH_NODES, center_in_filtered);
        state.center_index = state
            .center
            .as_deref()
            .and_then(|path| graph.node_index(path));
        state.sim = Simulation::with_forces(&graph, state.center_index, state.settings.forces());
        // Reveal order for the animate/timelapse-lite playback:
        // hubs first, then by title.
        let mut reveal_order: Vec<usize> = (0..graph.nodes.len()).collect();
        reveal_order.sort_by(|&a, &b| {
            graph.nodes[b]
                .degree
                .cmp(&graph.nodes[a].degree)
                .then_with(|| graph.nodes[a].title.cmp(&graph.nodes[b].title))
        });
        state.reveal_order = reveal_order;
        state.reveal = None;
        state.full = full;
        state.graph = graph;
        state.hidden_by_cap = hidden;
        state.hovered = None;
        state.drag = None;
        if reset_view {
            state.zoom = 1.0;
            state.pan = (0.0, 0.0);
        }
        state.generation += 1;
        let generation = state.generation;
        cx.notify();
        self.spawn_graph_settle(generation, cx);
    }

    /// Step the layout a few iterations per frame until it settles,
    /// so a large graph animates into place instead of freezing the
    /// UI on open. A rebuild (generation bump) or closing the pane
    /// stops the loop.
    fn spawn_graph_settle(&mut self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let done = this
                    .update(cx, |this, cx| {
                        let Some(state) = &mut this.graph else {
                            return true;
                        };
                        if state.generation != generation {
                            return true;
                        }
                        let n = state.graph.nodes.len().max(1);
                        // Bound per-frame layout work (~2M pair checks).
                        let iterations = (2_000_000 / (n * n)).clamp(1, 24);
                        let settled = state.sim.step(&state.graph, iterations);
                        cx.notify();
                        settled
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn graph_mouse_down(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = &mut self.graph {
            let node = state.hit_test(position);
            state.drag = Some(crate::graph_view::Drag {
                from: position,
                pan: state.pan,
                moved: false,
                node,
            });
        }
        cx.notify();
    }

    pub(crate) fn graph_mouse_move(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        dragging: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = &mut self.graph else {
            return;
        };
        if let Some(drag) = state.drag {
            if !dragging {
                return;
            }
            let dx = f32::from(position.x - drag.from.x);
            let dy = f32::from(position.y - drag.from.y);
            if dx.abs() > 4.0 || dy.abs() > 4.0 {
                state.drag = Some(crate::graph_view::Drag {
                    moved: true,
                    ..drag
                });
            }
            state.pan = (drag.pan.0 + dx, drag.pan.1 + dy);
            cx.notify();
        } else {
            let hovered = state.hit_test(position);
            if hovered != state.hovered {
                state.hovered = hovered;
                cx.notify();
            }
        }
    }

    pub(crate) fn graph_mouse_up(
        &mut self,
        _position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let clicked = match &mut self.graph {
            Some(state) => state
                .drag
                .take()
                .and_then(|drag| if drag.moved { None } else { drag.node }),
            None => None,
        };
        if let Some(index) = clicked {
            let node = self
                .graph
                .as_ref()
                .and_then(|state| state.graph.nodes.get(index))
                .map(|node| (node.kind, node.title.clone(), node.path.clone()));
            if let Some((kind, title, path)) = node {
                self.graph_open_node(kind, title, path, cx);
                return;
            }
        }
        cx.notify();
    }

    pub(crate) fn graph_drag_cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.graph
            && state.drag.take().is_some()
        {
            cx.notify();
        }
    }

    pub(crate) fn graph_zoom_at(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        factor: f32,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = &mut self.graph {
            state.zoom_at(position, factor);
            cx.notify();
        }
    }

    // ---- kanban -----------------------------------------------------------
    //
    // Thin host half for `kanban.rs`: the board logic lives there and
    // reaches the note store through these. Board edits write through
    // `apply_task_source`, so dirty/autosave/recovery behave as typing.

    /// `(frontmatter, body)` for a note, loading it first.
    pub(crate) fn kanban_note_parts(&mut self, note: usize) -> Option<(Option<String>, String)> {
        self.ensure_loaded(note);
        self.notes
            .get(note)
            .map(|note| (note.frontmatter.clone(), note.source.clone()))
    }

    pub(crate) fn kanban_note_title(&self, note: usize) -> String {
        self.note_title(note)
    }

    /// Commit the editor's live text into the note store.
    pub(crate) fn kanban_commit_note(&mut self, note: usize, cx: &Context<Self>) {
        self.commit(note, cx);
    }

    /// Create a board note from full file contents and open it.
    /// In a vault it is a real file (collision-safe, like capture);
    /// without one it is an untitled buffer, like a new note.
    pub(crate) fn kanban_create_note(
        &mut self,
        contents: &str,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let note = match self.vault_path.clone() {
            Some(vault) => {
                let contents = contents.to_string();
                let (note, _) = self.create_note_file(&vault, cx, |attempt| {
                    let stem = match attempt {
                        0 => "Untitled Board".to_string(),
                        n => format!("Untitled Board {n}"),
                    };
                    (stem, contents.clone())
                })?;
                // `create_note_file` registers the whole file as the
                // body; split the frontmatter back out so the editor
                // and the board detection see the note's real shape.
                let (frontmatter, body) = frontmatter::split(contents.as_str());
                if let Some(entry) = self.notes.get_mut(note) {
                    entry.frontmatter = frontmatter;
                    entry.source = body;
                }
                note
            }
            None => {
                let (frontmatter, body) = frontmatter::split(contents);
                let id = self.notes.len();
                self.notes.push(Note {
                    title: "Untitled Board".to_string(),
                    source: body,
                    frontmatter,
                    folder: None,
                    path: None,
                });
                id
            }
        };
        self.show(note, cx);
        Ok(note)
    }

    /// Open a board file by path (screenshot hook; also the shape a
    /// future "open board" command wants).
    pub(crate) fn kanban_seed_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(note) = self.note_index_for_path(&path) {
            self.show(note, cx);
            return;
        }
        let Ok(contents) = std::fs::read_to_string(&path) else {
            self.show_notice(format!("Could not read {}", path.display()), cx);
            return;
        };
        let title = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Board")
            .to_string();
        let (frontmatter, body) = frontmatter::split(&contents);
        let note = self.register_note_at_path(&path, &title, body, frontmatter);
        self.show(note, cx);
    }

    // ---- canvas -----------------------------------------------------------
    //
    // A `.canvas` file open in the editor area (see `canvas_pane.rs` for
    // the pane and the JSON Canvas helpers; the board itself is
    // `bezel-canvas`). Like the graph and the attachment preview it
    // replaces the editor rather than taking a tab — tabs are note
    // indices — but unlike them it holds unsaved work, so every way out
    // of it (a note, the graph, another canvas, a vault switch, the
    // window) goes through the same dirty guard a note tab does.

    pub(crate) fn canvas_pane(&self) -> Option<&crate::canvas_pane::CanvasPane> {
        self.canvas_pane.as_ref()
    }

    fn canvas_dirty(&self) -> bool {
        self.canvas_pane.as_ref().is_some_and(|pane| pane.dirty)
    }

    /// The canvas context menu, rendered over the board. The key is the
    /// press that opened it, so a second right-click replaces the menu.
    pub(crate) fn canvas_menu_element(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let key = self.canvas_menu_key.clone()?;
        self.canvas_menu.render_for(
            &key,
            "canvas-context-menu",
            |this: &mut NotesApp| &mut this.canvas_menu,
            window,
            cx,
        )
    }

    /// Ribbon / palette "New canvas": an `Untitled.canvas` in the vault
    /// root, opened for editing (Obsidian's ribbon behaviour).
    pub(crate) fn create_canvas(&mut self, cx: &mut Context<Self>) {
        self.create_canvas_in(None, cx);
    }

    /// Palette "Open canvas": the first canvas in the vault (the
    /// explorer opens any specific one), creating one when the vault
    /// has none yet.
    pub(crate) fn open_canvas_command(&mut self, cx: &mut Context<Self>) {
        if self.canvas_pane.is_some() {
            cx.notify();
            return;
        }
        let mut canvases: Vec<PathBuf> = self
            .attachments
            .iter()
            .filter(|a| a.kind == crate::attachments::Kind::Canvas)
            .map(|a| a.path.clone())
            .collect();
        canvases.sort();
        match canvases.into_iter().next() {
            Some(path) => self.open_canvas_path(path, cx),
            None => self.create_canvas(cx),
        }
    }

    fn create_canvas_in(&mut self, folder: Option<usize>, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to create a canvas", cx);
            return;
        };
        if !self.leave_panes(cx) {
            return;
        }
        let dir = folder
            .and_then(|folder| self.folders.get(folder))
            .and_then(|folder| folder.path.clone())
            .unwrap_or_else(|| vault.clone());
        let taken: Vec<String> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        let name = crate::canvas_pane::new_canvas_name(taken.iter().map(String::as_str));
        let path = dir.join(&name);
        let text = crate::canvas_pane::serialize_canvas(&canvas::Canvas::default());
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.own_writes.record_write(&path, hash);
        if let Err(error) = crate::save::atomic_write(&path, &text) {
            self.show_notice(format!("Could not create {name}: {error}"), cx);
            return;
        }
        if !self.attachments.iter().any(|a| a.path == path) {
            let folder = self.ensure_folder_for_path(&path);
            self.attachments.push(AttachmentFile {
                name,
                path: path.clone(),
                folder,
                kind: crate::attachments::Kind::Canvas,
            });
        }
        self.refresh_git_status(cx);
        self.open_canvas_path(path, cx);
    }

    /// Open `path` as the canvas pane. A file that cannot be read or
    /// parsed is refused with the reason, never opened blank over the
    /// top of its contents.
    pub(crate) fn open_canvas_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self
            .canvas_pane
            .as_ref()
            .is_some_and(|pane| pane.path == path)
        {
            self.graph = None;
            self.base_pane = None;
            self.attachment_preview = None;
            self.focus_canvas_next = true;
            cx.notify();
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Canvas")
            .to_string();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                self.show_notice(format!("Could not open {name}: {error}"), cx);
                return;
            }
        };
        let board = match crate::canvas_pane::parse_canvas(&text) {
            Ok(board) => board,
            Err(error) => {
                self.show_notice(
                    format!("{name} is {error} — it was not opened, so nothing overwrites it"),
                    cx,
                );
                return;
            }
        };
        let saved_text = crate::canvas_pane::serialize_canvas(&board);
        let root = self
            .vault_path
            .clone()
            .or_else(|| path.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let view = cx.new(|cx| {
            canvas::CanvasView::new(board, canvas::layout::FREE, cx)
                .with_kinds(crate::canvas_pane::kinds(&root))
                .with_options(canvas::Options {
                    external_drops: true,
                    ..canvas::Options::default()
                })
        });
        view.update(cx, |view, cx| {
            view.update_editor(cx, |editor| editor.open_with(canvas::Opening::Fit));
        });
        cx.subscribe(&view, |this, _view, event: &canvas::CanvasEvent, cx| {
            this.on_canvas_event(event, cx);
        })
        .detach();
        self.canvas_pane = Some(crate::canvas_pane::CanvasPane {
            disk_hash: crate::watcher::disk_hash(&path),
            path,
            name,
            view,
            dirty: false,
            saved_text,
            close_guard_armed: false,
            generation: 0,
        });
        self.graph = None;
        self.base_pane = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        self.focus_canvas_next = true;
        cx.notify();
    }

    /// What the board reports. `Changed` is the dirty/autosave signal;
    /// `OpenRequested` is a file card's double-click; the context menu
    /// is deferred to the next render, which has the window it needs.
    fn on_canvas_event(&mut self, event: &canvas::CanvasEvent, cx: &mut Context<Self>) {
        use canvas::CanvasEvent;
        match event {
            CanvasEvent::Changed(_) => self.on_canvas_edited(cx),
            CanvasEvent::OpenRequested { id } => self.open_canvas_file_card(id, cx),
            CanvasEvent::ContextMenu { position, at, item } => {
                self.pending_canvas_menu = Some((*position, *at, item.clone()));
                cx.notify();
            }
            CanvasEvent::FilesDropped { at, paths } => {
                self.canvas_drop_files(*at, paths, cx);
            }
            // Selection, edit requests (no external-control kinds here)
            // and connection requests (the default tool connects in
            // place) need nothing from the host.
            CanvasEvent::Selected(_)
            | CanvasEvent::EdgeSelected(_)
            | CanvasEvent::EditRequested { .. }
            | CanvasEvent::ConnectionRequested { .. } => {}
        }
    }

    /// The board changed: dirty is "no longer serializes to what was
    /// saved", so undoing back to the saved board is clean again and
    /// the view's measured-height write-backs do not dirty a file that
    /// was only opened.
    fn on_canvas_edited(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.canvas_pane else {
            return;
        };
        pane.generation = pane.generation.wrapping_add(1);
        pane.close_guard_armed = false;
        self.window_close_guard_armed = false;
        self.discard_on_quit = false;
        let dirty = crate::canvas_pane::boards_differ(&pane.current_text(cx), &pane.saved_text);
        if let Some(pane) = &mut self.canvas_pane {
            pane.dirty = dirty;
        }
        if dirty {
            self.schedule_canvas_autosave(cx);
        }
        cx.notify();
    }

    /// Arm the debounced canvas save (the notes' quiet period), when
    /// autosave is on. Replacing the task cancels the previous timer;
    /// the generation check covers one already running.
    fn schedule_canvas_autosave(&mut self, cx: &mut Context<Self>) {
        if !self.autosave.enabled() {
            return;
        }
        let Some(generation) = self.canvas_pane.as_ref().map(|pane| pane.generation) else {
            return;
        };
        self.canvas_autosave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::autosave::DEFAULT_DELAY)
                .await;
            this.update(cx, |this, cx| {
                let current = this
                    .canvas_pane
                    .as_ref()
                    .is_some_and(|pane| pane.generation == generation && pane.dirty);
                if current {
                    this.canvas_save_now(cx);
                }
            })
            .ok();
        }));
    }

    /// Write the open canvas to its file, atomically, refusing to
    /// silently overwrite an external edit made since it was opened
    /// (the note save's rule). Returns whether it landed.
    pub(crate) fn canvas_save_now(&mut self, cx: &mut Context<Self>) -> bool {
        match self.save_canvas(cx) {
            Ok(()) => {
                self.save_status = None;
                self.refresh_git_status(cx);
                cx.notify();
                true
            }
            Err(error) => {
                self.save_status = Some(error);
                cx.notify();
                false
            }
        }
    }

    fn save_canvas(&mut self, cx: &App) -> Result<(), String> {
        let Some(pane) = &self.canvas_pane else {
            return Ok(());
        };
        if !pane.dirty {
            return Ok(());
        }
        let (path, name, text, baseline) = (
            pane.path.clone(),
            pane.name.clone(),
            pane.current_text(cx),
            pane.disk_hash,
        );
        let current = crate::watcher::disk_hash(&path);
        if crate::watcher::save_decision(baseline, current, false)
            == crate::watcher::SaveDecision::RefuseChangedOnDisk
        {
            return Err(format!(
                "'{name}' changed on disk \u{2014} save refused so neither version is lost"
            ));
        }
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.own_writes.record_write(&path, hash);
        crate::save::atomic_write(&path, &text)
            .map_err(|error| format!("Could not save '{name}': {error}"))?;
        if let Some(pane) = &mut self.canvas_pane
            && pane.path == path
        {
            pane.saved_text = text;
            pane.disk_hash = Some(hash);
            pane.dirty = false;
            pane.close_guard_armed = false;
        }
        Ok(())
    }

    /// May the canvas pane go away? The note-tab guard, for one board:
    /// clean closes at once; dirty with autosave on saves first and a
    /// failure blocks; dirty with autosave off blocks once. Either
    /// block arms the discard, so leaving again throws the edits away
    /// deliberately rather than losing them silently.
    fn leave_canvas(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pane) = &self.canvas_pane else {
            return true;
        };
        if !pane.dirty || pane.close_guard_armed {
            self.canvas_pane = None;
            self.canvas_autosave_task = None;
            self.canvas_menu_key = None;
            return true;
        }
        let name = pane.name.clone();
        if self.autosave.enabled() {
            match self.save_canvas(cx) {
                Ok(()) => {
                    self.refresh_git_status(cx);
                    self.canvas_pane = None;
                    self.canvas_autosave_task = None;
                    self.canvas_menu_key = None;
                    true
                }
                Err(error) => {
                    if let Some(pane) = &mut self.canvas_pane {
                        pane.close_guard_armed = true;
                    }
                    self.save_status = Some(format!(
                        "{error}. Leave the canvas again to discard the unsaved changes."
                    ));
                    cx.notify();
                    false
                }
            }
        } else {
            if let Some(pane) = &mut self.canvas_pane {
                pane.close_guard_armed = true;
            }
            self.save_status = Some(format!(
                "'{name}' has unsaved changes (autosave is off). Save first, or leave the canvas again to discard them."
            ));
            cx.notify();
            false
        }
    }

    /// The pane's close button: the guarded leave, reported.
    pub(crate) fn canvas_close(&mut self, cx: &mut Context<Self>) -> bool {
        let left = self.leave_panes(cx);
        if left {
            cx.notify();
        }
        left
    }

    // ---- drawings (Excalidraw) -------------------------------------------
    //
    // A `.excalidraw.md` file open in the editor area (see
    // `excalidraw.rs`). Same host contract as the canvas: replaces the
    // editor, holds unsaved work, every way out goes through the dirty
    // guard (`leave_panes` covers both boards).

    pub(crate) fn drawing_pane(&self) -> Option<&crate::excalidraw::DrawingPane> {
        self.drawing_pane.as_ref()
    }

    fn drawing_dirty(&self) -> bool {
        self.drawing_pane.as_ref().is_some_and(|pane| pane.dirty)
    }

    /// May both editor-area boards go away? Each clears itself when
    /// it may; a dirty one blocks (and arms its discard) as notes do.
    fn leave_panes(&mut self, cx: &mut Context<Self>) -> bool {
        self.leave_canvas(cx) && self.leave_drawing(cx)
    }

    /// Ribbon / palette "New drawing": a `Drawing.excalidraw.md` in
    /// the drawings folder (Settings, per vault), opened for editing
    /// — the Obsidian Excalidraw plugin's ribbon behaviour.
    pub(crate) fn create_drawing(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to create a drawing", cx);
            return;
        };
        if !self.leave_panes(cx) {
            return;
        }
        let folder = crate::attachments::sanitize_folder(&self.settings.drawings_folder)
            .unwrap_or_else(|| PathBuf::from(crate::excalidraw::DEFAULT_FOLDER));
        let dir = vault.join(&folder);
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.show_notice(format!("Could not create the drawings folder: {error}"), cx);
            return;
        }
        let taken: Vec<String> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        let name = crate::excalidraw::new_drawing_name(taken.iter().map(String::as_str));
        let path = dir.join(&name);
        let text = crate::excalidraw::new_drawing_text();
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.own_writes.record_write(&path, hash);
        if let Err(error) = crate::save::atomic_write(&path, &text) {
            self.show_notice(format!("Could not create {name}: {error}"), cx);
            return;
        }
        // The new file is a note in the vault list too; register it so
        // the explorer and wikilinks see it without a rescan.
        if self.note_index_for_path(&path).is_none() {
            let folder = self.ensure_folder_for_path(&path);
            let title = name.strip_suffix(".md").unwrap_or(&name).to_string();
            self.notes.push(Note {
                title,
                source: String::new(),
                frontmatter: None,
                folder,
                path: Some(path.clone()),
            });
        }
        self.refresh_git_status(cx);
        self.open_drawing_path(path, cx);
    }

    /// Palette "Open drawing": the first drawing in the vault (the
    /// explorer opens any specific one), creating one when the vault
    /// has none yet.
    pub(crate) fn open_drawing_command(&mut self, cx: &mut Context<Self>) {
        if self.drawing_pane.is_some() {
            cx.notify();
            return;
        }
        let mut drawings: Vec<PathBuf> = self
            .notes
            .iter()
            .filter_map(|note| note.path.clone())
            .filter(|path| crate::excalidraw::is_drawing_path(path))
            .collect();
        drawings.sort();
        match drawings.into_iter().next() {
            Some(path) => self.open_drawing_path(path, cx),
            None => self.create_drawing(cx),
        }
    }

    /// Open `path` as the drawing pane. A file that cannot be read or
    /// parsed is refused with the reason, never opened blank over the
    /// top of its contents.
    pub(crate) fn open_drawing_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self
            .drawing_pane
            .as_ref()
            .is_some_and(|pane| pane.path == path)
        {
            self.graph = None;
            self.base_pane = None;
            self.attachment_preview = None;
            self.focus_drawing_next = true;
            cx.notify();
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Drawing")
            .to_string();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                self.show_notice(format!("Could not open {name}: {error}"), cx);
                return;
            }
        };
        let drawing = match crate::excalidraw::parse_drawing(&text) {
            Ok(drawing) => drawing,
            Err(error) => {
                self.show_notice(
                    format!("{name}: {error} — it was not opened, so nothing overwrites it"),
                    cx,
                );
                return;
            }
        };
        let saved_text = drawing.serialize();
        let text_field = cx.new(|cx| TextField::new(cx).with_placeholder("Text"));
        cx.subscribe(&text_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                this.drawing_text_changed(value, cx);
            }
        })
        .detach();
        self.drawing_pane = Some(crate::excalidraw::DrawingPane {
            disk_hash: crate::watcher::disk_hash(&path),
            path,
            name,
            drawing,
            dirty: false,
            saved_text,
            close_guard_armed: false,
            generation: 0,
            tool: crate::excalidraw::Tool::Select,
            selected: None,
            camera: std::rc::Rc::new(std::cell::Cell::new((0.0, 0.0, 1.0))),
            fitted: std::rc::Rc::new(std::cell::Cell::new(false)),
            drag: None,
            bounds: std::rc::Rc::new(std::cell::Cell::new(None)),
            focus: cx.focus_handle(),
            editing_text: None,
            text_field,
            undo: Vec::new(),
            redo: Vec::new(),
            counter: 0,
            locked: false,
            menu_open: false,
            space_pan: false,
        });
        self.graph = None;
        self.base_pane = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        self.focus_drawing_next = true;
        // Fit once the board has a size; the first frame lays it out,
        // the timer lands after. (A fit before layout would use a
        // zero box and centre on nothing.)
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(60))
                .await;
            this.update(cx, |this, cx| {
                if let Some(pane) = &mut this.drawing_pane {
                    pane.fit();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The scene changed: dirty is "no longer serializes to what was
    /// saved", exactly the canvas rule.
    fn on_drawing_edited(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        pane.generation = pane.generation.wrapping_add(1);
        pane.close_guard_armed = false;
        self.window_close_guard_armed = false;
        self.discard_on_quit = false;
        pane.dirty = pane.current_text() != pane.saved_text;
        if pane.dirty {
            self.schedule_drawing_autosave(cx);
        }
        cx.notify();
    }

    fn schedule_drawing_autosave(&mut self, cx: &mut Context<Self>) {
        if !self.autosave.enabled() {
            return;
        }
        let Some(generation) = self.drawing_pane.as_ref().map(|pane| pane.generation) else {
            return;
        };
        self.drawing_autosave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::autosave::DEFAULT_DELAY)
                .await;
            this.update(cx, |this, cx| {
                let current = this
                    .drawing_pane
                    .as_ref()
                    .is_some_and(|pane| pane.generation == generation && pane.dirty);
                if current {
                    this.drawing_save_now(cx);
                }
            })
            .ok();
        }));
    }

    pub(crate) fn drawing_save_now(&mut self, cx: &mut Context<Self>) -> bool {
        match self.save_drawing(cx) {
            Ok(()) => {
                self.save_status = None;
                self.refresh_git_status(cx);
                cx.notify();
                true
            }
            Err(error) => {
                self.save_status = Some(error);
                cx.notify();
                false
            }
        }
    }

    fn save_drawing(&mut self, _cx: &App) -> Result<(), String> {
        let Some(pane) = &self.drawing_pane else {
            return Ok(());
        };
        if !pane.dirty {
            return Ok(());
        }
        let (path, name, text, baseline) = (
            pane.path.clone(),
            pane.name.clone(),
            pane.current_text(),
            pane.disk_hash,
        );
        let current = crate::watcher::disk_hash(&path);
        if crate::watcher::save_decision(baseline, current, false)
            == crate::watcher::SaveDecision::RefuseChangedOnDisk
        {
            return Err(format!(
                "'{name}' changed on disk \u{2014} save refused so neither version is lost"
            ));
        }
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.own_writes.record_write(&path, hash);
        crate::save::atomic_write(&path, &text)
            .map_err(|error| format!("Could not save '{name}': {error}"))?;
        if let Some(pane) = &mut self.drawing_pane
            && pane.path == path
        {
            pane.saved_text = text;
            pane.disk_hash = Some(hash);
            pane.dirty = false;
            pane.close_guard_armed = false;
        }
        Ok(())
    }

    /// May the drawing pane go away? The canvas guard, for one scene.
    fn leave_drawing(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pane) = &self.drawing_pane else {
            return true;
        };
        if !pane.dirty || pane.close_guard_armed {
            self.drawing_pane = None;
            self.drawing_autosave_task = None;
            return true;
        }
        let name = pane.name.clone();
        if self.autosave.enabled() {
            match self.save_drawing(cx) {
                Ok(()) => {
                    self.refresh_git_status(cx);
                    self.drawing_pane = None;
                    self.drawing_autosave_task = None;
                    true
                }
                Err(error) => {
                    if let Some(pane) = &mut self.drawing_pane {
                        pane.close_guard_armed = true;
                    }
                    self.save_status = Some(format!(
                        "{error}. Leave the drawing again to discard the unsaved changes."
                    ));
                    cx.notify();
                    false
                }
            }
        } else {
            if let Some(pane) = &mut self.drawing_pane {
                pane.close_guard_armed = true;
            }
            self.save_status = Some(format!(
                "'{name}' has unsaved changes (autosave is off). Save first, or leave the drawing again to discard them."
            ));
            cx.notify();
            false
        }
    }

    pub(crate) fn drawing_close(&mut self, cx: &mut Context<Self>) -> bool {
        let left = self.leave_drawing(cx);
        if left {
            cx.notify();
        }
        left
    }

    /// The pane's Markdown button: the same file, markdown face.
    pub(crate) fn drawing_open_markdown(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.drawing_pane.as_ref().map(|pane| pane.path.clone()) else {
            return;
        };
        if !self.leave_drawing(cx) {
            return;
        }
        match self.note_index_for_path(&path) {
            Some(note) => {
                self.drawing_markdown_bypass = true;
                self.show(note, cx);
            }
            None => self.show_notice("This drawing is not in the vault note list", cx),
        }
    }

    /// Export the open drawing beside itself: `Sketch.excalidraw.svg`
    /// / `.png`, through excalidraw-render.
    pub(crate) fn drawing_export(&mut self, png: bool, cx: &mut Context<Self>) {
        let Some(pane) = &self.drawing_pane else {
            self.show_notice("Open a drawing first", cx);
            return;
        };
        let scene = pane.drawing.scene_json();
        let stem = pane
            .name
            .strip_suffix(".md")
            .unwrap_or(&pane.name)
            .to_string();
        let target = pane
            .path
            .with_file_name(format!("{stem}.{}", if png { "png" } else { "svg" }));
        let bytes = if png {
            crate::excalidraw::export_png(&scene)
        } else {
            crate::excalidraw::export_svg(&scene)
        };
        match bytes.and_then(|bytes| {
            std::fs::write(&target, bytes)
                .map_err(|error| format!("Could not write {}: {error}", target.display()))
        }) {
            Ok(()) => {
                self.refresh_git_status(cx);
                self.show_notice(
                    format!(
                        "Exported {}",
                        target
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("drawing")
                    ),
                    cx,
                );
            }
            Err(error) => self.show_notice(error, cx),
        }
    }

    pub(crate) fn drawing_set_tool(
        &mut self,
        tool: crate::excalidraw::Tool,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = &mut self.drawing_pane {
            pane.tool = tool;
            cx.notify();
        }
    }

    pub(crate) fn drawing_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane {
            pane.fit();
            cx.notify();
        }
    }

    pub(crate) fn drawing_undo(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane
            && pane.undo()
        {
            self.on_drawing_edited(cx);
        }
    }

    pub(crate) fn drawing_redo(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane
            && pane.redo()
        {
            self.on_drawing_edited(cx);
        }
    }

    pub(crate) fn drawing_delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        let Some(selected) = pane.selected.clone() else {
            return;
        };
        pane.push_undo();
        for element in pane.drawing.elements_mut() {
            if crate::excalidraw::el_str(element, "id") == Some(selected.as_str())
                && let Some(object) = element.as_object_mut()
            {
                object.insert("isDeleted".into(), serde_json::json!(true));
                crate::excalidraw::bump_version(object);
            }
        }
        pane.selected = None;
        self.on_drawing_edited(cx);
    }

    /// Topmost live element under a scene point, if any.
    fn drawing_hit(&self, point: (f32, f32)) -> Option<String> {
        let pane = self.drawing_pane.as_ref()?;
        let slack = 6.0 / pane.camera.get().2;
        pane.drawing
            .elements()
            .iter()
            .rev()
            .find(|element| crate::excalidraw::el_hit(element, point, slack))
            .and_then(|element| crate::excalidraw::el_str(element, "id").map(str::to_string))
    }

    pub(crate) fn drawing_mouse_down(
        &mut self,
        event: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::excalidraw::{Drag, Tool};
        let (tool, point) = {
            let Some(pane) = &mut self.drawing_pane else {
                return;
            };
            window.focus(&pane.focus.clone(), cx);
            cx.stop_propagation();
            (pane.tool, pane.to_scene(event.position))
        };
        if event.button == gpui::MouseButton::Middle
            || tool == Tool::Hand
            || self
                .drawing_pane
                .as_ref()
                .is_some_and(|pane| pane.space_pan)
        {
            if let Some(pane) = &mut self.drawing_pane {
                pane.drag = Some(Drag::Pan {
                    last: (f32::from(event.position.x), f32::from(event.position.y)),
                });
            }
            return;
        }
        match tool {
            Tool::Select => {
                if event.click_count >= 2 {
                    // Double-click: text edits, anything else selects.
                    if let Some(id) = self.drawing_hit(point) {
                        let is_text = self.drawing_pane.as_ref().is_some_and(|pane| {
                            pane.drawing.elements().iter().any(|element| {
                                crate::excalidraw::el_str(element, "id") == Some(id.as_str())
                                    && crate::excalidraw::el_kind(element) == "text"
                            })
                        });
                        if is_text {
                            self.drawing_begin_text(id, window, cx);
                            return;
                        }
                    }
                }
                match self.drawing_hit(point) {
                    Some(id) => {
                        if let Some(pane) = &mut self.drawing_pane {
                            pane.selected = Some(id.clone());
                            pane.push_undo();
                            pane.drag = Some(Drag::Move { id, last: point });
                        }
                    }
                    None => {
                        if let Some(pane) = &mut self.drawing_pane {
                            pane.selected = None;
                            pane.drag = Some(Drag::Pan {
                                last: (f32::from(event.position.x), f32::from(event.position.y)),
                            });
                        }
                    }
                }
            }
            Tool::Eraser => {
                if let Some(pane) = &mut self.drawing_pane {
                    pane.push_undo();
                    pane.drag = Some(Drag::Erase);
                }
                self.drawing_erase_at(point, cx);
            }
            Tool::Text => {
                let id = {
                    let Some(pane) = &mut self.drawing_pane else {
                        return;
                    };
                    pane.push_undo();
                    pane.counter += 1;
                    let id = crate::excalidraw::mint_id(pane.counter);
                    if let Some(element) = crate::excalidraw::make_element(
                        &pane.drawing.scene,
                        Tool::Text,
                        id.clone(),
                        point,
                        point,
                        None,
                        pane.counter,
                    ) {
                        pane.drawing.elements_mut().push(element);
                    }
                    pane.selected = Some(id.clone());
                    id
                };
                self.on_drawing_edited(cx);
                self.drawing_begin_text(id, window, cx);
            }
            tool @ (Tool::Hand
            | Tool::Rectangle
            | Tool::Diamond
            | Tool::Ellipse
            | Tool::Arrow
            | Tool::Line
            | Tool::Freedraw
            | Tool::Frame) => {
                if let Some(pane) = &mut self.drawing_pane {
                    pane.drag = Some(Drag::Draw {
                        start: point,
                        current: point,
                        points: vec![point],
                    });
                    let _ = tool;
                }
            }
        }
        cx.notify();
    }

    fn drawing_erase_at(&mut self, point: (f32, f32), cx: &mut Context<Self>) {
        let Some(id) = self.drawing_hit(point) else {
            return;
        };
        if let Some(pane) = &mut self.drawing_pane {
            for element in pane.drawing.elements_mut() {
                if crate::excalidraw::el_str(element, "id") == Some(id.as_str())
                    && let Some(object) = element.as_object_mut()
                {
                    object.insert("isDeleted".into(), serde_json::json!(true));
                    crate::excalidraw::bump_version(object);
                }
            }
            if pane.selected.as_deref() == Some(id.as_str()) {
                pane.selected = None;
            }
        }
        self.on_drawing_edited(cx);
    }

    pub(crate) fn drawing_mouse_move(
        &mut self,
        event: &gpui::MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        use crate::excalidraw::Drag;
        let (drag, point) = {
            let Some(pane) = &mut self.drawing_pane else {
                return;
            };
            let Some(drag) = pane.drag.clone() else {
                return;
            };
            (drag, pane.to_scene(event.position))
        };
        if matches!(drag, Drag::Erase) {
            self.drawing_erase_at(point, cx);
            return;
        }
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        match drag {
            Drag::Pan { last } => {
                let now = (f32::from(event.position.x), f32::from(event.position.y));
                let (pan_x, pan_y, zoom) = pane.camera.get();
                pane.camera.set((
                    pan_x - (now.0 - last.0) / zoom,
                    pan_y - (now.1 - last.1) / zoom,
                    zoom,
                ));
                pane.drag = Some(Drag::Pan { last: now });
                cx.notify();
            }
            Drag::Move { id, last } => {
                let (dx, dy) = (point.0 - last.0, point.1 - last.1);
                if dx != 0.0 || dy != 0.0 {
                    for element in pane.drawing.elements_mut() {
                        if crate::excalidraw::el_str(element, "id") == Some(id.as_str()) {
                            crate::excalidraw::move_element(element, dx, dy);
                        }
                    }
                    pane.drag = Some(Drag::Move { id, last: point });
                    self.on_drawing_edited(cx);
                }
            }
            Drag::Draw {
                start, mut points, ..
            } => {
                if pane.tool == crate::excalidraw::Tool::Freedraw {
                    let far = points.last().is_none_or(|last| {
                        (point.0 - last.0).powi(2) + (point.1 - last.1).powi(2) > 4.0
                    });
                    if far {
                        points.push(point);
                    }
                }
                pane.drag = Some(Drag::Draw {
                    start,
                    current: point,
                    points,
                });
                cx.notify();
            }
            Drag::Erase => {}
        }
    }

    pub(crate) fn drawing_mouse_up(&mut self, event: &gpui::MouseUpEvent, cx: &mut Context<Self>) {
        use crate::excalidraw::{Drag, Tool};
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        let Some(drag) = pane.drag.take() else {
            return;
        };
        if let Drag::Draw {
            start,
            current,
            points,
        } = drag
        {
            let tool = pane.tool;
            let dragged = (current.0 - start.0).abs() > 2.0 || (current.1 - start.1).abs() > 2.0;
            if dragged || tool == Tool::Freedraw && points.len() > 1 {
                pane.push_undo();
                pane.counter += 1;
                let id = crate::excalidraw::mint_id(pane.counter);
                let stroke = (tool == Tool::Freedraw).then_some(points.as_slice());
                if let Some(element) = crate::excalidraw::make_element(
                    &pane.drawing.scene,
                    tool,
                    id.clone(),
                    start,
                    current,
                    stroke,
                    pane.counter,
                ) {
                    pane.drawing.elements_mut().push(element);
                    pane.selected = Some(id);
                }
                if !pane.locked {
                    pane.tool = Tool::Select;
                }
                self.on_drawing_edited(cx);
                return;
            }
        }
        cx.notify();
        let _ = event;
    }

    pub(crate) fn drawing_scroll(&mut self, event: &gpui::ScrollEvent, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        cx.stop_propagation();
        let delta = event.delta.pixel_delta(px(16.0));
        let y: f32 = delta.y.into();
        if y == 0.0 {
            return;
        }
        // Zoom about the pointer: the scene point under it stays put.
        let before = pane.to_scene(event.position);
        let factor = if y > 0.0 { 1.1 } else { 1.0 / 1.1 };
        let (pan_x, pan_y, zoom) = pane.camera.get();
        pane.camera
            .set((pan_x, pan_y, (zoom * factor).clamp(0.05, 8.0)));
        let after = pane.to_scene(event.position);
        let (pan_x, pan_y, zoom) = pane.camera.get();
        pane.camera
            .set((pan_x + before.0 - after.0, pan_y + before.1 - after.1, zoom));
        cx.notify();
    }

    pub(crate) fn drawing_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::excalidraw::Tool;
        if self.drawing_pane.is_none() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if key == "space" {
            if let Some(pane) = &mut self.drawing_pane {
                pane.space_pan = true;
            }
            cx.stop_propagation();
            return;
        }
        if modifiers.control || modifiers.platform {
            match key {
                "z" if modifiers.shift => self.drawing_redo(cx),
                "z" => self.drawing_undo(cx),
                "y" => self.drawing_redo(cx),
                "s" => {
                    self.drawing_save_now(cx);
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        match key {
            "delete" | "backspace" => self.drawing_delete_selected(cx),
            "escape" => {
                if let Some(pane) = &mut self.drawing_pane {
                    pane.selected = None;
                    pane.tool = Tool::Select;
                }
                cx.notify();
            }
            "enter" => {
                if let Some(id) = self
                    .drawing_pane
                    .as_ref()
                    .and_then(|pane| pane.selected.clone())
                {
                    self.drawing_begin_text(id, window, cx);
                }
            }
            _ => {
                if let Some(tool) = Tool::from_key(key) {
                    self.drawing_set_tool(tool, cx);
                } else {
                    return;
                }
            }
        }
        cx.stop_propagation();
    }

    fn drawing_begin_text(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        let text = pane
            .drawing
            .elements()
            .iter()
            .find(|element| crate::excalidraw::el_str(element, "id") == Some(id.as_str()))
            .and_then(|element| crate::excalidraw::el_str(element, "text"))
            .unwrap_or_default()
            .to_string();
        pane.editing_text = Some(id);
        let field = pane.text_field.clone();
        field.update(cx, |field, cx| {
            field.set_content(text, cx);
            let end = field.content().len();
            field.select(0..end, cx);
        });
        let handle = field.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn drawing_text_changed(&mut self, value: String, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        let Some(id) = pane.editing_text.clone() else {
            return;
        };
        for element in pane.drawing.elements_mut() {
            if crate::excalidraw::el_str(element, "id") == Some(id.as_str())
                && let Some(object) = element.as_object_mut()
            {
                object.insert("text".into(), serde_json::json!(value));
                object.insert("originalText".into(), serde_json::json!(value));
                // Rough auto-size: Excalidraw remeasures on load, and
                // our painter wraps by lines, so an estimate suffices.
                let lines = value.lines().count().max(1) as f32;
                let widest = value
                    .lines()
                    .map(|line| line.chars().count())
                    .max()
                    .unwrap_or(0);
                object.insert(
                    "width".into(),
                    serde_json::json!((widest as f32 * 11.0).max(40.0)),
                );
                object.insert("height".into(), serde_json::json!(lines * 25.0));
                crate::excalidraw::bump_version(object);
            }
        }
        self.on_drawing_edited(cx);
    }

    pub(crate) fn drawing_toggle_lock(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane {
            pane.locked = !pane.locked;
            cx.notify();
        }
    }

    pub(crate) fn drawing_toggle_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane {
            pane.menu_open = !pane.menu_open;
            cx.notify();
        }
    }

    /// Image insert: an image element needs a file in the scene's
    /// `files` map; until the picker lands, say so rather than
    /// dropping a broken placeholder into the drawing.
    pub(crate) fn drawing_insert_image(&mut self, cx: &mut Context<Self>) {
        self.show_notice(
            "Insert image is not wired yet — embed the drawing or paste into a note",
            cx,
        );
    }

    /// Fullscreen canvas: both sidebars away (or back).
    pub(crate) fn drawing_toggle_fullscreen(&mut self, cx: &mut Context<Self>) {
        let show = !(self.left_open || self.right_open);
        self.left_open = show;
        self.right_open = show;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn drawing_toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.right_open = !self.right_open;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn drawing_key_up(&mut self, event: &gpui::KeyUpEvent, cx: &mut Context<Self>) {
        if event.keystroke.key == "space"
            && let Some(pane) = &mut self.drawing_pane
        {
            pane.space_pan = false;
            cx.notify();
        }
    }

    pub(crate) fn drawing_finish_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane {
            pane.editing_text = None;
            pane.tool = crate::excalidraw::Tool::Select;
            let handle = pane.focus.clone();
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    // ---- bases ------------------------------------------------------------
    //
    // A `.base` file open in the editor area (see `bases.rs`). Like the
    // canvas it replaces the editor rather than taking a tab, but view
    // edits (sort, group, limit, add/delete view) write through to the
    // YAML at once, so there is no dirty guard on the way out — the
    // file on disk is always the view on screen.

    pub(crate) fn base_pane(&self) -> Option<&crate::bases::BasePane> {
        self.base_pane.as_ref()
    }

    /// Palette "New base": an `Untitled.base` in the vault root, opened.
    pub(crate) fn create_base(&mut self, cx: &mut Context<Self>) {
        self.create_base_in(None, cx);
    }

    /// Palette "Open base": the first base in the vault (the explorer
    /// opens any specific one), creating one when the vault has none.
    pub(crate) fn open_base_command(&mut self, cx: &mut Context<Self>) {
        if self.base_pane.is_some() {
            cx.notify();
            return;
        }
        let mut bases: Vec<PathBuf> = self
            .attachments
            .iter()
            .filter(|a| a.kind == crate::attachments::Kind::Base)
            .map(|a| a.path.clone())
            .collect();
        bases.sort();
        match bases.into_iter().next() {
            Some(path) => self.open_base_path(path, cx),
            None => self.create_base(cx),
        }
    }

    fn create_base_in(&mut self, folder: Option<usize>, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to create a base", cx);
            return;
        };
        if !self.leave_panes(cx) {
            return;
        }
        let dir = folder
            .and_then(|folder| self.folders.get(folder))
            .and_then(|folder| folder.path.clone())
            .unwrap_or_else(|| vault.clone());
        let taken: Vec<String> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        let name = crate::bases::new_base_name(taken.iter().map(String::as_str));
        let path = dir.join(&name);
        let text = crate::bases::default_base_text();
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.own_writes.record_write(&path, hash);
        if let Err(error) = crate::save::atomic_write(&path, &text) {
            self.show_notice(format!("Could not create {name}: {error}"), cx);
            return;
        }
        if !self.attachments.iter().any(|a| a.path == path) {
            let folder = self.ensure_folder_for_path(&path);
            self.attachments.push(AttachmentFile {
                name,
                path: path.clone(),
                folder,
                kind: crate::attachments::Kind::Base,
            });
        }
        self.refresh_git_status(cx);
        self.open_base_path(path, cx);
    }

    /// Open `path` as the base pane. A file that cannot be read is
    /// refused; one whose YAML does not parse opens showing the error
    /// and refuses edits, so nothing overwrites it.
    pub(crate) fn open_base_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self
            .base_pane
            .as_ref()
            .is_some_and(|pane| pane.path == path)
        {
            self.graph = None;
            self.attachment_preview = None;
            cx.notify();
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Base")
            .to_string();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                self.show_notice(format!("Could not open {name}: {error}"), cx);
                return;
            }
        };
        self.base_pane = Some(crate::bases::BasePane::new(path, name, &text));
        self.graph = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        cx.notify();
    }

    pub(crate) fn base_close(&mut self, cx: &mut Context<Self>) {
        if self.base_pane.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn base_switch_view(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.base_pane
            && index < pane.base.views.len()
        {
            pane.active_view = index;
            cx.notify();
        }
    }

    /// Add a table/cards view copying the active view's columns, switch
    /// to it, and write the file (write-through, like every view edit).
    pub(crate) fn base_add_view(&mut self, kind: &str, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        if pane.parse_error.is_some() {
            return;
        }
        let order = pane
            .view()
            .map(|view| view.order.clone())
            .unwrap_or_else(|| vec!["file.name".to_string()]);
        let label = if kind == "cards" { "Cards" } else { "Table" };
        let mut name = label.to_string();
        let mut n = 2usize;
        while pane.base.views.iter().any(|view| view.name == name) {
            name = format!("{label} {n}");
            n += 1;
        }
        pane.base.views.push(crate::bases::View {
            kind: kind.to_string(),
            name,
            order,
            sort: Vec::new(),
            group_by: None,
            limit: None,
            filters: None,
            extra: Vec::new(),
        });
        pane.active_view = pane.base.views.len() - 1;
        self.base_write_through(cx);
    }

    pub(crate) fn base_delete_view(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        if pane.parse_error.is_some() || pane.base.views.len() <= 1 {
            return;
        }
        pane.base.views.remove(pane.active_view);
        pane.active_view = pane.active_view.min(pane.base.views.len() - 1);
        self.base_write_through(cx);
    }

    /// A heading click: sort by that column, flipping direction when
    /// it is already the sort column (`ui::table::next_sort`
    /// semantics), persisted into the view's YAML.
    pub(crate) fn base_toggle_sort(&mut self, column: String, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        if pane.parse_error.is_some() {
            return;
        }
        let Some(view) = pane.base.views.get_mut(pane.active_view) else {
            return;
        };
        let ascending = match view.sort.first() {
            Some(spec) if spec.property == column => !spec.ascending,
            _ => true,
        };
        view.sort = vec![crate::bases::SortSpec {
            property: column,
            ascending,
            extra: Vec::new(),
        }];
        self.base_write_through(cx);
    }

    /// Cycle group-by through none and the view's columns.
    pub(crate) fn base_cycle_group(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        if pane.parse_error.is_some() {
            return;
        }
        let Some(view) = pane.base.views.get_mut(pane.active_view) else {
            return;
        };
        let choices: Vec<Option<String>> = std::iter::once(None)
            .chain(
                view.order
                    .iter()
                    .filter(|column| column.as_str() != "file.name")
                    .cloned()
                    .map(Some),
            )
            .collect();
        let current = view.group_by.as_ref().map(|spec| spec.property.clone());
        let at = choices
            .iter()
            .position(|choice| *choice == current)
            .unwrap_or(0);
        let next = choices[(at + 1) % choices.len()].clone();
        view.group_by = next.map(|property| crate::bases::SortSpec {
            property,
            ascending: true,
            extra: Vec::new(),
        });
        self.base_write_through(cx);
    }

    /// Cycle the row limit: none, 10, 25, 50, 100.
    pub(crate) fn base_cycle_limit(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        if pane.parse_error.is_some() {
            return;
        }
        let Some(view) = pane.base.views.get_mut(pane.active_view) else {
            return;
        };
        view.limit = match view.limit {
            None => Some(10),
            Some(10) => Some(25),
            Some(25) => Some(50),
            Some(50) => Some(100),
            Some(_) => None,
        };
        self.base_write_through(cx);
    }

    /// Write the open base back to its file after a view edit,
    /// refusing to silently overwrite an external edit (the canvas
    /// save's rule). The in-memory view stays as edited either way;
    /// the notice says why it did not land.
    fn base_write_through(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        pane.version = pane.version.wrapping_add(1);
        let (path, name, text, baseline) = (
            pane.path.clone(),
            pane.name.clone(),
            pane.base.to_text(),
            pane.disk_hash,
        );
        let current = crate::watcher::disk_hash(&path);
        if crate::watcher::save_decision(baseline, current, false)
            == crate::watcher::SaveDecision::RefuseChangedOnDisk
        {
            self.show_notice(
                format!(
                    "'{name}' changed on disk — view edit not saved; reopen the base to reload it"
                ),
                cx,
            );
            cx.notify();
            return;
        }
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.own_writes.record_write(&path, hash);
        match crate::save::atomic_write(&path, &text) {
            Ok(()) => {
                if let Some(pane) = &mut self.base_pane
                    && pane.path == path
                {
                    pane.disk_hash = Some(hash);
                }
                self.refresh_git_status(cx);
            }
            Err(error) => {
                self.show_notice(format!("Could not save '{name}': {error}"), cx);
            }
        }
        cx.notify();
    }

    /// A row/card click: open that note (leaving the base behind).
    pub(crate) fn base_open_note(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match self
            .notes
            .iter()
            .position(|note| note.path.as_ref() == Some(&path))
        {
            Some(note) => self.show(note, cx),
            None => self.show_notice(format!("{} is no longer in the vault", path.display()), cx),
        }
    }

    /// Add a card of `kind` at the middle of the view. A note card
    /// points at the active note (the explorer's notes are the picker
    /// Obsidian shows; here the active note plus drag-and-drop cover
    /// it without a modal). Text and link cards open for typing.
    pub(crate) fn canvas_add_card(
        &mut self,
        kind: crate::canvas_pane::CardKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::canvas_pane::CardKind;
        let file = match kind {
            CardKind::File => {
                let Some(vault) = self.vault_path.clone() else {
                    self.show_notice("Open a vault to add a note card", cx);
                    return;
                };
                let Some(path) = self.active_note_path() else {
                    self.show_notice(
                        "Open a note first — the note card points at the active note",
                        cx,
                    );
                    return;
                };
                Some(crate::canvas_pane::file_card_value(&vault, &path))
            }
            CardKind::Text | CardKind::Link | CardKind::Group => None,
        };
        let Some(pane) = &self.canvas_pane else {
            return;
        };
        let view = pane.view.clone();
        let added = view.update(cx, |view, cx| {
            view.update_editor(cx, |editor| {
                let node = crate::canvas_pane::make_card(
                    kind,
                    editor.canvas().mint(),
                    editor.center(),
                    file,
                );
                let id = node.id.clone();
                editor.submit([canvas::Change::AddNode { node, index: None }]);
                editor.select(Some(id.clone()));
                id
            })
        });
        if matches!(kind, CardKind::Text | CardKind::Link) {
            view.update(cx, |view, cx| view.edit_added(Some(added), window, cx));
        } else {
            self.focus_canvas_next = true;
        }
        cx.notify();
    }

    pub(crate) fn canvas_delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &self.canvas_pane {
            let view = pane.view.clone();
            view.update(cx, |view, cx| {
                view.update_editor(cx, canvas::CanvasEditor::remove_selected);
            });
            self.focus_canvas_next = true;
            cx.notify();
        }
    }

    pub(crate) fn canvas_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &self.canvas_pane {
            let view = pane.view.clone();
            view.update(cx, |view, cx| {
                view.update_editor(cx, canvas::CanvasEditor::fit);
            });
            cx.notify();
        }
    }

    /// Files dropped on the board become file cards where they landed
    /// (vault-relative when they live in the vault).
    fn canvas_drop_files(
        &mut self,
        at: gpui::Point<f32>,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = &self.canvas_pane else {
            return;
        };
        let vault = self.vault_path.clone().unwrap_or_default();
        let view = pane.view.clone();
        let at = (at.x.round() as i64, at.y.round() as i64);
        view.update(cx, |view, cx| {
            view.update_editor(cx, |editor| {
                let ids = editor.canvas().mint_n(paths.len());
                let mut changes = Vec::new();
                for (offset, (path, id)) in paths.iter().zip(ids).enumerate() {
                    let step = i64::try_from(offset).unwrap_or(0) * 24;
                    changes.push(canvas::Change::AddNode {
                        node: crate::canvas_pane::make_card(
                            crate::canvas_pane::CardKind::File,
                            id,
                            (at.0 + step, at.1 + step),
                            Some(crate::canvas_pane::file_card_value(&vault, path)),
                        ),
                        index: None,
                    });
                }
                editor.submit(changes);
            });
        });
        cx.notify();
    }

    /// A file card was double-clicked: open what it points at — a note
    /// in its tab, another canvas in the pane, an image as a preview,
    /// anything else in the default app.
    fn open_canvas_file_card(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(pane) = &self.canvas_pane else {
            return;
        };
        let file = pane
            .view
            .read(cx)
            .editor()
            .canvas()
            .node(id)
            .and_then(|node| node.file.clone());
        let Some(file) = file else {
            return;
        };
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let Some(target) = crate::canvas_pane::file_card_target(&vault, &file) else {
            self.show_notice(format!("'{file}' points outside the vault"), cx);
            return;
        };
        if crate::canvas_pane::is_canvas_path(&target) {
            self.open_canvas_path(target, cx);
        } else if crate::bases::is_base_path(&target) {
            self.open_base_path(target, cx);
        } else if let Some(note) = self.note_index_for_path(&target) {
            self.show(note, cx);
        } else if crate::attachments::classify(&target) == crate::attachments::Kind::Image
            && target.is_file()
        {
            if self.leave_panes(cx) {
                self.attachment_preview = Some(target);
                cx.notify();
            }
        } else if target.is_file() {
            self.open_path_in_default_app(&target, cx);
        } else {
            self.show_notice(format!("'{file}' was not found in this vault"), cx);
        }
    }

    /// Open the board's context menu (deferred from the event, which
    /// carries no window). Called from `render`.
    fn open_pending_canvas_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((position, at, item)) = self.pending_canvas_menu.take() else {
            return;
        };
        if self.canvas_pane.is_none() {
            return;
        }
        use canvas::Item;
        let items = match &item {
            None => vec![
                menu::Item::action("Add text card").with_icon(glyph::SquarePen),
                menu::Item::action("Add link card").with_icon(glyph::Link2),
                menu::Item::action("Add group").with_icon(glyph::SquareDashed),
                menu::Item::Separator,
                menu::Item::action("Fit view").with_icon(glyph::Square),
            ],
            Some(Item::Node(_)) => vec![
                menu::Item::action("Open").with_icon(glyph::ExternalLink),
                menu::Item::action("Edit").with_icon(glyph::Pencil),
                menu::Item::Separator,
                menu::Item::action("Duplicate").with_icon(glyph::CopyPlus),
                menu::Item::action("Delete")
                    .with_icon(glyph::Trash)
                    .danger(),
                menu::Item::Separator,
                menu::Item::action("Fit view").with_icon(glyph::Square),
            ],
            Some(Item::Edge(_)) => vec![
                menu::Item::action("Delete edge")
                    .with_icon(glyph::Trash)
                    .danger(),
                menu::Item::Separator,
                menu::Item::action("Fit view").with_icon(glyph::Square),
            ],
        };
        let key = CanvasMenuKey {
            at: (at.x.round() as i64, at.y.round() as i64),
            item: item.clone(),
        };
        self.canvas_menu_key = Some(key.clone());
        let at = key.at;
        self.canvas_menu.open(
            key,
            Place::At(position),
            items,
            move |this, path, window, cx| {
                this.handle_canvas_menu(item.as_ref(), at, path, window, cx);
            },
            window,
            cx,
        );
    }

    fn handle_canvas_menu(
        &mut self,
        item: Option<&canvas::Item>,
        at: (i64, i64),
        path: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::canvas_pane::CardKind;
        use canvas::Item;
        let Some(&index) = path.first() else {
            return;
        };
        match (item, index) {
            (None, 0) => self.canvas_add_card_at(CardKind::Text, at, window, cx),
            (None, 1) => self.canvas_add_card_at(CardKind::Link, at, window, cx),
            (None, 2) => self.canvas_add_card_at(CardKind::Group, at, window, cx),
            (None, 4) => self.canvas_fit(cx),
            (Some(Item::Node(id)), 0) => {
                let id = id.clone();
                if let Some(pane) = &self.canvas_pane {
                    let view = pane.view.clone();
                    view.update(cx, |view, cx| {
                        view.open_node(&id, window, cx);
                    });
                }
            }
            (Some(Item::Node(_)), 1) => {
                if let Some(pane) = &self.canvas_pane {
                    let view = pane.view.clone();
                    view.update(cx, |view, cx| view.edit_selected(window, cx));
                }
            }
            (Some(Item::Node(_)), 3) => {
                if let Some(pane) = &self.canvas_pane {
                    let view = pane.view.clone();
                    view.update(cx, |view, cx| {
                        view.update_editor(cx, canvas::CanvasEditor::duplicate);
                    });
                }
            }
            (Some(Item::Node(_)), 4) | (Some(Item::Edge(_)), 0) => {
                self.canvas_delete_selected(cx);
            }
            (Some(Item::Node(_)), 6) | (Some(Item::Edge(_)), 2) => self.canvas_fit(cx),
            _ => {}
        }
    }

    /// A card added from the context menu, where the press landed.
    fn canvas_add_card_at(
        &mut self,
        kind: crate::canvas_pane::CardKind,
        at: (i64, i64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = &self.canvas_pane else {
            return;
        };
        let view = pane.view.clone();
        let added = view.update(cx, |view, cx| {
            view.update_editor(cx, |editor| {
                let node = crate::canvas_pane::make_card(kind, editor.canvas().mint(), at, None);
                let id = node.id.clone();
                editor.submit([canvas::Change::AddNode { node, index: None }]);
                editor.select(Some(id.clone()));
                id
            })
        });
        view.update(cx, |view, cx| view.edit_added(Some(added), window, cx));
        cx.notify();
    }

    fn render_commit_list(
        &self,
        theme: &Theme,
        state: &VersionHistoryState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Virtualised: only on-screen commit rows are built, so
        // paging in thousands of commits stays flat. Rows are a
        // fixed height (summary ellipsised) as uniform_list needs.
        let header = gpui::div()
            .px(px(16.0))
            .py(px(8.0))
            .text_size(px(11.0))
            .text_color(if state.loading {
                theme.accent
            } else {
                theme.text_muted
            })
            .child(state.progress_label.clone());
        let view = cx.entity().downgrade();
        let list = ui::list::virtual_list(
            "vh-commits",
            state.commits.len(),
            px(56.0),
            &state.commit_scroll,
            move |range, _window, cx| {
                let Some(view) = view.upgrade() else {
                    return Vec::new();
                };
                view.update(cx, |this, cx| {
                    let theme = Theme::of(cx).clone();
                    let Some(state) = this.version_history.as_ref() else {
                        return Vec::new();
                    };
                    range
                        .filter_map(|i| {
                            let commit = state.commits.get(i)?;
                            let selected = state.selected == Some(i);
                            Some(
                                gpui::div()
                                    .id(("vh-commit", i))
                                    .mx(px(8.0))
                                    .my(px(2.0))
                                    .h(px(52.0))
                                    .rounded(px(8.0))
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(if selected {
                                        theme.border
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .when(selected, |d| d.bg(theme.card_selected_bg()))
                                    .when(!selected, |d| d.hover(|s| s.bg(theme.element_hover)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_version_history_commit(i, cx)
                                    }))
                                    .child(
                                        stack::column()
                                            .gap(px(3.0))
                                            .child(
                                                gpui::div()
                                                    .text_color(theme.text)
                                                    .text_size(px(13.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .child(commit.summary.clone()),
                                            )
                                            .child(
                                                gpui::div()
                                                    .flex()
                                                    .gap(px(8.0))
                                                    .text_color(theme.text_muted)
                                                    .text_size(px(11.0))
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .child(commit.short_hash.clone())
                                                    .child("•")
                                                    .child(commit.author.clone())
                                                    .child("•")
                                                    .child(commit.date.clone()),
                                            ),
                                    ),
                            )
                        })
                        .collect::<Vec<_>>()
                })
            },
        );
        let mut column = stack::column().h_full().min_h_0().child(header);
        if state.commits.is_empty() && !state.loading {
            column = column.child(
                gpui::div()
                    .px(px(16.0))
                    .py(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(if state.is_repo == Some(false) {
                        "Not a git repository — initialise one from the Git panel to track versions."
                    } else {
                        "No commits for this file yet."
                    }),
            );
        }
        column = column.child(gpui::div().relative().flex_1().min_h_0().child(list));
        if let Some(total) = state.total_commits
            && total > state.commits.len()
        {
            column = column.child(
                gpui::div()
                    .px(px(16.0))
                    .py(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        gpui::div()
                            .text_size(px(11.0))
                            .text_color(theme.text_faint)
                            .child(format!(
                                "Showing newest {} of {total} commits",
                                state.commits.len()
                            )),
                    )
                    .child(
                        gpui::div()
                            .id("vh-load-more")
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .text_size(px(11.0))
                            .cursor_pointer()
                            .bg(theme.surface_raised)
                            .text_color(theme.text_muted)
                            .hover(|s| s.bg(theme.element_hover))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.load_more_history_commits(cx)),
                            )
                            .child(if state.loading_more {
                                "Loading…"
                            } else {
                                "Load older commits"
                            }),
                    ),
            );
        }
        column.into_any_element()
    }

    fn render_version_history(
        &self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(state) = &self.version_history else {
            return gpui::div().into_any_element();
        };

        let mode = state.mode;
        let show_commits = state.show_commits;
        let additions = state.additions;
        let deletions = state.deletions;
        let title = state.title.clone();
        let path = state.path.display().to_string();
        let selected_commit = state.selected.and_then(|i| state.commits.get(i));

        let mode_btn = |label: &'static str, m: DiffViewMode, theme: &Theme| {
            let active = mode == m;
            gpui::div()
                .id(SharedString::from(format!("vh-mode-{label}")))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .text_size(px(11.0))
                .cursor_pointer()
                .bg(if active {
                    theme.accent
                } else {
                    theme.surface_raised
                })
                .text_color(if active {
                    theme.on_accent
                } else {
                    theme.text_muted
                })
                .hover(|s| {
                    s.bg(if active {
                        theme.accent
                    } else {
                        theme.element_hover
                    })
                })
                .on_click(
                    cx.listener(move |this, _, _, cx| this.toggle_version_history_mode(m, cx)),
                )
                .child(label)
        };

        let commits_toggle = {
            let active = show_commits;
            gpui::div()
                .id("vh-toggle-commits")
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .text_size(px(11.0))
                .cursor_pointer()
                .bg(if active {
                    theme.surface_raised
                } else {
                    theme.element_hover
                })
                .text_color(theme.text_muted)
                .hover(|s| s.bg(theme.element_hover))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_version_history_commits(cx)))
                .child(if show_commits {
                    "Hide commits"
                } else {
                    "Show commits"
                })
        };

        let header = gpui::div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(theme.border_faint)
            .bg(theme.content_bg())
            .child(
                shell::icon(theme, self.painter, "vh-back", glyph::ChevronLeft, false)
                    .id("vh-back")
                    .tooltip(|window, cx| Tooltip::text("Back to note", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.close_version_history(cx))),
            )
            .child(
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(
                        stack::row()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                gpui::div()
                                    .text_color(theme.text)
                                    .text_size(px(14.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(format!("Version history — {title}")),
                            )
                            .child(
                                gpui::div()
                                    .text_size(px(12.0))
                                    .text_color(theme.success)
                                    .child(format!("+{additions}")),
                            )
                            .child(
                                gpui::div()
                                    .text_size(px(12.0))
                                    .text_color(theme.danger)
                                    .child(format!("-{deletions}")),
                            ),
                    )
                    .child(
                        gpui::div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(if let Some(commit) = selected_commit {
                                format!("{}  •  {}  •  {}", path, commit.short_hash, commit.summary)
                            } else {
                                path
                            }),
                    ),
            )
            .child(
                gpui::div()
                    .id("vh-restore-version")
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .text_size(px(11.0))
                    .cursor_pointer()
                    .bg(theme.surface_raised)
                    .text_color(theme.text_muted)
                    .hover(|s| s.bg(theme.element_hover))
                    .tooltip(|window, cx| {
                        Tooltip::text(
                            "Restore this version (current text is snapshotted first)",
                            window,
                            cx,
                        )
                    })
                    .on_click(
                        cx.listener(|this, _, _, cx| this.request_restore_history_version(cx)),
                    )
                    .child("Restore this version"),
            )
            .child(commits_toggle)
            .child(
                gpui::div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(mode_btn("Split", DiffViewMode::Split, theme))
                    .child(mode_btn("Unified", DiffViewMode::Unified, theme)),
            );

        let diff_content = diff_view::render_rows(theme, &state.display);
        let diff_pane = gpui::div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                stack::column()
                    .size_full()
                    .child(
                        gpui::div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(14.0))
                            .py(px(8.0))
                            .border_b_1()
                            .border_color(theme.border_faint)
                            .bg(theme.sidebar_bg())
                            .child(
                                gpui::div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(match mode {
                                        DiffViewMode::Split => "Split diff",
                                        DiffViewMode::Unified => "Unified diff",
                                    }),
                            )
                            .child(
                                gpui::div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_faint)
                                    .child(format!("{} rows", state.display.len())),
                            ),
                    )
                    .child(
                        scroll::pane("vh-diff-scroll", Axes::Both)
                            .flex_1()
                            .min_h_0()
                            .child(gpui::div().min_w_full().child(diff_content)),
                    ),
            );

        let mut body = gpui::div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden();

        if show_commits {
            body = body.child(
                gpui::div()
                    .w(px(340.0))
                    .min_w(px(240.0))
                    .max_w(px(420.0))
                    .h_full()
                    .min_h_0()
                    .border_r_1()
                    .border_color(theme.border_faint)
                    .overflow_hidden()
                    .child(self.render_commit_list(theme, state, cx)),
            );
        }
        body = body.child(diff_pane);

        // Full-panel view (like a note/editor panel), not a modal overlay.
        gpui::div()
            .id("version-history-panel")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.content_bg())
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_mermaid_viewer(
        &mut self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(code) = self.mermaid_viewer.clone() else {
            return gpui::div().into_any_element();
        };

        let zoom = self.mermaid_viewer_zoom.clamp(0.25, 6.0);
        let png = markdown::fence::mermaid::png(&code, 14.0, theme, 2.5);
        let content: AnyElement = if let Some(bytes) = png {
            if let Ok(decoded) = image::load_from_memory(&bytes) {
                let rgba = decoded.to_rgba8();
                let (w, h) = rgba.dimensions();
                // png() rendered at 2.5x SVG pixels; display at a readable base size.
                let base_w = w as f32 / 2.5;
                let base_h = h as f32 / 2.5;
                let frame = image::Frame::new(rgba);
                let render = std::sync::Arc::new(gpui::RenderImage::new(vec![frame]));
                gpui::img(gpui::ImageSource::Render(render))
                    .w(gpui::px(base_w * zoom))
                    .h(gpui::px(base_h * zoom))
                    .max_w(gpui::px(base_w * zoom))
                    .max_h(gpui::px(base_h * zoom))
                    .into_any_element()
            } else {
                gpui::div()
                    .text_color(theme.text_muted)
                    .child("Could not render diagram.")
                    .into_any_element()
            }
        } else {
            gpui::div()
                .text_color(theme.danger)
                .child("Could not render diagram.")
                .into_any_element()
        };

        let zoom_label = format!("{}%", (zoom * 100.0).round() as i32);
        let make_zoom_btn = |id: &'static str, label: &'static str, next: f32| {
            let theme = theme.clone();
            gpui::div()
                .id(id)
                .px(gpui::px(10.0))
                .py(gpui::px(5.0))
                .rounded(gpui::px(8.0))
                .hover(|s| s.bg(theme.element_hover))
                .cursor_pointer()
                .text_color(theme.text_muted)
                .text_size(gpui::px(12.0))
                .child(label)
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mermaid_viewer_zoom = next.clamp(0.25, 6.0);
                    cx.notify();
                }))
        };

        let backdrop = gpui::div()
            .id("mermaid-viewer-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p(gpui::px(24.0))
            .bg(theme.scrim())
            // Block page scroll/interaction behind the modal.
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_mermaid_viewer(cx)),
            );

        let card = gpui::div()
            .id("mermaid-viewer-card")
            .max_w(gpui::px(1500.0))
            .max_h(gpui::px(940.0))
            .w_full()
            .h_full()
            .rounded(gpui::px(14.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_overlay)
            .overflow_hidden()
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                gpui::div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(
                        stack::row()
                            .items_center()
                            .justify_between()
                            .px(gpui::px(16.0))
                            .py(gpui::px(10.0))
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                gpui::div()
                                    .text_size(gpui::px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .child("Mermaid diagram"),
                            )
                            .child(
                                stack::row()
                                    .items_center()
                                    .gap(gpui::px(4.0))
                                    .child(make_zoom_btn(
                                        "mermaid-viewer-zoom-out",
                                        "−",
                                        (zoom / 1.2).max(0.25),
                                    ))
                                    .child(
                                        gpui::div()
                                            .min_w(gpui::px(52.0))
                                            .text_center()
                                            .text_size(gpui::px(12.0))
                                            .text_color(theme.text_muted)
                                            .child(zoom_label),
                                    )
                                    .child(make_zoom_btn(
                                        "mermaid-viewer-zoom-in",
                                        "+",
                                        (zoom * 1.2).min(6.0),
                                    ))
                                    .child({
                                        let theme = theme.clone();
                                        gpui::div()
                                            .id("mermaid-viewer-zoom-reset")
                                            .px(gpui::px(10.0))
                                            .py(gpui::px(5.0))
                                            .rounded(gpui::px(8.0))
                                            .hover(|s| s.bg(theme.element_hover))
                                            .cursor_pointer()
                                            .text_color(theme.text_muted)
                                            .text_size(gpui::px(12.0))
                                            .child("Reset")
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.mermaid_viewer_zoom = 1.0;
                                                this.mermaid_viewer_pan = gpui::Point::default();
                                                cx.notify();
                                            }))
                                    })
                                    .child(
                                        gpui::div()
                                            .id("mermaid-viewer-close")
                                            .ml(gpui::px(8.0))
                                            .px(gpui::px(10.0))
                                            .py(gpui::px(5.0))
                                            .rounded(gpui::px(8.0))
                                            .hover(|s| s.bg(theme.element_hover))
                                            .cursor_pointer()
                                            .text_color(theme.text_muted)
                                            .child("Close")
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.close_mermaid_viewer(cx)
                                            })),
                                    ),
                            ),
                    )
                    .child({
                        let pan = self.mermaid_viewer_pan;
                        let dragging = self.mermaid_viewer_drag.is_some();
                        gpui::div()
                            .id("mermaid-viewer-body")
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .overflow_hidden()
                            .cursor(if dragging {
                                gpui::CursorStyle::ClosedHand
                            } else {
                                gpui::CursorStyle::OpenHand
                            })
                            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                                cx.stop_propagation();
                                let delta = event.delta.pixel_delta(gpui::px(16.0));
                                let y: f32 = delta.y.into();
                                if y.abs() > 0.0 {
                                    let factor = if y > 0.0 { 1.08 } else { 1.0 / 1.08 };
                                    this.mermaid_viewer_zoom =
                                        (this.mermaid_viewer_zoom * factor).clamp(0.25, 6.0);
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.mermaid_viewer_drag =
                                        Some((event.position, this.mermaid_viewer_pan));
                                    cx.notify();
                                }),
                            )
                            .on_mouse_move(cx.listener(
                                |this, event: &gpui::MouseMoveEvent, _, cx| {
                                    let Some((from, pan)) = this.mermaid_viewer_drag else {
                                        return;
                                    };
                                    if !event.dragging() {
                                        return;
                                    }
                                    this.mermaid_viewer_pan = pan + (event.position - from);
                                    cx.notify();
                                },
                            ))
                            .on_mouse_up(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if this.mermaid_viewer_drag.take().is_some() {
                                        cx.notify();
                                    }
                                }),
                            )
                            .on_mouse_up_out(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if this.mermaid_viewer_drag.take().is_some() {
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(
                                gpui::div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .overflow_hidden()
                                    .child(
                                        gpui::div()
                                            .relative()
                                            .left(pan.x)
                                            .top(pan.y)
                                            .child(content),
                                    ),
                            )
                    }),
            );

        backdrop.child(card).into_any_element()
    }

    pub(crate) fn set_settings_tab(
        &mut self,
        tab: crate::settings::SettingsTab,
        cx: &mut Context<Self>,
    ) {
        self.settings.tab = tab;
        if tab == crate::settings::SettingsTab::Templates {
            // Refresh the template comboboxes from the folder as it is now.
            self.rebuild_period_template_comboboxes(cx);
        }
        cx.notify();
    }

    fn on_open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(cx);
    }

    fn on_close_settings(&mut self, _: &CloseSettings, _: &mut Window, cx: &mut Context<Self>) {
        // Escape dismisses the topmost dialog first.
        if self.template_prompt.is_some() {
            self.abort_template_prompt(cx);
            return;
        }
        if self.palette_open {
            self.close_palette(cx);
            return;
        }
        if self.capture.open {
            self.close_quick_capture(cx);
            return;
        }
        if self.find_is_open() {
            self.close_find(cx);
            return;
        }
        if self.template_picker_open {
            self.close_template_picker(cx);
            return;
        }
        if self.pending_delete.is_some() {
            self.cancel_delete(cx);
            return;
        }
        if self.git_escape(cx) {
            return;
        }
        if self.snapshot_browser.is_some() {
            self.close_snapshot_browser(cx);
            return;
        }
        if self.graph.is_some() && !self.settings.open && !self.help_open {
            self.graph_close(cx);
            return;
        }
        self.close_settings(cx);
    }

    // ---- the vault -------------------------------------------------------

    /// Load a note's frontmatter and body from disk if they are not in
    /// memory yet. Notes are created empty (see `read_note`) and read
    /// lazily, so every path that writes a note's content must call this
    /// first or it would write an empty body over the file. A note that
    /// is open or dirty already holds the live copy and is left alone.
    fn ensure_loaded(&mut self, note: usize) {
        if self.open.contains_key(&note) || self.dirty.contains(&note) {
            return;
        }
        let Some(current) = self.notes.get(note) else {
            return;
        };
        if !current.source.is_empty() || current.frontmatter.is_some() {
            return;
        }
        let Some(path) = current.path.clone() else {
            return;
        };
        if let Ok(contents) = std::fs::read_to_string(&path) {
            self.disk_hashes
                .insert(path, crate::watcher::content_hash(contents.as_bytes()));
            let (frontmatter, body) = frontmatter::split(&contents);
            self.notes[note].frontmatter = frontmatter;
            self.notes[note].source = body;
        }
    }

    /// Drop one open editor/document, unregistering its attachment
    /// target so the registry tracks open editors, not every editor
    /// ever created. Every `open.remove` goes through here.
    fn drop_open(&mut self, note: usize, cx: &App) -> Option<OpenNote> {
        let open = self.open.remove(&note)?;
        crate::attachments::unregister(cx, open.editor.entity_id());
        Some(open)
    }

    /// Drop every open editor (vault switch, tab restore).
    fn clear_open(&mut self, cx: &App) {
        for (_, open) in self.open.drain() {
            crate::attachments::unregister(cx, open.editor.entity_id());
        }
    }

    /// Release a closed note's in-memory body and frontmatter. The
    /// file on disk is the copy now; `ensure_loaded` reads it back
    /// on reopen, and search/backlinks/tags cover closed notes via
    /// the vault index. Keeping every ever-opened body resident made
    /// RSS grow with the number of distinct notes visited. Untitled
    /// notes (no file), missing files and conflicted notes keep
    /// theirs: for them memory may be the only copy.
    fn evict_closed_source(&mut self, note: usize) {
        if self.open.contains_key(&note)
            || self.missing.contains(&note)
            || self.conflicts.contains(&note)
        {
            return;
        }
        let Some(current) = self.notes.get_mut(note) else {
            return;
        };
        if current.path.as_deref().is_some_and(Path::is_file) {
            current.source = String::new();
            current.frontmatter = None;
        }
    }

    fn ensure_open(&mut self, note: usize, cx: &mut Context<Self>) {
        if self.open.contains_key(&note) {
            return;
        }
        // The editor gets the body only; frontmatter is kept aside on
        // the note and rejoined on save.
        self.ensure_loaded(note);
        let source = self.notes[note].source.clone();
        let scroll = ScrollHandle::new();
        let document = cx.new(|cx| Document::new(&source, cx));
        // Relative image links resolve against the note's own folder, so
        // `../attachments/pic.png` paints. A note with no file yet
        // resolves against the vault root, which is where its pasted
        // images are linked from.
        let base = self.note_dir(note);
        let editor = cx.new({
            let document = document.clone();
            let scroll = scroll.clone();
            move |cx| {
                let editor = Editor::for_document(document, cx).with_scroll(scroll);
                match base {
                    Some(base) => editor.with_base(base),
                    None => editor,
                }
            }
        });
        self.register_editor_target(note, editor.entity_id(), cx);
        // Fold settings from Settings, and this note's folds from the
        // last session, restored against the note as it stands.
        let fold_settings = self.fold_settings();
        let persisted = self.persisted_folds(note);
        editor.update(cx, |editor, cx| {
            editor.set_fold_settings(fold_settings, cx);
            let roots = crate::folding::restore(&editor.doc().blocks, &persisted);
            editor.set_folded_blocks(roots, cx);
        });
        cx.subscribe(&editor, move |this, editor, event: &editor::EditorEvent, cx| {
            if matches!(event, editor::EditorEvent::FoldsChanged) {
                this.note_folds_changed(note, &editor, cx);
            }
        })
        .detach();
        cx.subscribe(
            &document,
            move |this, _document, event: &DocumentEvent, cx| {
                if !event.edited() {
                    return;
                }
                let before = this.notes[note].source.clone();
                if let Some(open) = this.open.get(&note) {
                    this.notes[note].source = open.document.read(cx).source();
                }
                if this.lint_suppressed.remove(&note) {
                    // The linter's own format-on-save edit: the buffer
                    // is synced above, but the save that follows (or
                    // just landed) owns the dirty flag.
                    this.find_note_edited(note, cx);
                    return;
                }
                this.on_note_edited(note, cx);
                this.find_note_edited(note, cx);
                // A checkbox flip stamps (or un-stamps) the Tasks done
                // date. Deferred: applying inside the document's own
                // event would re-enter it, and the recompute against the
                // then-current text keeps typing done meanwhile intact.
                if crate::tasks::stamp_toggles(
                    &before,
                    &this.notes[note].source,
                    crate::tasks::today(),
                )
                .is_some()
                {
                    cx.spawn(async move |this, cx| {
                        this.update(cx, |this, cx| {
                            let Some(current) =
                                this.notes.get(note).map(|note| note.source.clone())
                            else {
                                return;
                            };
                            if let Some(stamped) = crate::tasks::stamp_toggles(
                                &before,
                                &current,
                                crate::tasks::today(),
                            ) {
                                this.apply_task_source(note, &stamped, cx);
                            }
                        })
                        .ok();
                    })
                    .detach();
                }
            },
        )
        .detach();
        self.open.insert(
            note,
            OpenNote {
                document,
                editor,
                scroll,
            },
        );
    }

    /// The folder relative links in `note` resolve against: the note's
    /// own folder, or the vault root for a note with no file yet.
    pub(crate) fn note_dir(&self, note: usize) -> Option<PathBuf> {
        self.notes
            .get(note)
            .and_then(|note| note.path.as_ref())
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .or_else(|| self.vault_path.clone())
    }

    /// Tell the attachment store where `editor`'s pasted/dropped pictures
    /// belong, from the current vault and attachments-folder setting.
    fn register_editor_target(&self, note: usize, editor: gpui::EntityId, cx: &mut App) {
        let (Some(vault), Some(note_dir)) = (self.vault_path.clone(), self.note_dir(note)) else {
            return;
        };
        crate::attachments::register(
            cx,
            editor,
            crate::attachments::Target {
                vault,
                folder: crate::attachments::effective_folder(&self.settings.attachments_folder),
                note_dir,
            },
        );
    }

    /// Re-point every open editor at the current vault/setting and base
    /// directory (vault switch, setting edit, note moved).
    fn refresh_attachment_targets(&mut self, cx: &mut Context<Self>) {
        let open: Vec<(usize, Entity<Editor>)> = self
            .open
            .iter()
            .map(|(note, open)| (*note, open.editor.clone()))
            .collect();
        for (note, editor) in open {
            self.register_editor_target(note, editor.entity_id(), cx);
            let base = self.note_dir(note);
            editor.update(cx, |editor, cx| editor.set_base(base, cx));
        }
    }

    /// One note moved/renamed: its editor's base and store target follow.
    fn refresh_editor_base(&mut self, note: usize, cx: &mut Context<Self>) {
        if let Some(open) = self.open.get(&note) {
            let editor = open.editor.clone();
            self.register_editor_target(note, editor.entity_id(), cx);
            let base = self.note_dir(note);
            editor.update(cx, |editor, cx| editor.set_base(base, cx));
        }
    }

    /// List files the image store just created (paste/drop) in the
    /// explorer, and surface store failures. The store runs inside the
    /// editor's update, so it queues these; the edit it causes lands here.
    fn drain_created_attachments(&mut self, cx: &mut Context<Self>) {
        for failure in crate::attachments::take_failures(cx) {
            self.set_status(failure, true);
        }
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let mut added = false;
        for path in crate::attachments::take_created(cx, &vault) {
            if self.attachments.iter().any(|a| a.path == path) || !path.is_file() {
                continue;
            }
            let folder = self.ensure_folder_for_path(&path);
            self.attachments.push(AttachmentFile {
                name: path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("attachment")
                    .to_string(),
                kind: crate::attachments::classify(&path),
                path,
                folder,
            });
            added = true;
        }
        if added {
            self.refresh_git_status(cx);
            cx.notify();
        }
    }

    /// A click on an attachment: images preview in the editor area,
    /// everything else opens in the system's default application.
    fn open_attachment(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(attachment) = self.attachments.get(index) else {
            return;
        };
        let path = attachment.path.clone();
        if attachment.kind == crate::attachments::Kind::Canvas {
            self.open_canvas_path(path, cx);
        } else if attachment.kind == crate::attachments::Kind::Base {
            self.open_base_path(path, cx);
        } else if attachment.kind == crate::attachments::Kind::Image
            || attachment.kind == crate::attachments::Kind::Pdf
        {
            if !self.leave_panes(cx) {
                return;
            }
            self.base_pane = None;
            self.history_tab_active = false;
            self.attachment_preview = Some(path);
            cx.notify();
        } else {
            self.open_path_in_default_app(&path, cx);
        }
    }

    fn open_path_in_default_app(&mut self, path: &Path, cx: &mut Context<Self>) {
        // `open_with_system` reports nothing back, so say what was asked
        // for rather than claiming it opened.
        cx.open_with_system(path);
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file");
        self.show_notice(format!("Opening {name} in the default app"), cx);
    }

    fn close_attachment_preview(&mut self, cx: &mut Context<Self>) {
        if self.attachment_preview.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn attachments_field(&self) -> Entity<TextField> {
        self.attachments_field.clone()
    }

    pub(crate) fn drawings_field(&self) -> Entity<TextField> {
        self.drawings_field.clone()
    }

    fn visit(&mut self, note: usize) {
        if self.history.get(self.history_at) == Some(&note) {
            return;
        }
        self.history.truncate(self.history_at + 1);
        self.history.push(note);
        // Bounded: back/forward only needs recent visits, and an
        // uncapped Vec grew by one entry per note ever shown.
        const MAX_HISTORY: usize = 200;
        if self.history.len() > MAX_HISTORY {
            let excess = self.history.len() - MAX_HISTORY;
            self.history.drain(..excess);
        }
        self.history_at = self.history.len() - 1;
    }

    pub(crate) fn show(&mut self, note: usize, cx: &mut Context<Self>) {
        // A drawing note opens as a drawing, not as markdown, unless
        // the pane's Markdown button asked for the markdown face.
        if !std::mem::take(&mut self.drawing_markdown_bypass)
            && let Some(path) = self
                .notes
                .get(note)
                .and_then(|note| note.path.clone())
                .filter(|path| crate::excalidraw::is_drawing_path(path))
        {
            self.open_drawing_path(path, cx);
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        self.base_pane = None;
        self.history_tab_active = false;
        self.attachment_preview = None;
        self.drain_created_attachments(cx);
        // Navigating to a note leaves the graph pane behind it.
        self.graph = None;
        self.ensure_open(note, cx);
        self.tabs.open(note);
        self.ensure_split_editor(cx);
        self.kanban_sync(cx);
        self.visit(note);
        self.pending_focus = Some(note);
        self.persist_state(cx);
        cx.notify();
    }

    fn activate(&mut self, note: usize, cx: &mut Context<Self>) {
        if let Some(path) = self
            .notes
            .get(note)
            .and_then(|note| note.path.clone())
            .filter(|path| crate::excalidraw::is_drawing_path(path))
        {
            self.open_drawing_path(path, cx);
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        self.base_pane = None;
        self.history_tab_active = false;
        self.attachment_preview = None;
        self.graph = None;
        self.ensure_open(note, cx);
        self.tabs.open(note);
        self.ensure_split_editor(cx);
        self.kanban_sync(cx);
        self.pending_focus = Some(note);
        self.persist_state(cx);
        cx.notify();
    }

    /// Close a tab, guarding unsaved changes. Behaviour:
    /// - Clean note: closes immediately.
    /// - Dirty note, autosave on: the note is saved first, then closed.
    ///   If the save fails (including a note with no file yet), the tab
    ///   stays open, the reason is shown in the status bar, and closing
    ///   the same tab again discards the unsaved changes.
    /// - Dirty note, autosave off: the first close is blocked with a
    ///   status-bar message (save manually, or close again to discard).
    ///   Autosave being off must not turn tab close into silent data loss,
    ///   and there is no modal dialog to ask Save/Discard/Cancel with.
    /// Any edit to the note disarms the discard confirmation.
    fn close(&mut self, note: usize, cx: &mut Context<Self>) {
        // A tab that only lives in the unfocused pane is closed by
        // focusing that pane first, so the guard below sees it.
        if !self.tabs.contains(&note) && self.note_in_other_pane(note) {
            self.focus_other_pane(cx);
        }
        if self.dirty.contains(&note) && self.close_guard_armed != Some(note) {
            if self.autosave.enabled() {
                match self.save_note(note, cx) {
                    Ok(()) => self.refresh_git_status(cx),
                    Err(error) => {
                        self.close_guard_armed = Some(note);
                        self.save_status = Some(format!(
                            "{error}. Close the tab again to discard the unsaved changes."
                        ));
                        self.show(note, cx);
                        return;
                    }
                }
            } else {
                self.close_guard_armed = Some(note);
                self.save_status = Some(format!(
                    "'{}' has unsaved changes (autosave is off). Save first, or close the tab again to discard them.",
                    self.note_title(note)
                ));
                self.show(note, cx);
                return;
            }
        }
        self.commit(note, cx);
        // Remember for Ctrl+Shift+T (reopen closed tab), by path so
        // later index shifts cannot point it at the wrong note.
        if let Some(entry) = self.notes.get(note) {
            let closed = (entry.path.clone(), entry.title.clone());
            if self.closed_tabs.last() != Some(&closed) {
                self.closed_tabs.push(closed);
                if self.closed_tabs.len() > 20 {
                    self.closed_tabs.remove(0);
                }
            }
        }
        self.tabs.close(&note);
        // Still tabbed in the other pane: its buffer stays open.
        if !self.note_in_other_pane(note) {
            self.drop_open(note, cx);
            self.dirty.remove(&note);
            // Saved, or discarded via the guard: either way the disk
            // copy wins on reopen, so the body need not stay resident.
            self.evict_closed_source(note);
            self.autosave.cancel(note);
        }
        // Closing a pane last tab closes the pane.
        if self.tabs.is_empty()
            && let Some(split) = self.split.take()
        {
            self.tabs = split.other;
            self.split_editor = None;
        }
        if self.close_guard_armed == Some(note) {
            self.close_guard_armed = None;
            self.save_status = None;
        }
        if let Some(next) = self.tabs.active().copied() {
            self.pending_focus = Some(next);
        }
        // The closed note is no longer dirty (saved, or discarded via
        // the guard): its crash-recovery entry must go with it.
        self.schedule_recovery_sync(cx);
        self.ensure_split_editor(cx);
        self.persist_state(cx);
        cx.notify();
    }

    // ---- autosave / saving ------------------------------------------------

    /// An edit landed in `note` (its live source is already updated):
    /// mark it dirty and (re)arm the debounced autosave timer.
    fn on_note_edited(&mut self, note: usize, cx: &mut Context<Self>) {
        // A paste/drop edit is how a stored attachment announces itself.
        self.drain_created_attachments(cx);
        self.dirty.insert(note);
        // Editing after a blocked close means the discard confirmation no
        // longer refers to the content the user was warned about.
        if self.close_guard_armed == Some(note) {
            self.close_guard_armed = None;
        }
        self.window_close_guard_armed = false;
        self.discard_on_quit = false;
        let now = Instant::now();
        if let Some(wakeup) = self.autosave.schedule(note, now) {
            // Wake at the earliest pending deadline, not this note's: an
            // edit to note B must not push out a save already due for A.
            let wait = self.autosave.time_until_next(now).unwrap_or(wakeup.wait);
            self.arm_autosave_timer(Wakeup { wait, ..wakeup }, cx);
        }
        // Persist the dirty buffer for crash recovery, throttled: with
        // autosave on this is belt-and-braces for the 1.5s before the
        // save lands; with autosave off (or an untitled note) it is the
        // only thing standing between a crash and lost work.
        self.schedule_recovery_sync(cx);
        cx.notify();
    }

    fn arm_autosave_timer(&mut self, wakeup: Wakeup, cx: &mut Context<Self>) {
        // Replacing the task drops and cancels the previous timer. The
        // generation check covers a timer that was already running.
        self.autosave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wakeup.wait).await;
            this.update(cx, |this, cx| this.autosave_due(wakeup.generation, cx))
                .ok();
        }));
    }

    /// The autosave timer fired: write every note whose debounce deadline
    /// has passed and that is still dirty. Failures keep the note dirty,
    /// surface in the status bar, and are not retried on a timer (the next
    /// edit, manual save or close retries) so a read-only file is not
    /// hammered forever.
    fn autosave_due(&mut self, generation: u64, cx: &mut Context<Self>) {
        if !self.autosave.is_current(generation) {
            return;
        }
        let due = self.autosave.due(Instant::now());
        let mut saved_any = false;
        let mut failures: Vec<String> = Vec::new();
        for note in due {
            if !self.dirty.contains(&note) {
                continue;
            }
            match self.save_note(note, cx) {
                Ok(()) => saved_any = true,
                Err(error) => {
                    // Back off edit-driven retries (read-only vault,
                    // full disk): the error stays in the status bar,
                    // and typing no longer re-attempts a doomed write
                    // after every pause. Manual save still retries
                    // immediately.
                    self.autosave.record_failure(note, Instant::now());
                    failures.push(error);
                }
            }
        }
        if saved_any {
            self.refresh_git_status(cx);
            self.maybe_git_auto_commit_on_save(cx);
            if failures.is_empty() {
                self.save_status = None;
            }
        }
        if !failures.is_empty() {
            self.save_status = Some(failures.join("; "));
        }
        // Notes with later deadlines are still pending: re-arm for them
        // (this also covers a timer that fired a hair early).
        if let Some(wait) = self.autosave.time_until_next(Instant::now()) {
            let generation = self.autosave.generation();
            self.arm_autosave_timer(Wakeup { generation, wait }, cx);
        }
        self.schedule_recovery_sync(cx);
        cx.notify();
    }

    /// Write one note to its file. On success the note is no longer dirty
    /// and any pending autosave for it is cancelled. On failure the note
    /// stays dirty and the error is returned for the status bar. A note
    /// with no file yet is an error, not a silent success: the old manual
    /// save cleared the dirty flag for untitled notes without writing
    /// anything, which is exactly the data loss this guard exists to stop.
    ///
    /// atomic write-temp-then-rename is a separate roadmap item.
    fn save_note(&mut self, note: usize, cx: &mut App) -> Result<(), String> {
        if self.notes.get(note).is_none() {
            self.dirty.remove(&note);
            self.autosave.cancel(note);
            return Ok(());
        }
        self.commit(note, cx);
        let title = self.note_title(note);
        let Some(path) = self.note_path(note) else {
            return Err(format!("'{title}' has no file yet and cannot be saved"));
        };
        // Refuse to silently overwrite an external edit made since load.
        let baseline = self.disk_hashes.get(&path).copied();
        let current = crate::watcher::disk_hash(&path);
        if crate::watcher::save_decision(baseline, current, false)
            == crate::watcher::SaveDecision::RefuseChangedOnDisk
        {
            self.conflicts.insert(note);
            return Err(format!(
                "'{title}' changed on disk \u{2014} save refused so neither version is lost"
            ));
        }
        self.ensure_loaded(note);
        // Format-on-save (opt-in, Settings → Linter): lint the
        // buffer before writing, so disk and editor agree. Runs
        // after the conflict check — a refused save must not
        // rewrite the buffer either — and never renames the file:
        // renaming is for the explicit lint commands only.
        if self.linter.format_on_save {
            self.lint_note_in_memory(note, cx, true);
        }
        let full_source = self.notes[note].full_source();
        // The version this save is about to destroy, for the snapshot
        // store. Read before the write; `None` for a brand-new file.
        let previous = std::fs::read_to_string(&path).ok();
        let hash = crate::watcher::content_hash(full_source.as_bytes());
        self.own_writes.record_write(&path, hash);
        crate::save::atomic_write(&path, &full_source).map_err(|error| {
            if error.kind() == std::io::ErrorKind::PermissionDenied {
                format!(
                    "Could not save '{title}': {error} \u{2014} the vault may be \
                     read-only; your edit is kept in the buffer and crash recovery"
                )
            } else if error.kind() == std::io::ErrorKind::StorageFull {
                format!(
                    "Could not save '{title}': {error} \u{2014} the disk is full; \
                     the previous version on disk is untouched and your edit is \
                     kept in the buffer and crash recovery"
                )
            } else {
                format!("Could not save '{title}': {error}")
            }
        })?;
        if let Some(previous) = previous.filter(|old| *old != full_source) {
            self.snapshot_previous_version(&path, &previous);
        }
        self.disk_hashes.insert(path, hash);
        self.conflicts.remove(&note);
        self.missing.remove(&note);
        self.dirty.remove(&note);
        self.autosave.cancel(note);
        self.index_note_content(note);
        // Saved means no longer crash-recovery material. Throttled here
        // (no Context to arm the trailing timer with); callers with one
        // schedule the trailing sync, and quit/close sync immediately.
        self.sync_recovery_throttled(cx);
        if self.close_guard_armed == Some(note) {
            self.close_guard_armed = None;
        }
        Ok(())
    }

    /// Flush every dirty note now, regardless of the autosave setting.
    /// Used where there is no later chance to save: quit, window close
    /// (autosave on) and vault switch. Returns one message per note that
    /// could not be saved; those notes stay dirty.
    fn save_all_dirty(&mut self, cx: &mut App) -> Vec<String> {
        // The canvas flushes with the notes: quit, window close and
        // vault switch are all "no later chance to save".
        let canvas_failure = if self.canvas_dirty() {
            self.save_canvas(cx).err()
        } else {
            None
        };
        let drawing_failure = if self.drawing_dirty() {
            self.save_drawing(cx).err()
        } else {
            None
        };
        self.autosave.cancel_all();
        self.autosave_task = None;
        let mut dirty: Vec<usize> = self.dirty.iter().copied().collect();
        dirty.sort_unstable();
        let mut saved_any = false;
        let mut failures: Vec<String> = Vec::new();
        for note in dirty {
            match self.save_note(note, cx) {
                Ok(()) => saved_any = true,
                Err(error) => failures.push(error),
            }
        }
        if let Some(failure) = canvas_failure {
            failures.push(failure);
        }
        if let Some(failure) = drawing_failure {
            failures.push(failure);
        }
        if saved_any {
            self.invalidate_git_status();
        }
        if failures.is_empty() {
            if saved_any {
                self.save_status = None;
            }
        } else {
            self.save_status = Some(failures.join("; "));
        }
        // Immediate, unthrottled: this is the quit / window-close /
        // vault-switch flush, so the recovery file must end up holding
        // exactly what is still dirty (normally nothing = clean exit).
        self.sync_recovery_now(cx);
        failures
    }

    // ---- file recovery: snapshots + crash recovery ------------------------
    //
    // Snapshots (previous versions, in `<vault>/.mindvault/snapshots/`)
    // and crash recovery (dirty buffers, in the config dir) live in
    // `crate::recovery`; this is only the wiring. See that module for
    // the storage layout and retention bounds.

    /// Snapshot the version a save just overwrote. Best effort: the save
    /// already landed, so a snapshot failure is reported in the status
    /// bar rather than failing the save retroactively. Throttle/dedupe
    /// skips are the policy working, not failures, and stay silent.
    fn snapshot_previous_version(&mut self, path: &Path, previous: &str) {
        match self.take_snapshot_for(path, previous, crate::recovery::SnapshotKind::Save, false) {
            Ok(_) => {}
            Err(error) => {
                self.notice = Some(format!(
                    "Saved, but the previous version could not be snapshotted: {error}"
                ));
            }
        }
    }

    fn take_snapshot_for(
        &self,
        path: &Path,
        content: &str,
        kind: crate::recovery::SnapshotKind,
        force: bool,
    ) -> std::io::Result<crate::recovery::SnapshotOutcome> {
        let vault = self.vault_path.as_deref().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "no vault is open")
        })?;
        let relative = crate::recovery::relative_note_path(vault, path).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "note is outside the open vault",
            )
        })?;
        crate::recovery::take_snapshot(
            vault,
            &relative,
            content,
            kind,
            crate::recovery::now_ms(),
            force,
        )
    }

    /// A renamed/moved note's snapshots follow it inside the vault.
    fn move_note_snapshots(&self, from: &Path, to: &Path) {
        let Some(vault) = self.vault_path.as_deref() else {
            return;
        };
        if let (Some(from_rel), Some(to_rel)) = (
            crate::recovery::relative_note_path(vault, from),
            crate::recovery::relative_note_path(vault, to),
        ) {
            crate::recovery::move_snapshots(vault, &from_rel, &to_rel);
        }
    }

    /// The current dirty buffers as crash-recovery entries. Empty when
    /// the user confirmed discarding on quit: a deliberate discard must
    /// not be resurrected by the next launch.
    fn recovery_entries(&mut self, cx: &App) -> Vec<crate::recovery::RecoveryEntry> {
        if self.discard_on_quit {
            return Vec::new();
        }
        let mut dirty: Vec<usize> = self.dirty.iter().copied().collect();
        dirty.sort_unstable();
        let saved_at_ms = crate::recovery::now_ms();
        let mut entries = Vec::new();
        for note in dirty {
            if self.notes.get(note).is_none() {
                continue;
            }
            self.commit(note, cx);
            let entry_note = &self.notes[note];
            let (rel_path, abs_path) = match (&self.vault_path, &entry_note.path) {
                (Some(vault), Some(path)) => {
                    match crate::recovery::relative_note_path(vault, path) {
                        Some(relative) => (Some(relative.to_string_lossy().into_owned()), None),
                        None => (None, Some(path.to_string_lossy().into_owned())),
                    }
                }
                (None, Some(path)) => (None, Some(path.to_string_lossy().into_owned())),
                (_, None) => (None, None),
            };
            entries.push(crate::recovery::RecoveryEntry {
                // Filled in by `sync_recovery` from the vault argument.
                vault_path: None,
                rel_path,
                abs_path,
                title: entry_note.title.clone(),
                content: entry_note.full_source(),
                base_hash: entry_note
                    .path
                    .as_ref()
                    .and_then(|path| self.disk_hashes.get(path).copied()),
                saved_at_ms,
            });
        }
        entries
    }

    /// Write the crash-recovery file now, whatever the throttle says.
    /// Used where there may be no later chance: quit, window close,
    /// vault switch, and right after applying recovered buffers.
    fn sync_recovery_now(&mut self, cx: &App) {
        self.recovery_last_sync = Some(Instant::now());
        let Some(file) = crate::recovery::recovery_file_path() else {
            return;
        };
        let entries = self.recovery_entries(cx);
        let vault = self.vault_path.clone();
        if let Err(error) = crate::recovery::sync_recovery(&file, vault.as_deref(), entries) {
            self.notice = Some(format!("Could not write crash-recovery data: {error}"));
        }
    }

    /// Sync if the throttle window has passed. Returns whether it did,
    /// so callers with a `Context` can arm the trailing timer.
    fn sync_recovery_throttled(&mut self, cx: &App) -> bool {
        let due = self
            .recovery_last_sync
            .is_none_or(|last| last.elapsed() >= RECOVERY_SYNC_INTERVAL);
        if due {
            self.sync_recovery_now(cx);
        }
        due
    }

    /// Sync now if due, otherwise arm one trailing timer for the end of
    /// the throttle window. The timer reads the dirty state when it
    /// fires, so continued typing is captured without a write per
    /// keystroke, and at most ~1s of typing is ever unprotected.
    fn schedule_recovery_sync(&mut self, cx: &mut Context<Self>) {
        if self.sync_recovery_throttled(cx) || self.recovery_task.is_some() {
            return;
        }
        let wait = self
            .recovery_last_sync
            .map(|last| RECOVERY_SYNC_INTERVAL.saturating_sub(last.elapsed()))
            .unwrap_or(RECOVERY_SYNC_INTERVAL);
        self.recovery_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.recovery_task = None;
                this.sync_recovery_now(cx);
            })
            .ok();
        }));
    }

    /// Put back dirty buffers a previous session left in the
    /// crash-recovery file for the current vault (or, with no vault,
    /// untitled buffers). Restored notes are opened and marked unsaved;
    /// nothing is written to their files until the user saves, so a
    /// second crash simply recovers them again. Entries whose content
    /// already reached disk are dropped, and a file that also changed
    /// externally since the buffer diverged becomes a conflict (the
    /// usual banner), never a silent overwrite.
    fn apply_recovery(&mut self, cx: &mut Context<Self>) {
        let Some(file) = crate::recovery::recovery_file_path() else {
            return;
        };
        let stored = crate::recovery::load_recovery(&file);
        let entries = crate::recovery::entries_for_vault(&stored, self.vault_path.as_deref());
        if entries.is_empty() {
            return;
        }
        let mut recovered: Vec<usize> = Vec::new();
        let mut conflicted = 0usize;
        for entry in entries {
            let target = match (&entry.rel_path, &entry.abs_path, &self.vault_path) {
                (Some(relative), _, Some(vault)) => Some(vault.join(relative)),
                (_, Some(absolute), _) => Some(PathBuf::from(absolute)),
                _ => None,
            };
            let note = if let Some(path) = target {
                // The save landed before the crash; only the recovery
                // sync did not. Nothing to recover.
                if crate::watcher::disk_hash(&path)
                    == Some(crate::watcher::content_hash(entry.content.as_bytes()))
                {
                    continue;
                }
                let note = match self.note_index_for_path(&path) {
                    Some(note) => note,
                    None => {
                        // Deleted or moved since: keep the buffer as a
                        // missing note (recreate from the banner) rather
                        // than dropping the only copy of the text.
                        let folder = self.ensure_folder_for_path(&path);
                        self.notes.push(Note {
                            title: entry.title.clone(),
                            source: String::new(),
                            frontmatter: None,
                            folder,
                            path: Some(path.clone()),
                        });
                        let note = self.notes.len() - 1;
                        if !path.exists() {
                            self.missing.insert(note);
                        }
                        note
                    }
                };
                if let Some(base) = entry.base_hash {
                    if crate::watcher::disk_hash(&path).is_some_and(|current| current != base) {
                        self.conflicts.insert(note);
                        conflicted += 1;
                    }
                    // Baseline the save check against the version the
                    // buffer diverged from, so saving over an external
                    // edit is refused like any other conflict.
                    self.disk_hashes.insert(path, base);
                }
                note
            } else {
                let title = if self.notes.iter().any(|note| note.title == entry.title) {
                    format!("{} (recovered)", entry.title)
                } else {
                    entry.title.clone()
                };
                self.notes.push(Note {
                    title,
                    source: String::new(),
                    frontmatter: None,
                    folder: None,
                    path: None,
                });
                self.notes.len() - 1
            };
            if self.dirty.contains(&note) {
                // Already applied, or the live session has newer unsaved
                // work in this note: never overwrite it with leftovers.
                continue;
            }
            let (frontmatter, body) = frontmatter::split(&entry.content);
            self.notes[note].frontmatter = frontmatter;
            self.notes[note].source = body;
            self.dirty.insert(note);
            // Replace any open document so the editor shows the
            // recovered text, not what was loaded from disk.
            self.drop_open(note, cx);
            self.ensure_open(note, cx);
            self.tabs.open(note);
            recovered.push(note);
        }
        if let Some(first) = recovered.first().copied() {
            self.tabs.open(first);
            self.pending_focus = Some(first);
            let mut message = format!(
                "Recovered unsaved changes for {} note(s) from the previous session. \
                 They are marked unsaved \u{2014} save to keep them.",
                recovered.len()
            );
            if conflicted > 0 {
                message.push_str(&format!(
                    " {conflicted} also changed on disk; resolve from the banner on the note."
                ));
            }
            self.notice = Some(message);
        }
        // Rewrite the recovery file to match the current dirty state:
        // already-saved entries drop out, recovered buffers stay until
        // they are saved or discarded.
        self.sync_recovery_now(cx);
    }

    fn open_snapshot_browser(&mut self, note: usize, cx: &mut Context<Self>) {
        let (Some(vault), Some(path)) = (self.vault_path.clone(), self.note_path(note)) else {
            self.show_notice(
                "File recovery needs a note saved to a file in the open vault.",
                cx,
            );
            return;
        };
        let Some(relative) = crate::recovery::relative_note_path(&vault, &path) else {
            self.show_notice(
                "File recovery snapshots live inside the vault; this note is outside it.",
                cx,
            );
            return;
        };
        self.snapshot_browser = Some(SnapshotBrowser {
            note,
            title: self.note_title(note),
            path,
            entries: crate::recovery::list_snapshots(&vault, &relative),
            message: None,
        });
        cx.notify();
    }

    fn close_snapshot_browser(&mut self, cx: &mut Context<Self>) {
        if self.snapshot_browser.take().is_some() {
            cx.notify();
        }
    }

    fn refresh_snapshot_browser(&mut self) {
        let (Some(vault), Some(browser)) =
            (self.vault_path.clone(), self.snapshot_browser.as_ref())
        else {
            return;
        };
        let Some(relative) = crate::recovery::relative_note_path(&vault, &browser.path) else {
            return;
        };
        let entries = crate::recovery::list_snapshots(&vault, &relative);
        if let Some(browser) = self.snapshot_browser.as_mut() {
            browser.entries = entries;
        }
    }

    /// "Snapshot now" in the dialog: snapshot the live buffer (dirty or
    /// not), bypassing the throttle. Feedback lands in the dialog.
    fn snapshot_current_now(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.snapshot_browser.as_ref() else {
            return;
        };
        let (note, path) = (browser.note, browser.path.clone());
        if self.note_path(note).as_ref() != Some(&path) {
            if let Some(browser) = self.snapshot_browser.as_mut() {
                browser.message = Some("This note changed while the dialog was open.".into());
            }
            cx.notify();
            return;
        }
        self.commit(note, cx);
        self.ensure_loaded(note);
        let content = self.notes[note].full_source();
        let message = match self.take_snapshot_for(
            &path,
            &content,
            crate::recovery::SnapshotKind::Manual,
            true,
        ) {
            Ok(crate::recovery::SnapshotOutcome::Written(_)) => "Snapshot taken.".into(),
            Ok(crate::recovery::SnapshotOutcome::SkippedUnchanged) => {
                "Already snapshotted: unchanged since the newest snapshot.".into()
            }
            Ok(crate::recovery::SnapshotOutcome::SkippedTooLarge) => format!(
                "Notes larger than {} MiB are not snapshotted.",
                crate::recovery::MAX_SNAPSHOT_BYTES / (1024 * 1024)
            ),
            Ok(crate::recovery::SnapshotOutcome::SkippedThrottled) => {
                "A snapshot was taken too recently.".into()
            }
            Err(error) => format!("Could not take snapshot: {error}"),
        };
        self.refresh_snapshot_browser();
        if let Some(browser) = self.snapshot_browser.as_mut() {
            browser.message = Some(message);
        }
        cx.notify();
    }

    /// Restore one snapshot into the note's buffer. The current version
    /// is snapshotted first (so restore is undoable), and the restored
    /// text goes through the normal edit path: marked dirty, autosaved,
    /// and crash-recovery protected, rather than written straight to
    /// disk behind the editor's back.
    fn restore_snapshot(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(browser) = self.snapshot_browser.as_ref() else {
            return;
        };
        let (note, path) = (browser.note, browser.path.clone());
        let Some(entry) = browser.entries.get(index).cloned() else {
            return;
        };
        if self.note_path(note).as_ref() != Some(&path) {
            if let Some(browser) = self.snapshot_browser.as_mut() {
                browser.message = Some(
                    "This note changed while the dialog was open; nothing was restored.".into(),
                );
            }
            cx.notify();
            return;
        }
        let content = match crate::recovery::read_snapshot(&entry) {
            Ok(content) => content,
            Err(error) => {
                if let Some(browser) = self.snapshot_browser.as_mut() {
                    browser.message = Some(format!("Could not read snapshot: {error}"));
                }
                cx.notify();
                return;
            }
        };
        self.commit(note, cx);
        self.ensure_loaded(note);
        let current = self.notes[note].full_source();
        if current == content {
            self.snapshot_browser = None;
            self.show_notice(
                "That snapshot is identical to the current note; nothing changed.",
                cx,
            );
            return;
        }
        if let Err(error) = self.take_snapshot_for(
            &path,
            &current,
            crate::recovery::SnapshotKind::PreRestore,
            true,
        ) {
            if let Some(browser) = self.snapshot_browser.as_mut() {
                browser.message = Some(format!(
                    "Could not snapshot the current version first, so nothing was restored: {error}"
                ));
            }
            cx.notify();
            return;
        }
        let (frontmatter, body) = frontmatter::split(&content);
        self.notes[note].frontmatter = frontmatter;
        self.notes[note].source = body;
        self.drop_open(note, cx);
        self.ensure_open(note, cx);
        self.tabs.open(note);
        self.pending_focus = Some(note);
        self.snapshot_browser = None;
        self.on_note_edited(note, cx);
        self.show_notice(
            format!(
                "Restored snapshot from {}. The version it replaced was snapshotted first.",
                snapshot_date_label(entry.taken_at_ms)
            ),
            cx,
        );
    }

    /// The file-recovery dialog: snapshot list for one note, newest
    /// first, each with a Restore button. Styled after the
    /// delete-confirmation modal; backdrop click and Escape close it.
    fn render_snapshot_browser(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(browser) = self.snapshot_browser.as_ref() else {
            return gpui::div().into_any_element();
        };
        let hover = theme.element_hover;
        let mut list = stack::column().gap(px(2.0)).p(px(8.0));
        if browser.entries.is_empty() {
            list = list.child(
                gpui::div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .text_size(px(13.0))
                    .text_color(theme.text_muted)
                    .child(
                        "No snapshots yet. The previous version is snapshotted when \
                         this note is saved (at most once a minute, newest 50 kept) \
                         \u{2014} or take one now.",
                    ),
            );
        }
        for (index, entry) in browser.entries.iter().enumerate() {
            let label = format!(
                "{} \u{b7} {} \u{b7} {} KB",
                snapshot_date_label(entry.taken_at_ms),
                entry.kind.label(),
                entry.size_bytes.div_ceil(1024)
            );
            list = list.child(
                stack::row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .hover(move |style| style.bg(hover))
                    .child(
                        gpui::div()
                            .flex_1()
                            .text_size(px(13.0))
                            .text_color(theme.text)
                            .child(label),
                    )
                    .child(
                        gpui::div()
                            .id(("snapshot-restore", index))
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.border)
                            .hover(move |style| style.bg(hover))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(theme.text)
                            .child("Restore")
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.restore_snapshot(index, cx)),
                            ),
                    ),
            );
        }
        let mut card = gpui::div()
            .id("snapshot-browser-card")
            .w(px(560.0))
            .h(px(600.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_dialog)
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                gpui::div()
                    .text_size(px(15.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(format!("File recovery \u{2014} {}", browser.title)),
            )
            .child(
                gpui::div()
                    .text_size(px(13.0))
                    .text_color(theme.text_muted)
                    .child(
                        "Previous versions kept in .mindvault/snapshots inside the \
                         vault. Restoring replaces the note's current text (which is \
                         snapshotted first) and marks it unsaved.",
                    ),
            );
        if let Some(message) = &browser.message {
            card = card.child(
                gpui::div()
                    .text_size(px(13.0))
                    .text_color(theme.warning)
                    .child(message.clone()),
            );
        }
        let card = card
            .child(
                scroll::pane("snapshot-list", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(list),
            )
            .child(
                stack::row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        gpui::div()
                            .id("snapshot-now")
                            .px(px(14.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.border)
                            .hover(move |style| style.bg(hover))
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .text_color(theme.text)
                            .child("Snapshot now")
                            .on_click(cx.listener(|this, _, _, cx| this.snapshot_current_now(cx))),
                    )
                    .child(
                        gpui::div()
                            .id("snapshot-close")
                            .px(px(14.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.border)
                            .hover(move |style| style.bg(hover))
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .text_color(theme.text)
                            .child("Close")
                            .on_click(
                                cx.listener(|this, _, _, cx| this.close_snapshot_browser(cx)),
                            ),
                    ),
            );
        gpui::div()
            .id("snapshot-browser-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_snapshot_browser(cx)),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(card)
            .into_any_element()
    }

    /// May the window close? Same guard as tab close, for all dirty notes:
    /// with autosave on they are saved first and only a failure (or a
    /// file-less note) blocks the close; with autosave off the first close
    /// is blocked so the user can save manually. Either way, closing again
    /// discards. Returning `false` keeps the window open.
    fn guard_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dirty.is_empty() && !self.canvas_dirty() && !self.drawing_dirty() {
            // Clean close: clear any recovery entries left by edits that
            // have since been saved, so the next launch does not offer
            // to "recover" work that was never lost.
            self.sync_recovery_now(cx);
            return true;
        }
        if self.window_close_guard_armed {
            // Confirmed discard: stop the quit flush resurrecting these,
            // in the recovery file as well as on disk.
            self.discard_on_quit = true;
            self.sync_recovery_now(cx);
            return true;
        }
        if self.autosave.enabled() {
            let failures = self.save_all_dirty(cx);
            if failures.is_empty() {
                return true;
            }
            self.window_close_guard_armed = true;
            self.save_status = Some(format!(
                "{}. Close the window again to discard the unsaved changes.",
                failures.join("; ")
            ));
        } else {
            self.window_close_guard_armed = true;
            self.save_status = Some(format!(
                "{} note(s){} have unsaved changes (autosave is off). Save first, or close the window again to discard them.",
                self.dirty.len(),
                if self.canvas_dirty() || self.drawing_dirty() {
                    " and the open board/drawing"
                } else {
                    ""
                }
            ));
        }
        cx.notify();
        false
    }

    /// The app-painted caption close button. `Window::remove_window` does
    /// not consult `on_window_should_close`, so it goes through the guard
    /// explicitly; the OS close path uses the registered hook instead.
    fn request_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.guard_window_close(cx) {
            window.remove_window();
        }
    }

    // ---- linter (see `linter.rs`) --------------------------------------

    pub(crate) fn linter_config(&self) -> &crate::linter::LinterConfig {
        &self.linter
    }

    /// One Settings → Linter change: apply, sanitize, write through
    /// to the vault state immediately, repaint.
    pub(crate) fn update_linter(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut crate::linter::LinterConfig),
    ) {
        change(&mut self.linter);
        self.linter.sanitize();
        self.persist_state(cx);
        cx.notify();
    }

    /// Lint one note's in-memory text with the vault's rules.
    ///
    /// The body is applied through the editor document when the note
    /// is open (one undo step, caret carried through), otherwise to
    /// the stored source; frontmatter is replaced on the note.
    /// `suppress_dirty` is for callers about to save the note
    /// themselves (format-on-save, vault lint): the resulting
    /// document edit then syncs the buffer without re-marking the
    /// note dirty. Kanban boards are never linted — their layout is
    /// machine-managed.
    fn lint_note_in_memory(
        &mut self,
        note: usize,
        cx: &mut App,
        suppress_dirty: bool,
    ) -> LintNoteResult {
        let mut result = LintNoteResult::default();
        if self.notes.get(note).is_none() {
            return result;
        }
        self.commit(note, cx);
        self.ensure_loaded(note);
        if crate::kanban::is_kanban_frontmatter(self.notes[note].frontmatter.as_deref()) {
            result.skipped_kanban = true;
            return result;
        }
        let stem = self.notes[note]
            .path
            .as_deref()
            .and_then(|path| path.file_stem())
            .and_then(|stem| stem.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| self.notes[note].title.clone());
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let original = self.notes[note].full_source();
        let outcome = crate::linter::lint(
            &original,
            &self.linter,
            &crate::linter::LintContext {
                file_stem: Some(&stem),
                today: &today,
            },
        );
        result.rename_to_stem = outcome.rename_to_stem;
        if outcome.text == original {
            return result;
        }
        let (frontmatter, body) = frontmatter::split(&outcome.text);
        self.notes[note].frontmatter = frontmatter;
        if let Some(open) = self.open.get(&note) {
            let document = open.document.clone();
            let (revision, current) = {
                let document = document.read(cx);
                (document.revision(), document.source())
            };
            if let Some(edit) = editor::SourceEdit::between(&current, &body) {
                if suppress_dirty {
                    self.lint_suppressed.insert(note);
                }
                let applied =
                    document.update(cx, |document, cx| document.apply(revision, &[edit], cx));
                if applied.is_err() {
                    self.lint_suppressed.remove(&note);
                    return result;
                }
            }
            self.notes[note].source = body;
        } else {
            self.notes[note].source = body;
        }
        result.changed = true;
        result
    }

    /// Rename `note` to `stem` (file-name = heading mode), rewriting
    /// links like a manual rename. `false` when the target name is
    /// taken — the note keeps its name rather than overwriting.
    fn lint_rename(&mut self, note: usize, stem: &str, cx: &mut Context<Self>) -> bool {
        let Some(old_path) = self.notes.get(note).and_then(|entry| entry.path.clone()) else {
            // Untitled note: the title is its name.
            if let Some(entry) = self.notes.get_mut(note) {
                entry.title = stem.to_string();
            }
            return true;
        };
        let Some(parent) = old_path.parent() else {
            return false;
        };
        let new_path = parent.join(format!("{stem}.md"));
        if new_path == old_path {
            return true;
        }
        if new_path.exists() {
            return false;
        }
        self.rename_note_to_path(note, old_path, new_path, cx);
        true
    }

    /// Lint current file command: apply the enabled rules to the
    /// active note (undoable), renaming it first when the file-name
    /// rule asks. The note is left dirty for autosave/manual save,
    /// like a typed edit.
    pub(crate) fn lint_current_file(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let title = self.note_title(note);
        let result = self.lint_note_in_memory(note, cx, false);
        if result.skipped_kanban {
            self.show_notice(
                format!("'{title}' is a kanban board — the linter leaves boards alone"),
                cx,
            );
            return;
        }
        let mut renamed = false;
        let mut rename_blocked = false;
        if let Some(stem) = &result.rename_to_stem {
            renamed = self.lint_rename(note, stem, cx);
            rename_blocked = !renamed;
        }
        let message = if rename_blocked {
            format!("Linted '{title}' — rename skipped, that name is taken")
        } else if renamed {
            format!("Linted and renamed to '{}'", self.note_title(note))
        } else if result.changed {
            format!("Linted '{title}'")
        } else {
            format!("'{title}' is already clean")
        };
        self.show_notice(message, cx);
        cx.notify();
    }

    /// Lint whole vault command: every note in the vault, open or
    /// not. Open/dirty notes are linted in their buffer and saved
    /// (conflict-checked like any save); closed notes are read,
    /// linted and written back atomically with a snapshot of the
    /// previous version. Kanban boards are skipped. One summary
    /// notice reports scanned/changed/renamed/skipped/failed.
    pub(crate) fn lint_vault(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault first", cx);
            return;
        }
        let notes: Vec<usize> = (0..self.notes.len())
            .filter(|note| self.notes[*note].path.is_some())
            .collect();
        let mut changed = 0usize;
        let mut renamed = 0usize;
        let mut skipped = 0usize;
        let mut failures: Vec<String> = Vec::new();

        for note in &notes {
            let note = *note;
            let Some(path) = self.notes[note].path.clone() else {
                continue;
            };
            if self.open.contains_key(&note) || self.dirty.contains(&note) {
                let was_dirty = self.dirty.contains(&note);
                let result = self.lint_note_in_memory(note, cx, true);
                if result.skipped_kanban {
                    skipped += 1;
                    continue;
                }
                if result.changed {
                    changed += 1;
                }
                if result.changed || was_dirty {
                    if let Err(error) = self.save_note(note, cx) {
                        failures.push(error);
                        continue;
                    }
                }
                if let Some(stem) = &result.rename_to_stem {
                    if self.lint_rename(note, stem, cx) {
                        renamed += 1;
                    } else {
                        failures.push(format!(
                            "'{}' not renamed — that name is taken",
                            self.note_title(note)
                        ));
                    }
                }
                continue;
            }

            // Closed note: disk is the truth.
            let Ok(original) = std::fs::read_to_string(&path) else {
                failures.push(format!("Could not read '{}'", self.note_title(note)));
                continue;
            };
            let (block, _) = frontmatter::split(&original);
            if crate::kanban::is_kanban_frontmatter(block.as_deref()) {
                skipped += 1;
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default()
                .to_string();
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            let outcome = crate::linter::lint(
                &original,
                &self.linter,
                &crate::linter::LintContext {
                    file_stem: Some(&stem),
                    today: &today,
                },
            );
            if outcome.text != original {
                let hash = crate::watcher::content_hash(outcome.text.as_bytes());
                self.own_writes.record_write(&path, hash);
                match crate::save::atomic_write(&path, &outcome.text) {
                    Ok(()) => {
                        self.snapshot_previous_version(&path, &original);
                        self.disk_hashes.insert(path.clone(), hash);
                        self.index_path_from_disk(&path);
                        changed += 1;
                    }
                    Err(error) => {
                        failures.push(format!(
                            "Could not save '{}': {error}",
                            self.note_title(note)
                        ));
                        continue;
                    }
                }
            }
            if let Some(stem) = &outcome.rename_to_stem {
                if self.lint_rename(note, stem, cx) {
                    renamed += 1;
                } else {
                    failures.push(format!(
                        "'{}' not renamed — that name is taken",
                        self.note_title(note)
                    ));
                }
                // The rename loaded the note to move it; release the
                // body again so vault lint does not pin every note.
                self.evict_closed_source(note);
            }
        }

        self.refresh_git_status(cx);
        let mut message = format!(
            "Linted {} notes: {changed} changed, {renamed} renamed, {skipped} boards skipped",
            notes.len()
        );
        if !failures.is_empty() {
            message.push_str(&format!(
                "; {} failed: {}",
                failures.len(),
                failures.join("; ")
            ));
        }
        self.show_notice(message, cx);
        cx.notify();
    }

    pub(crate) fn toggle_autosave(&mut self, cx: &mut Context<Self>) {
        self.settings.autosave_enabled = !self.settings.autosave_enabled;
        let enabled = self.settings.autosave_enabled;
        self.autosave.set_enabled(enabled);
        if enabled {
            // Flush the existing dirty backlog after the usual quiet
            // period instead of waiting for the next keystroke.
            let now = Instant::now();
            let mut dirty: Vec<usize> = self.dirty.iter().copied().collect();
            dirty.sort_unstable();
            let mut wakeup = None;
            for note in dirty {
                wakeup = self.autosave.schedule(note, now);
            }
            if let Some(wakeup) = wakeup {
                let wait = self.autosave.time_until_next(now).unwrap_or(wakeup.wait);
                self.arm_autosave_timer(Wakeup { wait, ..wakeup }, cx);
            }
            if self.canvas_dirty() {
                self.schedule_canvas_autosave(cx);
            }
            if self.drawing_dirty() {
                self.schedule_drawing_autosave(cx);
            }
        } else {
            self.autosave_task = None;
            self.canvas_autosave_task = None;
            self.drawing_autosave_task = None;
        }
        // Turning autosave off makes crash recovery the only protection
        // for the dirty backlog; make sure it is current either way.
        self.schedule_recovery_sync(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Write the editor's markdown back into the vault. The document is the
    /// live copy; this is what a closed and reopened tab reads.
    fn commit(&mut self, note: usize, cx: &App) {
        if let Some(open) = self.open.get(&note) {
            self.notes[note].source = open.document.read(cx).source();
        }
    }

    /// Record a save's outcome for the status bar: a failure is shown
    /// until a later save succeeds. Returns whether it landed.
    fn apply_save_result(&mut self, path: &Path, result: std::io::Result<()>) -> bool {
        match result {
            Ok(()) => {
                self.save_error = None;
                true
            }
            Err(err) => {
                self.save_error = Some(format!("Save failed for {}: {err}", path.display()));
                false
            }
        }
    }

    fn add_note(&mut self, cx: &mut Context<Self>) {
        let mut n = 1;
        let title = loop {
            let title = match n {
                1 => "Untitled".to_string(),
                n => format!("Untitled {n}"),
            };
            if !self.notes.iter().any(|note| note.title == title) {
                break title;
            }
            n += 1;
        };
        let id = self.notes.len();
        self.notes.push(Note {
            title: title.clone(),
            source: format!("# {title}\n\n"),
            frontmatter: None,
            folder: None,
            path: None,
        });
        self.show(id, cx);
    }

    fn add_folder(&mut self, cx: &mut Context<Self>) {
        let mut name = "New folder".to_string();
        let mut n = 1;
        while self.folders.iter().any(|folder| folder.name == name) {
            n += 1;
            name = format!("New folder {n}");
        }
        let id = self.folders.len();
        self.folders.push(Folder {
            name,
            path: None,
            parent: None,
        });
        self.expanded.insert(id);
        cx.notify();
    }

    fn toggle_folder(&mut self, folder: usize, cx: &mut Context<Self>) {
        if !self.expanded.remove(&folder) {
            self.expanded.insert(folder);
        }
        self.persist_state(cx);
        cx.notify();
    }

    fn open_vault_picker(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open vault".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| this.load_vault_from_path(path, cx))
                .ok();
        })
        .detach();
    }

    // ---- vault index -----------------------------------------------------

    /// (Re)build the vault index for `root` on a background thread: a
    /// large vault must not block first paint. Until the build lands,
    /// search/backlinks fall back to in-memory sources (the old
    /// behaviour); incremental updates made meanwhile are recorded in
    /// `index_pending` and reconciled from disk on install.
    fn start_index_build(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.index_generation += 1;
        let generation = self.index_generation;
        self.index = crate::vault_index::VaultIndex::default();
        self.index_pending.clear();
        self.index_building = true;
        cx.spawn(async move |this, cx| {
            let build_root = root.clone();
            let built = cx
                .background_spawn(async move { crate::vault_index::VaultIndex::build(&build_root) })
                .await;
            this.update(cx, |this, cx| {
                if this.index_generation != generation
                    || this.vault_path.as_deref() != Some(root.as_path())
                {
                    return;
                }
                this.index = built;
                this.index_building = false;
                if let Some(notice) = this.index.truncation_notice() {
                    this.vault_truncation = Some(match this.vault_truncation.take() {
                        Some(scan) => format!("{scan}; {notice}"),
                        None => notice,
                    });
                }
                // Reconcile anything saved/renamed/deleted/externally
                // changed while the build was running.
                let pending: Vec<PathBuf> = this.index_pending.drain().collect();
                for path in pending {
                    this.index.index_file(&path);
                }
                if this.graph.is_some() {
                    this.rebuild_graph(false, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Index a note from the content the app already holds (save path).
    fn index_note_content(&mut self, note: usize) {
        let Some(entry) = self.notes.get(note) else {
            return;
        };
        let Some(path) = entry.path.clone() else {
            return;
        };
        if self.index_building {
            self.index_pending.insert(path);
            return;
        }
        let (title, frontmatter, body) = (
            entry.title.clone(),
            entry.frontmatter.clone(),
            entry.source.clone(),
        );
        self.index
            .upsert_content(&path, &title, frontmatter.as_deref(), &body);
    }

    /// Index one file from disk (external change / creation).
    fn index_path_from_disk(&mut self, path: &Path) {
        if self.index_building {
            self.index_pending.insert(path.to_path_buf());
            return;
        }
        self.index.index_file(path);
    }

    fn index_remove_path(&mut self, path: &Path) {
        if self.index_building {
            self.index_pending.insert(path.to_path_buf());
        }
        self.index.remove(path);
    }

    fn index_rename_path(&mut self, from: &Path, to: &Path) {
        if self.index_building {
            self.index_pending.insert(from.to_path_buf());
            self.index_pending.insert(to.to_path_buf());
            return;
        }
        self.index.rename(from, to);
    }

    // ---- link rewriting on rename/move -----------------------------------

    /// Files that might link to the note at `old_path`, gathered *before*
    /// the rename lands in the index (afterwards the index knows the note
    /// only by its new name). The vault index supplies backlinks over
    /// unopened notes; open/dirty buffers are added because their unsaved
    /// text may contain links the index has not seen, as is the renamed
    /// note itself (self-links, and relative outgoing links to rebase).
    /// While the index is still building it cannot be trusted to be
    /// complete, so every known note is a candidate.
    fn link_rewrite_candidates(&self, old_path: &Path) -> Vec<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        let mut push = |path: PathBuf| {
            if !candidates.contains(&path) {
                candidates.push(path);
            }
        };
        push(old_path.to_path_buf());
        if self.index_building {
            for note in &self.notes {
                if let Some(path) = &note.path {
                    push(path.clone());
                }
            }
        } else {
            let title = old_path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default();
            for path in self.index.backlinks(title, Some(old_path)) {
                push(path);
            }
        }
        for (note, entry) in self.notes.iter().enumerate() {
            if (self.open.contains_key(&note) || self.dirty.contains(&note))
                && let Some(path) = &entry.path
            {
                push(path.clone());
            }
        }
        candidates
    }

    /// After `old_path` has been renamed/moved to `new_path` (and the
    /// explorer/index already updated), rewrite links to it in every
    /// candidate file. See `crate::link_rewrite` for what is rewritten.
    ///
    /// Dirty buffers are rewritten in place and left dirty — their file on
    /// disk is not touched, so no unsaved edit is ever clobbered or
    /// silently saved; the rewritten links land with the user's next save
    /// (discarding the buffer discards the rewrite with it). Clean notes
    /// are rewritten on disk atomically and their open document, if any, is
    /// reloaded (which resets that tab's undo history, as an external
    /// reload does). A clean buffer whose file changed on disk since it was
    /// loaded is skipped and reported rather than overwritten.
    fn rewrite_links_for_rename(
        &mut self,
        candidates: Vec<PathBuf>,
        old_path: &Path,
        new_path: &Path,
        cx: &mut Context<Self>,
    ) {
        use crate::link_rewrite::LinkRename;

        // A bare `[[Old]]` may only be rewritten when no other note shares
        // the old stem; likewise the new stem's uniqueness decides whether
        // the replacement can stay bare.
        let stem_of = |path: &Path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };
        let mut known_paths: Vec<PathBuf> = self
            .notes
            .iter()
            .filter_map(|note| note.path.clone())
            .collect();
        known_paths.extend(self.index.paths());
        let stem_is_unique = |stem: &str| {
            !known_paths
                .iter()
                .any(|path| path != new_path && stem_of(path) == stem)
        };
        let renames = [LinkRename {
            old_path: old_path.to_path_buf(),
            new_path: new_path.to_path_buf(),
            old_stem_unique: stem_is_unique(&stem_of(old_path)),
            new_stem_unique: stem_is_unique(&stem_of(new_path)),
        }];

        let mut changed_files = 0usize;
        let mut changed_links = 0usize;
        let mut problems: Vec<String> = Vec::new();
        for candidate in candidates {
            let path = if candidate == old_path {
                new_path.to_path_buf()
            } else {
                candidate
            };
            let moved_from = (path == new_path).then_some(old_path);
            match self.rewrite_links_in_file(&path, moved_from, &renames, cx) {
                Ok(0) => {}
                Ok(count) => {
                    changed_files += 1;
                    changed_links += count;
                }
                Err(problem) => problems.push(problem),
            }
        }
        if !problems.is_empty() {
            self.set_status(
                format!(
                    "Renamed, but some links could not be updated: {}",
                    problems.join("; ")
                ),
                true,
            );
        } else if changed_files > 0 {
            self.set_status(
                format!(
                    "Updated {changed_links} link{} in {changed_files} note{}",
                    if changed_links == 1 { "" } else { "s" },
                    if changed_files == 1 { "" } else { "s" },
                ),
                false,
            );
        }
    }

    /// Rewrite links in one candidate file; returns how many link
    /// destinations changed. See [`Self::rewrite_links_for_rename`] for the
    /// dirty/clean policy.
    fn rewrite_links_in_file(
        &mut self,
        path: &Path,
        moved_from: Option<&Path>,
        renames: &[crate::link_rewrite::LinkRename],
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        use crate::link_rewrite::rewrite_links;

        let vault_root = self.vault_path.clone();
        let note = self.note_index_for_path(path);
        if let Some(note) = note {
            self.commit(note, cx);
            let dirty = self.dirty.contains(&note);
            let loaded = self.open.contains_key(&note)
                || dirty
                || !self.notes[note].source.is_empty()
                || self.notes[note].frontmatter.is_some();
            if loaded {
                // A clean buffer is only rewritten when the file on disk
                // is still the one it was loaded from; otherwise the
                // buffer is stale and writing it would lose the external
                // edit. (Dirty buffers never write here at all.)
                if !dirty
                    && let Some(baseline) = self.disk_hashes.get(path).copied()
                    && crate::watcher::disk_hash(path) != Some(baseline)
                {
                    return Err(format!(
                        "{} changed on disk; its links were left alone",
                        path.display()
                    ));
                }
                let frontmatter = self.notes[note].frontmatter.clone();
                let body = self.notes[note].source.clone();
                let new_frontmatter = frontmatter.as_deref().and_then(|raw| {
                    rewrite_links(raw, vault_root.as_deref(), path, moved_from, renames)
                });
                let new_body =
                    rewrite_links(&body, vault_root.as_deref(), path, moved_from, renames);
                let count = new_frontmatter.as_ref().map_or(0, |o| o.replacements)
                    + new_body.as_ref().map_or(0, |o| o.replacements);
                if count == 0 {
                    return Ok(0);
                }
                if dirty {
                    // Buffer only; the next save carries the rewrite.
                    if let Some(outcome) = &new_frontmatter {
                        self.notes[note].frontmatter = Some(outcome.content.clone());
                    }
                    if let Some(outcome) = &new_body {
                        self.notes[note].source = outcome.content.clone();
                        self.reload_open_document(note, &outcome.content, cx);
                    }
                    return Ok(count);
                }
                // Write first, mutate the buffer only once it lands, so a
                // failed write leaves buffer and disk in agreement.
                let full_source = frontmatter::join(
                    new_frontmatter
                        .as_ref()
                        .map(|outcome| outcome.content.as_str())
                        .or(frontmatter.as_deref()),
                    new_body
                        .as_ref()
                        .map(|outcome| outcome.content.as_str())
                        .unwrap_or(&body),
                );
                self.write_rewritten_file(path, &full_source)?;
                if let Some(outcome) = &new_frontmatter {
                    self.notes[note].frontmatter = Some(outcome.content.clone());
                }
                if let Some(outcome) = &new_body {
                    self.notes[note].source = outcome.content.clone();
                }
                self.index_note_content(note);
                if let Some(outcome) = &new_body {
                    self.reload_open_document(note, &outcome.content, cx);
                }
                return Ok(count);
            }
        }
        // Unopened (or unknown to the explorer): rewrite the file on disk
        // directly, reading its current contents so nothing is clobbered.
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let Some(outcome) = rewrite_links(&raw, vault_root.as_deref(), path, moved_from, renames)
        else {
            return Ok(0);
        };
        self.write_rewritten_file(path, &outcome.content)?;
        self.index_path_from_disk(path);
        Ok(outcome.replacements)
    }

    /// Atomically write a link-rewritten file, recording the write so the
    /// watcher does not report it back as an external change.
    fn write_rewritten_file(&mut self, path: &Path, contents: &str) -> Result<(), String> {
        let hash = crate::watcher::content_hash(contents.as_bytes());
        self.own_writes.record_write(path, hash);
        crate::save::atomic_write(path, contents)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        self.disk_hashes.insert(path.to_path_buf(), hash);
        Ok(())
    }

    /// Point an open tab's document at rewritten body text. `Document::
    /// reload` does not count as an edit, so this never marks the note
    /// dirty by itself; it does reset the tab's undo history.
    fn reload_open_document(&mut self, note: usize, body: &str, cx: &mut Context<Self>) {
        if let Some(open) = self.open.get(&note) {
            let document = open.document.clone();
            document.update(cx, |document, cx| document.reload(body, cx));
        }
        self.find_note_edited(note, cx);
    }

    fn load_vault_from_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.load_vault_from_path_with_restore(path, true, cx);
    }

    fn load_vault_from_path_with_restore(
        &mut self,
        path: PathBuf,
        restore: bool,
        cx: &mut Context<Self>,
    ) {
        // Switching vaults replaces every note index, so dirty notes are
        // flushed first (like quit, regardless of the autosave setting).
        // If any cannot be saved the switch is aborted rather than
        // silently dropping the edits; the status bar says why.
        if !self.dirty.is_empty() || self.canvas_dirty() || self.drawing_dirty() {
            let failures = self.save_all_dirty(cx);
            if !failures.is_empty() {
                self.save_status = Some(format!(
                    "Vault not switched: {}. Save or discard those notes first.",
                    failures.join("; ")
                ));
                cx.notify();
                return;
            }
        }
        // Save the outgoing vault's workspace (tabs, bookmarks, panels)
        // into its own `.mindvault/` before replacing it, so switching
        // back restores exactly where it was left.
        if self.vault_path.is_some() {
            self.persist_state(cx);
        }
        let Some((name, folders, notes, attachments, scan_notice)) = read_vault(&path) else {
            return;
        };
        // Commit any in-memory edits before switching.
        let notes_to_commit: Vec<usize> = self.open.keys().copied().collect();
        for note in notes_to_commit {
            self.commit(note, cx);
        }
        self.vault_name = name;
        self.vault_path = Some(path.clone());
        self.window_title = self.vault_name.clone();
        self.notes = notes;
        self.folders = folders;
        self.attachments = attachments;
        self.attachment_preview = None;
        self.expanded = (0..self.folders.len()).collect();
        self.clear_open(cx);
        self.tabs = Strip::new();
        self.split = None;
        self.split_editor = None;
        self.pane_close_guard_armed = false;
        self.workspaces.clear();
        self.active_workspace = None;
        self.workspace_switcher_open = false;
        self.dirty.clear();
        self.autosave.cancel_all();
        self.autosave_task = None;
        self.close_guard_armed = None;
        self.window_close_guard_armed = false;
        self.conflicts.clear();
        self.missing.clear();
        self.disk_hashes.clear();
        self.watcher_status = None;
        self.vault_truncation = scan_notice;
        self.watcher_queue.clear();
        *self.backlinks_count_cache.borrow_mut() = None;
        self.snapshot_browser = None;
        self.bookmarked.clear();
        self.history.clear();
        self.history_at = 0;
        self.filter.clear();
        self.search
            .update(cx, |field, cx| field.set_content("", cx));
        self.graph = None;
        self.base_pane = None;
        self.canvas_pane = None;
        self.canvas_autosave_task = None;
        self.canvas_menu_key = None;
        self.graph_filter
            .update(cx, |field, cx| field.set_content("", cx));
        self.tree_cursor = 0;
        if !self.notes.is_empty() {
            self.tabs.open(0);
            self.ensure_open(0, cx);
            self.history.push(0);
            self.pending_focus = Some(0);
        }
        if restore {
            let global = crate::vault_config::load_global();
            // Per-vault state from `<vault>/.mindvault/state.json`,
            // migrating (copying) from the legacy global file on first
            // open; the global file stays as fallback/backup.
            let (vault_state, _source) = crate::vault_config::load_vault_state(
                &path,
                crate::vault_config::global_state_file().as_deref(),
            );
            self.restore_persisted_state(&global, Some(&vault_state), cx);
            if let Some(active) = self.tabs.active().copied() {
                self.ensure_open(active, cx);
            }
        }
        // Editors opened above (before settings restore) get the final
        // vault/setting as their attachment target and base.
        self.refresh_attachment_targets(cx);
        // Leftover dirty buffers for this vault mean the previous
        // session crashed (or was killed) before saving them: put them
        // back, marked unsaved. On a mid-session vault switch this also
        // picks up a crashed session's leftovers for the target vault.
        self.apply_recovery(cx);
        // Replace any watcher for the previous vault; the generation bump
        // stops its drain loop.
        // Remember this vault in the global recent-vaults list.
        let mut recents: Vec<String> = self
            .recent_vaults
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        crate::vault_config::record_recent(&mut recents, &path);
        self.recent_vaults = recents.iter().map(PathBuf::from).collect();
        self.load_quick_capture_config(&path, cx);
        self.start_watcher(path.clone(), cx);
        self.start_index_build(path.clone(), cx);
        self.refresh_git_status(cx);
        self.persist_state(cx);
        // Read-only vault: say so up front instead of letting the
        // first autosave fail mysteriously. Notes still open and
        // edits are kept in the buffer + crash recovery; saves will
        // surface their own error (with backoff) if attempted.
        if std::fs::metadata(&path)
            .map(|meta| meta.permissions().readonly())
            .unwrap_or(false)
        {
            self.show_notice(
                "This vault is read-only: notes open normally, but saves \
                 will fail until the folder is writable again. Edits are \
                 kept in the buffer and crash recovery meanwhile.",
                cx,
            );
        }
        cx.notify();
    }

    // ---- external changes ------------------------------------------------

    /// Start (or replace) the filesystem watcher for `root` and spawn the
    /// loop that drains its debounced batches into the GPUI update cycle.
    fn start_watcher(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.watcher_generation += 1;
        let generation = self.watcher_generation;
        self.watcher = None;
        match crate::watcher::VaultWatcher::start(&root, self.own_writes.clone()) {
            Ok(watcher) => {
                self.watcher = Some(watcher);
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(300))
                            .await;
                        let keep = this
                            .update(cx, |this, cx| {
                                if this.watcher_generation != generation {
                                    return false;
                                }
                                this.drain_watcher(cx);
                                true
                            })
                            .unwrap_or(false);
                        if !keep {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(error) => {
                self.watcher_status = Some(format!("File watching unavailable: {error}"));
            }
        }
    }

    fn drain_watcher(&mut self, cx: &mut Context<Self>) {
        if let Some(watcher) = &self.watcher {
            while let Some(batch) = watcher.try_recv_batch() {
                self.watcher_queue.extend(batch);
            }
        }
        if self.watcher_queue.is_empty() {
            return;
        }
        // Coalesce queued duplicates by path (latest kind wins,
        // first position kept): a storm that touches one file
        // repeatedly across debounce windows re-indexes it once.
        // Bounded slice per 300ms tick so a 1k-file storm spreads
        // over ticks instead of one long UI freeze; each change
        // re-reads/re-parses its note on this thread.
        const MAX_CHANGES_PER_TICK: usize = 250;
        let mut seen: HashMap<PathBuf, usize> = HashMap::new();
        let mut coalesced: Vec<crate::watcher::VaultChange> = Vec::new();
        for change in self.watcher_queue.drain(..) {
            match seen.get(&change.path) {
                Some(&slot) => coalesced[slot].kind = change.kind,
                None => {
                    seen.insert(change.path.clone(), coalesced.len());
                    coalesced.push(change);
                }
            }
        }
        let mut changed = false;
        let mut rest = coalesced.into_iter();
        for change in rest.by_ref().take(MAX_CHANGES_PER_TICK) {
            changed |= self.handle_external_change(change, cx);
        }
        self.watcher_queue.extend(rest);
        if changed {
            // Git status + state persist are per-drain costs (git
            // status alone measured 124ms on a 10k-untracked repo);
            // run them once the storm has fully drained, not per
            // slice.
            if self.watcher_queue.is_empty() {
                self.refresh_git_status(cx);
                self.persist_state(cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn note_index_for_path(&self, path: &Path) -> Option<usize> {
        self.notes
            .iter()
            .position(|n| n.path.as_deref() == Some(path))
    }

    /// Folder index for `path`'s parent, creating explorer folders for any
    /// directories the vault scan has not seen (e.g. a new subfolder).
    fn ensure_folder_for_path(&mut self, path: &Path) -> Option<usize> {
        let vault = self.vault_path.clone()?;
        let relative = path.parent()?.strip_prefix(&vault).ok()?.to_path_buf();
        let mut current: Option<usize> = None;
        let mut current_path = vault;
        for component in relative.components() {
            let std::path::Component::Normal(name) = component else {
                return current;
            };
            current_path.push(name);
            if let Some(index) = self
                .folders
                .iter()
                .position(|f| f.path.as_deref() == Some(current_path.as_path()))
            {
                current = Some(index);
            } else {
                self.folders.push(Folder {
                    name: name.to_string_lossy().to_string(),
                    path: Some(current_path.clone()),
                    parent: current,
                });
                current = Some(self.folders.len() - 1);
                if let Some(index) = current {
                    self.expanded.insert(index);
                }
            }
        }
        current
    }

    /// Apply one debounced external change. Returns whether anything the
    /// user can see changed. A dirty note is never overwritten and its file
    /// is never written here: that becomes a conflict for the user to
    /// resolve from the banner.
    fn handle_external_change(
        &mut self,
        change: crate::watcher::VaultChange,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::watcher::{ChangeAction, ChangeKind, NoteState, decide_action};

        if let ChangeKind::Renamed { from } = &change.kind {
            if let Some(note) = self.note_index_for_path(from) {
                let link_candidates = self.link_rewrite_candidates(from);
                if let Some(hash) = self.disk_hashes.remove(from) {
                    self.disk_hashes.insert(change.path.clone(), hash);
                }
                self.notes[note].title = change
                    .path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or(&self.notes[note].title)
                    .to_string();
                self.notes[note].path = Some(change.path.clone());
                self.notes[note].folder = self.ensure_folder_for_path(&change.path);
                self.refresh_editor_base(note, cx);
                self.folds_renamed(from, &change.path);
                self.missing.remove(&note);
                self.index_rename_path(from, &change.path);
                // A rename done outside the app gets the same link
                // rewriting as one done inside it (our own renames are
                // suppressed by `own_writes`, so this cannot double-fire).
                self.rewrite_links_for_rename(link_candidates, from, &change.path, cx);
                return true;
            }
        }

        let note = self.note_index_for_path(&change.path);
        let state = NoteState {
            known: note.is_some(),
            dirty: note.is_some_and(|n| self.dirty.contains(&n)),
            open: note.is_some_and(|n| self.open.contains_key(&n)),
        };
        match decide_action(&change, state) {
            ChangeAction::Reload => note.is_some_and(|n| self.reload_note_from_disk(n, cx, false)),
            ChangeAction::Conflict => {
                let Some(note) = note else { return false };
                // A touch that left the bytes identical is not a conflict.
                if crate::watcher::disk_hash(&change.path)
                    == self.disk_hashes.get(&change.path).copied()
                {
                    return false;
                }
                self.conflicts.insert(note);
                // The index tracks what is on disk; the unsaved buffer is
                // covered by the in-memory search/backlink fallback, and
                // keeping mine re-indexes on save.
                self.index_path_from_disk(&change.path);
                self.watcher_status = Some(format!(
                    "\u{201c}{}\u{201d} changed on disk; your unsaved edits are kept.",
                    self.notes[note].title
                ));
                true
            }
            ChangeAction::MarkMissing => {
                let Some(note) = note else { return false };
                self.conflicts.remove(&note);
                self.missing.insert(note);
                self.index_remove_path(&change.path);
                self.watcher_status = Some(format!(
                    "\u{201c}{}\u{201d} was deleted or moved on disk; your buffer is kept.",
                    self.notes[note].title
                ));
                true
            }
            ChangeAction::RemoveFromExplorer => {
                let Some(note) = note else { return false };
                self.disk_hashes.remove(&change.path);
                self.delete_note(note, cx);
                true
            }
            ChangeAction::AddToExplorer => {
                if !change.path.is_file() {
                    return false;
                }
                let folder = self.ensure_folder_for_path(&change.path);
                if let Some(hash) = crate::watcher::disk_hash(&change.path) {
                    self.disk_hashes.insert(change.path.clone(), hash);
                }
                self.index_path_from_disk(&change.path);
                self.notes.push(Note {
                    title: change
                        .path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or("Untitled")
                        .to_string(),
                    source: String::new(),
                    frontmatter: None,
                    folder,
                    path: Some(change.path),
                });
                true
            }
            ChangeAction::UpdatePath | ChangeAction::Ignore => false,
        }
    }

    /// Reload a note from disk. With `discard_dirty` this is the conflict
    /// banner's reload action; without it, a file whose bytes match the
    /// baseline is left alone (a bare touch).
    fn reload_note_from_disk(
        &mut self,
        note: usize,
        cx: &mut Context<Self>,
        discard_dirty: bool,
    ) -> bool {
        let Some(path) = self.notes.get(note).and_then(|n| n.path.clone()) else {
            return false;
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            self.missing.insert(note);
            return true;
        };
        let hash = crate::watcher::content_hash(raw.as_bytes());
        if !discard_dirty && self.disk_hashes.get(&path) == Some(&hash) {
            return self.missing.remove(&note);
        }
        self.index_path_from_disk(&path);
        self.disk_hashes.insert(path, hash);
        let (frontmatter, body) = frontmatter::split(&raw);
        self.notes[note].frontmatter = frontmatter;
        self.notes[note].source = body;
        self.dirty.remove(&note);
        self.conflicts.remove(&note);
        self.missing.remove(&note);
        if self.drop_open(note, cx).is_some() {
            self.ensure_open(note, cx);
            if self.tabs.active() == Some(&note) {
                self.pending_focus = Some(note);
            }
        }
        // Discarding the dirty buffer (conflict reload) must also drop
        // its crash-recovery entry.
        self.schedule_recovery_sync(cx);
        true
    }

    /// Write a note to its file, refusing to silently overwrite an external
    /// edit: if the bytes on disk differ from the baseline this note was
    /// loaded/saved at, the save is refused and the note is flagged as a
    /// conflict unless `force` (the banner's keep-mine action).
    fn write_note_to_disk(&mut self, note: usize, force: bool, cx: &mut Context<Self>) -> bool {
        use crate::watcher::{SaveDecision, save_decision};
        self.commit(note, cx);
        let Some(path) = self.notes.get(note).and_then(|n| n.path.clone()) else {
            return false;
        };
        let baseline = self.disk_hashes.get(&path).copied();
        let current = crate::watcher::disk_hash(&path);
        if save_decision(baseline, current, force) == SaveDecision::RefuseChangedOnDisk {
            self.conflicts.insert(note);
            self.watcher_status = Some(format!(
                "\u{201c}{}\u{201d} changed on disk \u{2014} save refused so neither version is lost.",
                self.notes[note].title
            ));
            cx.notify();
            return false;
        }
        self.ensure_loaded(note);
        let source = self.notes[note].full_source();
        // Snapshot the version being overwritten (on the keep-mine /
        // recreate paths this is the external edit or the last copy).
        let previous = std::fs::read_to_string(&path).ok();
        let hash = crate::watcher::content_hash(source.as_bytes());
        self.own_writes.record_write(&path, hash);
        match crate::save::atomic_write(&path, &source) {
            Ok(()) => {
                if let Some(previous) = previous.filter(|old| *old != source) {
                    self.snapshot_previous_version(&path, &previous);
                }
                self.disk_hashes.insert(path, hash);
                self.dirty.remove(&note);
                self.autosave.cancel(note);
                self.index_note_content(note);
                self.conflicts.remove(&note);
                self.missing.remove(&note);
                self.save_error = None;
                self.save_status = None;
                self.schedule_recovery_sync(cx);
                true
            }
            Err(error) => {
                self.watcher_status = Some(format!(
                    "Could not save \u{201c}{}\u{201d}: {error}",
                    self.notes[note].title
                ));
                cx.notify();
                false
            }
        }
    }

    /// Banner over the editor for a conflicted or missing active note, with
    /// the two resolutions. Neither side is touched until one is picked.
    fn conflict_banner(
        &self,
        theme: &Theme,
        note: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let title = self.notes.get(note)?.title.clone();
        let bar = stack::row()
            .flex_none()
            .w_full()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(8.0))
            .bg(theme.surface_raised)
            .border_b_1()
            .border_color(theme.warning);
        if self.conflicts.contains(&note) {
            Some(
                bar.child(
                    shell::text(
                        TextStyle::Callout,
                        theme.warning,
                        format!(
                            "\u{201c}{title}\u{201d} changed on disk while you have unsaved edits. Neither version has been overwritten."
                        ),
                    )
                    .flex_1(),
                )
                .child(
                    theme
                        .button("Reload from disk", ButtonStyle::Secondary, None)
                        .id("conflict-reload")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reload_note_from_disk(note, cx, true);
                            this.watcher_status = None;
                            cx.notify();
                        })),
                )
                .child(
                    theme
                        .button("Keep mine (overwrite)", ButtonStyle::Prominent, None)
                        .id("conflict-keep-mine")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.write_note_to_disk(note, true, cx) {
                                this.watcher_status = None;
                                this.refresh_git_status(cx);
                            }
                            cx.notify();
                        })),
                )
                .into_any_element(),
            )
        } else if self.missing.contains(&note) {
            Some(
                bar.child(
                    shell::text(
                        TextStyle::Callout,
                        theme.warning,
                        format!(
                            "\u{201c}{title}\u{201d} was deleted or moved on disk. Your buffer is kept."
                        ),
                    )
                    .flex_1(),
                )
                .child(
                    theme
                        .button("Recreate file", ButtonStyle::Prominent, None)
                        .id("missing-recreate")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.write_note_to_disk(note, true, cx) {
                                this.watcher_status = None;
                                this.refresh_git_status(cx);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    theme
                        .button("Close tab", ButtonStyle::Secondary, None)
                        .id("missing-close")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close(note, cx);
                        })),
                )
                .into_any_element(),
            )
        } else {
            None
        }
    }

    fn reveal_in_file_manager(&self, path: &Path, cx: &App) {
        cx.reveal_path(path);
    }

    /// Write-through entry point for settings surfaces outside this
    /// module (PDF export dialog): every change persists immediately.
    pub(crate) fn persist_settings(&self, cx: &App) {
        self.persist_state(cx);
    }

    pub(crate) fn persist_state(&self, cx: &App) {
        // Never write before the saved state has been restored, and
        // never write half-restored state back during restore: both
        // would stamp defaults over the user's real settings (the
        // startup default-theme install used to do exactly that).
        if !self.persist_ready || self.restoring_state {
            return;
        }
        // Vault-scoped paths are stored vault-relative so the config in
        // `<vault>/.mindvault/` travels with the vault folder.
        let relativize = |path: &Path| match self.vault_path.as_deref() {
            Some(vault) => crate::vault_config::relativize(vault, path),
            None => path.to_string_lossy().to_string(),
        };
        let expanded = self
            .folders
            .iter()
            .enumerate()
            .filter(|(i, _)| self.expanded.contains(i))
            .filter_map(|(_, f)| f.path.as_deref().map(&relativize))
            .collect();
        let bookmarked = self
            .notes
            .iter()
            .enumerate()
            .filter(|(i, _)| self.bookmarked.contains(i))
            .filter_map(|(_, n)| n.path.as_deref().map(&relativize))
            .collect();
        let active_note = self
            .tabs
            .active()
            .copied()
            .and_then(|i| self.notes.get(i))
            .and_then(|n| n.path.as_deref().map(&relativize));
        let open_tabs = self
            .tabs
            .tabs()
            .iter()
            .filter_map(|i| self.notes.get(*i))
            .filter_map(|n| n.path.as_deref().map(&relativize))
            .collect::<Vec<_>>();
        let pdf = crate::vault_config::PersistedPdfState {
            theme: Some(self.pdf_export.theme.to_string()),
            page_size: Some(self.pdf_export.page_size.label().to_string()),
            orientation: Some(self.pdf_export.orientation.label().to_string()),
            align: Some(self.pdf_export.align.label().to_string()),
            toc: self.pdf_export.toc,
            body_font: Some(self.pdf_export.body_font.clone()),
            code_font: Some(self.pdf_export.code_font.clone()),
            font_size: Some(self.pdf_export.font_size.read(cx).content().to_string()),
            line_height: Some(self.pdf_export.line_height.read(cx).content().to_string()),
            margin_top: Some(self.pdf_export.margin_top.read(cx).content().to_string()),
            margin_right: Some(self.pdf_export.margin_right.read(cx).content().to_string()),
            margin_bottom: Some(self.pdf_export.margin_bottom.read(cx).content().to_string()),
            margin_left: Some(self.pdf_export.margin_left.read(cx).content().to_string()),
        };
        // Global: app-level prefs + last vault + recent vaults.
        crate::vault_config::save_global(&crate::vault_config::GlobalState {
            vault_path: self
                .vault_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            recent_vaults: self
                .recent_vaults
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect(),
            readable_line_length: self.readable_line_length,
            fold_heading: self.settings.fold_heading,
            fold_indent: self.settings.fold_indent,
            show_indent_guides: self.settings.show_indent_guides,
            show_stats: self.settings.show_stats,
            search_show_context: self.settings.search_show_context,
            search_sort_title: self.settings.search_sort_title,
            glass_opacity: self.settings.glass_opacity,
            theme_name: Some(self.theme_name.to_string()),
            autosave_enabled: self.settings.autosave_enabled,
            git_integration_enabled: self.settings.git_integration_enabled,
            diff_view_mode: self.settings.diff_view_mode.clone(),
            diff_show_commits: self.settings.diff_show_commits,
            pdf,
            hotkey_overrides: self.hotkey_overrides.clone(),
            pinned_commands: self.pinned_commands.clone(),
            custom_theme: self.custom_theme.clone(),
            saved_themes: self.saved_themes.clone(),
            active_custom_theme: self.active_custom_theme.clone(),
        });
        // Vault-scoped: workspace + panel state into `<vault>/.mindvault/`.
        if let Some(vault) = self.vault_path.as_deref() {
            crate::vault_config::save_vault_state(
                vault,
                &crate::vault_config::VaultState {
                    vault_path: None,
                    expanded,
                    bookmarked,
                    active_note,
                    open_tabs,
                    left_open: self.left_open,
                    left_width: self.left_width,
                    left_view: Some(self.left_view_name().into()),
                    right_open: self.right_open,
                    right_width: self.right_width,
                    right_tab: Some(self.right_tab_name().into()),
                    sort_alpha: self.sort_alpha,
                    attachments_folder: Some(self.settings.attachments_folder.clone()),
                    drawings_folder: Some(self.settings.drawings_folder.clone()),
                    templates_folder: Some(self.templates_folder.clone()),
                    templater_allow_execution: self.templater_allow_execution,
                    periodic: self.periodic.clone(),
                    // Live layout auto-saved on every change, plus
                    // this vault's named workspaces.
                    layout: Some(self.capture_layout(&relativize)),
                    workspaces: self.workspaces.clone(),
                    active_workspace: self.active_workspace.clone(),
                    mcp: crate::vault_config::McpSettings {
                        enabled: self.settings.mcp_enabled,
                        allow_write: self.settings.mcp_allow_write,
                    },
                    graph: self.graph_settings.clone(),
                    file_icons: self.file_icons.clone(),
                    git_auto_commit: self.settings.git_auto_commit.clone(),
                    terminal_open: self.terminal.open,
                    terminal_height: self.terminal.height,
                    linter: self.linter.clone(),
                    plugins: self.plugin_settings.clone(),
                    folds: self.note_folds.clone(),
                },
            );
        }
    }

    fn tabs_menu_items(&self) -> Vec<menu::Item> {
        let count = self.tabs.tabs().len();
        let split = self.split.is_some();
        let mut items = vec![
            menu::Item::action("Split right").with_icon(glyph::PanelRight),
            menu::Item::action("Split down").with_icon(glyph::PanelBottom),
            menu::Item::action("Focus other pane")
                .with_icon(glyph::ArrowRightLeft)
                .disabled(!split),
            menu::Item::action("Close pane")
                .with_icon(glyph::X)
                .disabled(!split),
            menu::Item::Separator,
            menu::Item::action("Close all"),
            menu::Item::Separator,
        ];
        for &note in self.tabs.tabs() {
            let active = self.tabs.active() == Some(&note);
            let title = self
                .notes
                .get(note)
                .map(|n| n.title.clone())
                .unwrap_or_else(|| "Untitled".to_string());
            items.push(menu::Item::action(title).checked(active));
        }
        if count == 0 {
            items.push(menu::Item::action("No open tabs").disabled(true));
        }
        items
    }

    fn handle_tabs_menu(&mut self, path: &[usize], cx: &mut Context<Self>) {
        let Some(index) = path.first().copied() else {
            return;
        };
        match index {
            0 => self.split_pane(crate::layout::SplitAxis::Right, cx),
            1 => self.split_pane(crate::layout::SplitAxis::Down, cx),
            2 => self.focus_other_pane(cx),
            3 => self.close_pane(cx),
            5 => {
                // Close all (both panes)
                for note in self.all_tab_notes() {
                    self.close(note, cx);
                }
            }
            i if i >= 7 => {
                let tab_index = i - 7;
                if let Some(&note) = self.tabs.tabs().get(tab_index) {
                    self.show(note, cx);
                }
            }
            _ => {}
        }
    }

    fn editor_menu_items(&self, cx: &App) -> Vec<menu::Item> {
        let has_note = self.active_note().is_some();
        let has_path = self
            .active_note()
            .and_then(|n| self.notes.get(n))
            .and_then(|n| n.path.as_ref())
            .is_some();
        let bookmarked = self
            .active_note()
            .map(|n| self.bookmarked.contains(&n))
            .unwrap_or(false);
        let source_mode = self
            .active_open()
            .map(|open| open.editor.read(cx).mode() == Mode::Source)
            .unwrap_or(false);
        let _ = (has_note, has_path);
        vec![
            menu::Item::action("Readable line length")
                .with_icon(glyph::TextWrap)
                .checked(self.readable_line_length),
            menu::Item::Separator,
            menu::Item::action("Backlinks in document").with_icon(glyph::Link2),
            menu::Item::action("Add file property").with_icon(glyph::Plus),
            menu::Item::action("Reading view")
                .with_icon(glyph::BookOpen)
                .checked(!source_mode),
            menu::Item::action("Source mode")
                .with_icon(glyph::Code)
                .checked(source_mode),
            menu::Item::Separator,
            menu::Item::action("Open in new window").with_icon(glyph::ExternalLink),
            menu::Item::action("Split right").with_icon(glyph::PanelRight),
            menu::Item::action("Split down").with_icon(glyph::PanelBottom),
            menu::Item::action("Focus other pane")
                .with_icon(glyph::ArrowRightLeft)
                .disabled(self.split.is_none()),
            menu::Item::action("Close pane")
                .with_icon(glyph::X)
                .disabled(self.split.is_none()),
            menu::Item::Separator,
            menu::Item::action("Rename...").with_icon(glyph::Pencil),
            menu::Item::action("Move file to...").with_icon(glyph::FolderInput),
            menu::Item::action("Bookmark")
                .with_icon(glyph::Bookmark)
                .checked(bookmarked),
            menu::Item::action("Merge entire file with...").with_icon(glyph::Merge),
            menu::Item::action("Copy markdown to clipboard").with_icon(glyph::Copy),
            menu::Item::action("Export to PDF...").with_icon(glyph::FileDown),
            menu::Item::Separator,
            menu::Item::action("Search notes...").with_icon(glyph::Search),
            menu::Item::Separator,
            menu::Item::action("Copy path").with_icon(glyph::Copy),
            menu::Item::action("Open version history").with_icon(glyph::Clock),
            menu::Item::action("File recovery (snapshots)...").with_icon(glyph::RotateCcw),
            menu::Item::action("Open in default app").with_icon(glyph::AppWindow),
            menu::Item::action("Show in system explorer").with_icon(glyph::FolderOpen),
            menu::Item::action("Reveal file in navigation").with_icon(glyph::FolderSearch),
            menu::Item::Separator,
            menu::Item::action("Delete file").with_icon(glyph::Trash),
            menu::Item::Separator,
            menu::Item::action("Insert template...").with_icon(glyph::CopyPlus),
            menu::Item::action("New note from template...").with_icon(glyph::FilePlus),
            menu::Item::action("Open daily note").with_icon(glyph::CalendarDays),
            menu::Item::action("Previous period note").with_icon(glyph::ChevronLeft),
            menu::Item::action("Next period note").with_icon(glyph::ChevronRight),
        ]
    }

    fn handle_editor_menu(&mut self, path: &[usize], window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = path.first().copied() else {
            return;
        };
        match index {
            0 => {
                self.readable_line_length = !self.readable_line_length;
                self.persist_state(cx);
                cx.notify();
            }
            2 => {
                self.show_in_right(RightTab::Backlinks, cx);
            }
            3 => {
                self.start_add_property(cx);
            }
            4 => {
                self.set_editor_mode(Mode::Blocks, cx);
            }
            5 => {
                self.set_editor_mode(Mode::Source, cx);
            }
            7 => {
                if let Some(note) = self.active_note() {
                    self.open_note_in_new_window(note, window, cx);
                }
            }
            8 => {
                self.split_pane(crate::layout::SplitAxis::Right, cx);
            }
            9 => {
                self.split_pane(crate::layout::SplitAxis::Down, cx);
            }
            10 => {
                self.focus_other_pane(cx);
            }
            11 => {
                self.close_pane(cx);
            }
            14 => {
                if let Some(note) = self.active_note() {
                    self.prompt_rename_note(note, window, cx);
                }
            }
            15 => {
                if let Some(note) = self.active_note() {
                    self.move_note_to_folder_picker(note, window, cx);
                }
            }
            16 => {
                if let Some(note) = self.active_note() {
                    self.toggle_bookmark(note, cx);
                }
            }
            17 => {
                if let Some(note) = self.active_note() {
                    self.merge_note_with_picker(note, window, cx);
                }
            }
            18 => {
                if let Some(note) = self.active_note() {
                    self.copy_markdown_to_clipboard(note, cx);
                }
            }
            19 => {
                self.open_pdf_export(cx);
            }
            21 => {
                self.focus_search(window, cx);
            }
            23 => {
                if let Some(note) = self.active_note() {
                    self.copy_note_path(note, cx);
                }
            }
            24 => {
                if let Some(note) = self.active_note() {
                    self.open_version_history_for_note(note, cx);
                }
            }
            25 => {
                if let Some(note) = self.active_note() {
                    self.open_snapshot_browser(note, cx);
                }
            }
            26 => {
                if let Some(note) = self.active_note() {
                    self.open_note_in_default_app(note, cx);
                }
            }
            27 => {
                if let Some(note) = self.active_note() {
                    self.reveal_note_in_system_explorer(note, cx);
                }
            }
            28 => {
                self.left_open = true;
                self.left_view = LeftView::Files;
                if let Some(note) = self.active_note() {
                    self.reveal_note_in_tree(note);
                }
                self.persist_state(cx);
                cx.notify();
            }
            30 => {
                if let Some(note) = self.active_note() {
                    self.request_delete_note(note, cx);
                }
            }
            // The picker offers both Insert and New note per template.
            32 | 33 => {
                self.open_template_picker(cx);
            }
            34 => {
                self.open_daily_note(cx);
            }
            35 => {
                self.period_nav(-1, cx);
            }
            36 => {
                self.period_nav(1, cx);
            }
            _ => {}
        }
    }

    fn set_editor_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let Some(note) = self.tabs.active().copied() else {
            return;
        };
        let Some(open) = self.open.get(&note) else {
            return;
        };
        open.editor
            .update(cx, |editor, cx| editor.set_mode(mode, cx));
        cx.notify();
    }

    fn reveal_note_in_tree(&mut self, note: usize) {
        let mut folder = self.notes.get(note).and_then(|n| n.folder);
        while let Some(f) = folder {
            self.expanded.insert(f);
            folder = self.folders.get(f).and_then(|f| f.parent);
        }
        let rows = self.tree_rows();
        if let Some(index) = rows
            .iter()
            .position(|r| matches!(r.kind, TreeKind::Note(n) if n == note))
        {
            self.tree_cursor = index;
        }
    }

    fn restore_persisted_state(
        &mut self,
        global: &crate::vault_config::GlobalState,
        vault_state: Option<&crate::vault_config::VaultState>,
        cx: &mut Context<Self>,
    ) {
        self.restoring_state = true;
        // App-level preferences come from the global state file.
        self.readable_line_length = global.readable_line_length;
        self.settings.fold_heading = global.fold_heading;
        self.settings.fold_indent = global.fold_indent;
        self.settings.show_indent_guides = global.show_indent_guides;
        self.settings.show_stats = global.show_stats;
        self.settings.search_show_context = global.search_show_context;
        self.settings.search_sort_title = global.search_sort_title;
        self.settings.glass_opacity = global.glass_opacity.clamp(0, 100);
        self.settings.autosave_enabled = global.autosave_enabled;
        self.autosave.set_enabled(global.autosave_enabled);
        self.settings.git_integration_enabled = global.git_integration_enabled;
        self.settings.diff_view_mode = global.diff_view_mode.clone();
        self.settings.diff_show_commits = global.diff_show_commits;
        self.hotkey_overrides = crate::commands::clean_overrides(&global.hotkey_overrides);
        self.pinned_commands = crate::commands::clean_pinned(&global.pinned_commands);
        self.custom_theme = global.custom_theme.clone();
        self.custom_theme.sanitize();
        self.saved_themes = global.saved_themes.clone();
        for saved in &mut self.saved_themes {
            saved.sanitize();
        }
        self.active_custom_theme = global.active_custom_theme.clone();
        if let Some(active) = self.active_custom_theme.clone() {
            self.theme_name_field
                .update(cx, |field, cx| field.set_content(active, cx));
        }
        // Install (family + custom overrides + radius + font size)
        // without persisting: restore must not write state back
        // over the file it is still reading other fields from.
        let theme_name = global
            .theme_name
            .as_deref()
            .filter(|name| crate::themes::find_def(name).is_some())
            .map(str::to_string)
            .unwrap_or_else(|| self.theme_name.to_string());
        self.install_theme_inner(&theme_name, cx, false);
        self.sync_theme_pickers(cx);

        // PDF export settings
        if let Some(v) = global.pdf.theme.as_deref() {
            self.pdf_export.theme = match v {
                "default" => "default",
                "github" => "github",
                "academic" => "academic",
                "minimal" => "minimal",
                "compact" => "compact",
                "modern" => "modern",
                _ => self.pdf_export.theme,
            };
        }
        if let Some(v) = global.pdf.page_size.as_deref() {
            if let Some(ps) = crate::pdf_export::PageSize::ALL
                .into_iter()
                .find(|p| p.label() == v)
            {
                self.pdf_export.page_size = ps;
            }
        }
        if let Some(v) = global.pdf.orientation.as_deref() {
            if let Some(o) = crate::pdf_export::Orientation::ALL
                .into_iter()
                .find(|p| p.label() == v)
            {
                self.pdf_export.orientation = o;
            }
        }
        if let Some(v) = global.pdf.align.as_deref() {
            if let Some(a) = crate::pdf_export::Align::ALL
                .into_iter()
                .find(|p| p.label() == v)
            {
                self.pdf_export.align = a;
            }
        }
        self.pdf_export.toc = global.pdf.toc;
        if let Some(v) = &global.pdf.body_font {
            if !v.trim().is_empty() {
                self.pdf_export.body_font = v.clone();
            }
        }
        if let Some(v) = &global.pdf.code_font {
            if !v.trim().is_empty() {
                self.pdf_export.code_font = v.clone();
            }
        }
        let pdf = &mut self.pdf_export;
        if let Some(v) = &global.pdf.font_size {
            pdf.font_size
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }
        if let Some(v) = &global.pdf.line_height {
            pdf.line_height
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }
        if let Some(v) = &global.pdf.margin_top {
            pdf.margin_top
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }
        if let Some(v) = &global.pdf.margin_right {
            pdf.margin_right
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }
        if let Some(v) = &global.pdf.margin_bottom {
            pdf.margin_bottom
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }
        if let Some(v) = &global.pdf.margin_left {
            pdf.margin_left
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }

        // Workspace + panel state come from this vault's own
        // `.mindvault/state.json` (already migrated from the legacy
        // global file on first open, same-vault only). Stored paths
        // are vault-relative; legacy absolute paths still resolve.
        let Some(state) = vault_state else {
            // No vault (or no vault state): MCP capabilities are off,
            // never carried over from a previously open vault.
            self.settings.mcp_enabled = false;
            self.settings.mcp_allow_write = false;
            self.linter = crate::linter::LinterConfig::default();
            self.settings.git_auto_commit = crate::git::GitAutoCommitSettings::default();
            self.graph_settings = crate::graph::GraphSettings::default();
            self.restoring_state = false;
            self.persist_ready = true;
            self.split = None;
            self.split_editor = None;
            self.workspaces.clear();
            self.active_workspace = None;
            self.file_icons.clear();
            self.note_folds.clear();
            self.icon_target = None;
            self.terminal.open = false;
            // No vault state: plugin decisions never carry over from
            // a previously open vault.
            self.plugin_settings = crate::plugins::PluginVaultSettings::default();
            self.reload_plugins(cx);
            self.refresh_git_status(cx);
            self.arm_git_auto_commit_timer(cx);
            return;
        };
        self.file_icons = state.file_icons.clone();
        crate::iconize::sanitize(&mut self.file_icons);
        self.note_folds = state.folds.clone();
        crate::folding::sanitize(&mut self.note_folds);
        self.icon_target = None;
        self.terminal.open = state.terminal_open;
        self.terminal.height = state.terminal_height.clamp(120.0, 720.0);
        self.workspaces = state
            .workspaces
            .iter()
            .map(|workspace| crate::layout::Workspace {
                name: workspace.name.clone(),
                layout: workspace.layout.clone().sanitized(),
            })
            .collect();
        self.active_workspace = state.active_workspace.clone();
        self.settings.mcp_enabled = state.mcp.enabled;
        self.settings.mcp_allow_write = state.mcp.allow_write;
        self.linter = state.linter.clone();
        self.linter.sanitize();
        self.settings.git_auto_commit = state.git_auto_commit.clone().sanitized();
        self.plugin_settings = state.plugins.clone();
        self.left_open = state.left_open;
        self.left_width = state.left_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.right_open = state.right_open;
        self.right_width = state.right_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.sort_alpha = state.sort_alpha;
        self.attachments_folder = state.attachments_folder.clone();
        // The settings text field mirrors the vault-scoped value;
        // setting the setting first makes the field-change echo a no-op.
        let attachments_folder = state
            .attachments_folder
            .clone()
            .unwrap_or_else(|| crate::attachments::DEFAULT_FOLDER.to_string());
        self.settings.attachments_folder = attachments_folder.clone();
        self.attachments_field
            .update(cx, |field, cx| field.set_content(attachments_folder, cx));
        let drawings_folder = state
            .drawings_folder
            .clone()
            .unwrap_or_else(|| crate::excalidraw::DEFAULT_FOLDER.to_string());
        self.settings.drawings_folder = drawings_folder.clone();
        self.drawings_field
            .update(cx, |field, cx| field.set_content(drawings_folder, cx));
        // Templates folder + periodic config, same echo-safe pattern:
        // config first, then the fields that mirror it.
        self.templates_folder = state
            .templates_folder
            .clone()
            .unwrap_or_else(|| crate::templates::DEFAULT_FOLDER.to_string());
        let templates_folder = self.templates_folder.clone();
        self.templates_field
            .update(cx, |field, cx| field.set_content(templates_folder, cx));
        self.templater_allow_execution = state.templater_allow_execution;
        self.template_prompt = None;
        self.periodic = state.periodic.clone();
        self.graph_settings = state.graph.clone().sanitized();
        if let Some(graph) = &mut self.graph {
            graph.settings = self.graph_settings.clone();
        }
        self.sync_periodic_fields(cx);
        self.rebuild_period_template_comboboxes(cx);
        self.left_view = match state.left_view.as_deref() {
            Some("search") => LeftView::Search,
            Some("bookmarks") => LeftView::Bookmarks,
            Some("tags") => LeftView::Tags,
            Some("calendar") => LeftView::Calendar,
            Some("git") => LeftView::Git,
            _ => LeftView::Files,
        };
        self.right_tab = match state.right_tab.as_deref() {
            Some("backlinks") => RightTab::Backlinks,
            Some("links") => RightTab::Links,
            Some("properties") => RightTab::Properties,
            _ => RightTab::Outline,
        };

        if let Some(vault) = self.vault_path.clone() {
            let resolve = |stored: &str| crate::vault_config::resolve_stored_path(&vault, stored);
            let expanded: Vec<PathBuf> = state.expanded.iter().map(|p| resolve(p)).collect();
            self.expanded.clear();
            for (i, folder) in self.folders.iter().enumerate() {
                if folder
                    .path
                    .as_ref()
                    .is_some_and(|path| expanded.contains(path))
                {
                    self.expanded.insert(i);
                }
            }

            let bookmarked: Vec<PathBuf> = state.bookmarked.iter().map(|p| resolve(p)).collect();
            self.bookmarked.clear();
            for (i, note) in self.notes.iter().enumerate() {
                if note
                    .path
                    .as_ref()
                    .is_some_and(|path| bookmarked.contains(path))
                {
                    self.bookmarked.insert(i);
                }
            }

            // Restore open tabs in order.
            if !state.open_tabs.is_empty() {
                self.tabs = Strip::new();
                self.clear_open(cx);
                self.dirty.clear();
                self.autosave.cancel_all();
                self.history.clear();
                self.history_at = 0;
                for tab_path in &state.open_tabs {
                    let resolved = resolve(tab_path);
                    if let Some((i, _)) = self
                        .notes
                        .iter()
                        .enumerate()
                        .find(|(_, n)| n.path.as_deref() == Some(resolved.as_path()))
                    {
                        self.ensure_open(i, cx);
                        self.tabs.open(i);
                    }
                }
            }

            if let Some(active) = state.active_note.as_deref().map(resolve) {
                if let Some((i, _)) = self
                    .notes
                    .iter()
                    .enumerate()
                    .find(|(_, n)| n.path.as_deref() == Some(active.as_path()))
                {
                    self.tabs.open(i);
                    self.ensure_open(i, cx);
                    self.history.clear();
                    self.history.push(i);
                    self.history_at = 0;
                    self.pending_focus = Some(i);
                }
            } else if let Some(active) = self.tabs.active().copied() {
                self.ensure_open(active, cx);
                self.pending_focus = Some(active);
            }

            // Split panes + sidebars from the auto-saved layout,
            // when present; older state files restore via the
            // legacy open_tabs/active_note path above.
            if let Some(layout) = &state.layout {
                self.apply_layout(layout, cx);
            } else {
                self.split = None;
                self.split_editor = None;
            }
        }

        self.restoring_state = false;
        self.persist_ready = true;
        // Plugins load last: onload sees the restored vault, and any
        // settings data it writes persists through the normal path.
        self.reload_plugins(cx);
        self.refresh_git_status(cx);
        self.arm_git_auto_commit_timer(cx);
        if self.left_view == LeftView::Git {
            self.refresh_git_panel(cx);
        }
    }

    fn toggle_bookmark(&mut self, note: usize, cx: &mut Context<Self>) {
        if !self.bookmarked.remove(&note) {
            self.bookmarked.insert(note);
        }
        self.persist_state(cx);
        cx.notify();
    }

    fn explorer_menu_items(&self, key: ExplorerMenu) -> Vec<menu::Item> {
        match key {
            ExplorerMenu::Note(_note) => {
                vec![
                    menu::Item::action("Open in new tab").with_icon(glyph::Plus),
                    menu::Item::action("Open to the right").with_icon(glyph::PanelRight),
                    menu::Item::action("Open in new window").with_icon(glyph::ExternalLink),
                    menu::Item::Separator,
                    menu::Item::action("Make a copy").with_icon(glyph::CopyPlus),
                    menu::Item::action("Move file to...").with_icon(glyph::FolderInput),
                    menu::Item::action("Bookmark").with_icon(glyph::Bookmark),
                    menu::Item::action("Merge entire file with...").with_icon(glyph::Merge),
                    menu::Item::action("Copy markdown to clipboard").with_icon(glyph::Copy),
                    menu::Item::Separator,
                    menu::Item::action("Copy path").with_icon(glyph::Copy),
                    menu::Item::action("Open version history").with_icon(glyph::Clock),
                    menu::Item::action("File recovery (snapshots)...").with_icon(glyph::RotateCcw),
                    menu::Item::Separator,
                    menu::Item::action("Open in default app").with_icon(glyph::AppWindow),
                    menu::Item::action("Show in system explorer").with_icon(glyph::FolderOpen),
                    menu::Item::Separator,
                    menu::Item::action("Rename...").with_icon(glyph::Pencil),
                    menu::Item::action("Delete")
                        .with_icon(glyph::Trash)
                        .danger(),
                    menu::Item::Separator,
                    menu::Item::action("Set icon...").with_icon(glyph::Sparkles),
                    menu::Item::action("Remove icon")
                        .with_icon(glyph::X)
                        .disabled(
                            !self.has_own_icon(
                                self.notes.get(_note).and_then(|n| n.path.as_deref()),
                            ),
                        ),
                ]
            }
            ExplorerMenu::Attachment(index) => {
                let is_image = self
                    .attachments
                    .get(index)
                    .is_some_and(|a| a.kind == crate::attachments::Kind::Image);
                let is_canvas = self
                    .attachments
                    .get(index)
                    .is_some_and(|a| a.kind == crate::attachments::Kind::Canvas);
                let is_base = self
                    .attachments
                    .get(index)
                    .is_some_and(|a| a.kind == crate::attachments::Kind::Base);
                let mut items = Vec::new();
                if is_image {
                    items.push(menu::Item::action("Preview").with_icon(glyph::Image));
                }
                if is_canvas {
                    items.push(menu::Item::action("Open canvas").with_icon(glyph::SquareDashed));
                }
                if is_base {
                    items.push(menu::Item::action("Open base").with_icon(glyph::Table));
                }
                items.push(menu::Item::action("Open in default app").with_icon(glyph::AppWindow));
                items.push(menu::Item::Separator);
                items.push(menu::Item::action("Copy markdown link").with_icon(glyph::Link2));
                items.push(menu::Item::action("Copy path").with_icon(glyph::Copy));
                items.push(
                    menu::Item::action("Show in system explorer").with_icon(glyph::FolderOpen),
                );
                items.push(menu::Item::Separator);
                items.push(menu::Item::action("Set icon...").with_icon(glyph::Sparkles));
                items.push(
                    menu::Item::action("Remove icon")
                        .with_icon(glyph::X)
                        .disabled(
                            !self.has_own_icon(
                                self.attachments.get(index).map(|a| a.path.as_path()),
                            ),
                        ),
                );
                items
            }
            ExplorerMenu::Folder(folder) => {
                let expanded = self.expanded.contains(&folder);
                let mut items = vec![
                    menu::Item::action(if expanded { "Collapse" } else { "Expand" }).with_icon(
                        if expanded {
                            glyph::ChevronDown
                        } else {
                            glyph::ChevronRight
                        },
                    ),
                ];
                if self
                    .folders
                    .get(folder)
                    .and_then(|f| f.path.as_ref())
                    .is_some()
                {
                    items.push(menu::Item::Separator);
                    items.push(
                        menu::Item::action("Reveal in file manager").with_icon(glyph::FolderOpen),
                    );
                    items.push(menu::Item::action("Copy path").with_icon(glyph::Copy));
                }
                items.push(menu::Item::Separator);
                items.push(menu::Item::action("New note").with_icon(glyph::FilePlus));
                items.push(menu::Item::action("New canvas").with_icon(glyph::SquareDashed));
                items.push(menu::Item::action("New base").with_icon(glyph::Table));
                items.push(menu::Item::Separator);
                items.push(menu::Item::action("Open vault...").with_icon(glyph::Folder));
                items.push(menu::Item::Separator);
                items.push(
                    menu::Item::action("Delete")
                        .with_icon(glyph::Trash)
                        .danger(),
                );
                items.push(menu::Item::Separator);
                items.push(menu::Item::action("Set icon...").with_icon(glyph::Sparkles));
                items.push(
                    menu::Item::action("Remove icon")
                        .with_icon(glyph::X)
                        .disabled(!self.has_own_icon(
                            self.folders.get(folder).and_then(|f| f.path.as_deref()),
                        )),
                );
                items
            }
        }
    }

    fn handle_explorer_menu(
        &mut self,
        key: ExplorerMenu,
        path: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(&index) = path.first() else {
            return;
        };
        match key {
            ExplorerMenu::Note(note) => {
                // Menu order (see explorer_menu_items):
                // 0 Open in new tab, 1 Open to the right, 2 Open in new window,
                // 3 sep, 4 Make a copy, 5 Move file to..., 6 Bookmark,
                // 7 Merge entire file with..., 8 Copy markdown to clipboard,
                // 9 sep, 10 Copy path, 11 Open version history,
                // 12 File recovery (snapshots)..., 13 sep,
                // 14 Open in default app, 15 Show in system explorer,
                // 16 sep, 17 Rename..., 18 Delete
                match index {
                    0 => self.show(note, cx),
                    1 => self.open_note_to_right(note, cx),
                    2 => self.open_note_in_new_window(note, window, cx),
                    4 => self.duplicate_note(note, cx),
                    5 => self.move_note_to_folder_picker(note, window, cx),
                    6 => self.toggle_bookmark(note, cx),
                    7 => self.merge_note_with_picker(note, window, cx),
                    8 => self.copy_markdown_to_clipboard(note, cx),
                    10 => self.copy_note_path(note, cx),
                    11 => self.open_version_history_for_note(note, cx),
                    12 => self.open_snapshot_browser(note, cx),
                    14 => self.open_note_in_default_app(note, cx),
                    15 => self.reveal_note_in_system_explorer(note, cx),
                    17 => self.prompt_rename_note(note, window, cx),
                    18 => self.request_delete_note(note, cx),
                    20 => {
                        let path = self.note_path(note);
                        let label = self.note_title(note);
                        self.open_icon_picker(path.as_deref(), label, false, window, cx);
                    }
                    21 => {
                        let path = self.note_path(note);
                        self.remove_icon_for_path(path.as_deref(), cx);
                    }
                    _ => {}
                }
            }
            ExplorerMenu::Attachment(attachment_index) => {
                // Menu order (see explorer_menu_items): images get a
                // leading Preview row, shifting the rest by one. `index`
                // is the menu row, `attachment_index` the file.
                let Some(attachment) = self.attachments.get(attachment_index) else {
                    return;
                };
                let path = attachment.path.clone();
                let is_image = attachment.kind == crate::attachments::Kind::Image;
                let is_canvas = attachment.kind == crate::attachments::Kind::Canvas;
                let is_base = attachment.kind == crate::attachments::Kind::Base;
                let shift = usize::from(is_image || is_canvas || is_base);
                match index {
                    0 if is_image || is_canvas || is_base => {
                        self.open_attachment(attachment_index, cx)
                    }
                    i if i == shift => self.open_path_in_default_app(&path, cx),
                    i if i == shift + 2 => {
                        // Link relative to the active note (or vault root),
                        // so it can be pasted straight into that note.
                        let from = self
                            .active_note()
                            .and_then(|note| self.note_dir(note))
                            .or_else(|| self.vault_path.clone());
                        let link = from
                            .as_deref()
                            .and_then(|from| crate::attachments::relative_link(from, &path))
                            .unwrap_or_else(|| path.display().to_string());
                        let name = path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("attachment");
                        let markdown = if is_image {
                            format!("![{name}]({link})")
                        } else {
                            format!("[{name}]({link})")
                        };
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown));
                        self.show_notice("Markdown link copied to clipboard", cx);
                    }
                    i if i == shift + 3 => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            path.display().to_string(),
                        ));
                    }
                    i if i == shift + 4 => self.reveal_in_file_manager(&path, cx),
                    i if i == shift + 6 => {
                        let label = path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("attachment")
                            .to_string();
                        self.open_icon_picker(Some(&path), label, false, window, cx);
                    }
                    i if i == shift + 7 => {
                        self.remove_icon_for_path(Some(&path), cx);
                    }
                    _ => {}
                }
            }
            ExplorerMenu::Folder(folder) => {
                let has_path = self
                    .folders
                    .get(folder)
                    .and_then(|f| f.path.as_ref())
                    .is_some();
                // no path:  [Expand/Collapse, sep, New note, New canvas, New base, sep, Open vault..., sep, Delete, sep, Set icon, Remove icon]
                // has path: [Expand/Collapse, sep, Reveal, Copy path, sep, New note, New canvas, New base, sep, Open vault..., sep, Delete, sep, Set icon, Remove icon]
                match (index, has_path) {
                    (0, _) => self.toggle_folder(folder, cx),
                    (2, true) => {
                        if let Some(path) = self.folders.get(folder).and_then(|f| f.path.clone()) {
                            self.reveal_in_file_manager(&path, cx);
                        }
                    }
                    (3, true) => {
                        if let Some(path) = self.folders.get(folder).and_then(|f| f.path.clone()) {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                path.display().to_string(),
                            ));
                        }
                    }
                    (2, false) | (5, true) => self.add_note(cx),
                    (3, false) | (6, true) => self.create_canvas_in(Some(folder), cx),
                    (4, false) | (7, true) => self.create_base_in(Some(folder), cx),
                    (6, false) | (9, true) => self.open_vault_picker(window, cx),
                    (8, false) | (11, true) => self.request_delete_folder(folder, cx),
                    (10, false) | (13, true) => {
                        let path = self.folders.get(folder).and_then(|f| f.path.clone());
                        let label = self
                            .folders
                            .get(folder)
                            .map(|f| f.name.clone())
                            .unwrap_or_else(|| "Folder".to_string());
                        self.open_icon_picker(path.as_deref(), label, true, window, cx);
                    }
                    (11, false) | (14, true) => {
                        let path = self.folders.get(folder).and_then(|f| f.path.clone());
                        self.remove_icon_for_path(path.as_deref(), cx);
                    }
                    _ => {}
                }
            }
        }
    }

    fn note_path(&self, note: usize) -> Option<PathBuf> {
        self.notes.get(note).and_then(|n| n.path.clone())
    }

    fn note_title(&self, note: usize) -> String {
        self.notes
            .get(note)
            .map(|n| n.title.clone())
            .unwrap_or_else(|| "Untitled".into())
    }

    /// Obsidian's "Open to the right": the note opens in the right
    /// pane, splitting first when there is only one pane.
    fn open_note_to_right(&mut self, note: usize, cx: &mut Context<Self>) {
        match &self.split {
            None => self.split_pane(crate::layout::SplitAxis::Right, cx),
            Some(split) if !split.focused_second => self.focus_pane(true, cx),
            Some(_) => {}
        }
        self.show(note, cx);
    }

    fn open_note_in_new_window(
        &mut self,
        note: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let vault = self.vault_path.clone();
        let note_path = self.note_path(note);
        let bounds = gpui::Bounds::centered(None, gpui::size(px(1200.0), px(800.0)), cx);
        let client_frame = cfg!(any(target_os = "linux", target_os = "freebsd"));
        let window_background = match client_frame {
            true => gpui::WindowBackgroundAppearance::Transparent,
            false => Theme::of(cx).window_background_appearance(),
        };
        cx.open_window(
            gpui::WindowOptions {
                window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                window_decorations: client_frame.then_some(gpui::WindowDecorations::Client),
                titlebar: Some(gpui::TitlebarOptions {
                    appears_transparent: true,
                    traffic_light_position: Some(gpui::point(px(9.0), px(9.0))),
                    ..Default::default()
                }),
                window_background,
                ..Default::default()
            },
            move |window, cx| {
                theme::appearance::observe_window(window, cx).detach();
                window.request_a11y_tree(true);
                let view = cx.new(|cx| {
                    let mut app = NotesApp::new(cx);
                    if let Some(vault) = vault.clone() {
                        app.load_vault_from_path(vault, cx);
                    }
                    if let Some(path) = note_path.clone() {
                        if let Some((i, _)) = app
                            .notes
                            .iter()
                            .enumerate()
                            .find(|(_, n)| n.path.as_ref() == Some(&path))
                        {
                            app.show(i, cx);
                        }
                    }
                    app
                });
                let theme = Theme::of(cx);
                let appearance = match (theme.window_background_appearance(), client_frame) {
                    (gpui::WindowBackgroundAppearance::Opaque, true) => {
                        gpui::WindowBackgroundAppearance::Transparent
                    }
                    (appearance, _) => appearance,
                };
                window.set_background_appearance(appearance);
                window.set_background_blur(theme.window_blur.into());
                view
            },
        )
        .detach_and_log_err(cx);
    }

    fn copy_note_path(&mut self, note: usize, cx: &mut Context<Self>) {
        let text = self
            .note_path(note)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| self.note_title(note));
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
    }

    fn open_note_in_default_app(&mut self, note: usize, cx: &mut Context<Self>) {
        if let Some(path) = self.note_path(note) {
            let _ = cx.open_with_system(&path);
        }
    }

    fn reveal_note_in_system_explorer(&mut self, note: usize, cx: &mut Context<Self>) {
        if let Some(path) = self.note_path(note) {
            self.reveal_in_file_manager(&path, cx);
        }
    }

    fn copy_markdown_to_clipboard(&mut self, note: usize, cx: &mut Context<Self>) {
        // There is no publish service; the menu item says what this does:
        // save the latest content to disk when possible, then copy the
        // markdown to the clipboard.
        self.commit(note, cx);
        self.ensure_loaded(note);
        let full_source = self.notes[note].full_source();
        if self.note_path(note).is_some() {
            self.write_note_to_disk(note, false, cx);
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(full_source));
        self.persist_state(cx);
        self.show_notice("Markdown copied to clipboard", cx);
    }

    fn unique_note_path(&self, dir: &Path, stem: &str) -> PathBuf {
        let mut candidate = dir.join(format!("{stem}.md"));
        let mut n = 2usize;
        while candidate.exists()
            || self
                .notes
                .iter()
                .any(|n| n.path.as_ref() == Some(&candidate))
        {
            candidate = dir.join(format!("{stem} {n}.md"));
            n += 1;
        }
        candidate
    }

    fn duplicate_note(&mut self, note: usize, cx: &mut Context<Self>) {
        self.commit(note, cx);
        self.ensure_loaded(note);
        let source = self.notes[note].source.clone();
        let note_frontmatter = self.notes[note].frontmatter.clone();
        let full_source = self.notes[note].full_source();
        let title = self.note_title(note);
        let folder = self.notes[note].folder;
        let (new_title, new_path) = if let Some(path) = self.note_path(note) {
            let dir = path.parent().unwrap_or_else(|| Path::new("."));
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(&title);
            let copy_stem = format!("{stem} copy");
            let new_path = self.unique_note_path(dir, &copy_stem);
            let new_title = new_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&copy_stem)
                .to_string();
            let hash = crate::watcher::content_hash(full_source.as_bytes());
            self.own_writes.record_write(&new_path, hash);
            if self.apply_save_result(
                &new_path,
                crate::save::atomic_write(&new_path, &full_source),
            ) {
                self.disk_hashes.insert(new_path.clone(), hash);
                (new_title, Some(new_path))
            } else {
                (format!("{title} copy"), None)
            }
        } else {
            (format!("{title} copy"), None)
        };

        let id = self.notes.len();
        self.notes.push(Note {
            title: new_title,
            source,
            frontmatter: note_frontmatter,
            folder,
            path: new_path,
        });
        self.index_note_content(id);
        self.show(id, cx);
    }

    fn move_note_to_folder_picker(
        &mut self,
        note: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.note_path(note) else {
            return;
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Move file to folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(dest_dir) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.move_note_to_dir(note, path, dest_dir, cx);
            })
            .ok();
        })
        .detach();
    }

    fn move_note_to_dir(
        &mut self,
        note: usize,
        old_path: PathBuf,
        dest_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let Some(file_name) = old_path.file_name() else {
            return;
        };
        let new_path = dest_dir.join(file_name);
        if new_path == old_path {
            return;
        }
        // Gather link-rewrite candidates while the index still knows the
        // note by its old name/path.
        let link_candidates = self.link_rewrite_candidates(&old_path);
        self.commit(note, cx);
        self.own_writes.record_rename(
            &old_path,
            &new_path,
            self.disk_hashes.get(&old_path).copied(),
        );
        if std::fs::rename(&old_path, &new_path).is_err() {
            // Cross-device fallback.
            if std::fs::copy(&old_path, &new_path).is_ok() {
                let _ = std::fs::remove_file(&old_path);
            } else {
                return;
            }
        }
        if let Some(hash) = self.disk_hashes.remove(&old_path) {
            self.disk_hashes.insert(new_path.clone(), hash);
        }
        self.missing.remove(&note);
        self.notes[note].path = Some(new_path.clone());
        self.notes[note].title = new_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&self.notes[note].title)
            .to_string();
        // Re-map folder if destination is inside a known vault folder.
        self.notes[note].folder = self.folder_for_path(&new_path);
        self.refresh_editor_base(note, cx);
        self.icon_renamed(&old_path, &new_path);
        self.folds_renamed(&old_path, &new_path);
        self.index_rename_path(&old_path, &new_path);
        self.move_note_snapshots(&old_path, &new_path);
        self.rewrite_links_for_rename(link_candidates, &old_path, &new_path, cx);
        self.schedule_recovery_sync(cx);
        self.refresh_git_status(cx);
        self.persist_state(cx);
        cx.notify();
    }

    fn folder_for_path(&self, path: &Path) -> Option<usize> {
        let parent = path.parent()?;
        self.folders
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let fp = f.path.as_ref()?;
                if parent == fp { Some(i) } else { None }
            })
            .next_back()
    }

    fn merge_note_with_picker(
        &mut self,
        note: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit(note, cx);
        self.ensure_loaded(note);
        // Append the body only: the target keeps its own frontmatter at
        // the top of the file, and the source note itself is kept, so
        // its properties are not lost.
        let source = self.notes[note].source.clone();
        let title = self.note_title(note);
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Merge entire file with...".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(target) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                let mut merged = std::fs::read_to_string(&target).unwrap_or_default();
                if !merged.ends_with('\n') && !merged.is_empty() {
                    merged.push('\n');
                }
                merged.push_str("\n\n");
                merged.push_str(&source);
                let merged_hash = crate::watcher::content_hash(merged.as_bytes());
                this.own_writes.record_write(&target, merged_hash);
                if this.apply_save_result(&target, crate::save::atomic_write(&target, &merged)) {
                    this.disk_hashes.insert(target.clone(), merged_hash);
                    // If target is an open/known note, refresh it.
                    if let Some((i, _)) = this
                        .notes
                        .iter()
                        .enumerate()
                        .find(|(_, n)| n.path.as_ref() == Some(&target))
                    {
                        this.conflicts.remove(&i);
                        this.missing.remove(&i);
                        let (merged_frontmatter, merged_body) = frontmatter::split(&merged);
                        this.notes[i].frontmatter = merged_frontmatter;
                        this.notes[i].source = merged_body;
                        this.index_note_content(i);
                        if this.open.contains_key(&i) {
                            // Recreate the open document/editor to reflect merged content.
                            this.drop_open(i, cx);
                            this.dirty.remove(&i);
                            this.ensure_open(i, cx);
                            this.pending_focus = Some(i);
                        }
                    } else {
                        // Add merged target as note if it's markdown.
                        let name = target
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("Merged note")
                            .to_string();
                        let folder = this.folder_for_path(&target);
                        let id = this.notes.len();
                        let (merged_frontmatter, merged_body) = frontmatter::split(&merged);
                        this.notes.push(Note {
                            title: name,
                            source: merged_body,
                            frontmatter: merged_frontmatter,
                            folder,
                            path: Some(target),
                        });
                        this.index_note_content(id);
                        this.show(id, cx);
                    }
                }
                // Keep source note; user asked for merge action, not delete.
                let _ = title;
                this.persist_state(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn prompt_rename_note(&mut self, note: usize, _window: &mut Window, cx: &mut Context<Self>) {
        // No built-in text prompt API; use a path save prompt to choose new filename/location.
        // This gives the user a native rename-like picker.
        let Some(old_path) = self.note_path(note) else {
            return;
        };
        let dir = old_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = old_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("note.md")
            .to_string();
        let receiver = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(new_path))) = receiver.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.rename_note_to_path(note, old_path, new_path, cx);
            })
            .ok();
        })
        .detach();
    }

    fn rename_note_to_path(
        &mut self,
        note: usize,
        old_path: PathBuf,
        mut new_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if new_path.extension().is_none() {
            new_path.set_extension("md");
        }
        if new_path == old_path {
            return;
        }
        let link_candidates = self.link_rewrite_candidates(&old_path);
        self.commit(note, cx);
        self.ensure_loaded(note);
        let source = self.notes[note].full_source();
        self.own_writes.record_rename(
            &old_path,
            &new_path,
            Some(crate::watcher::content_hash(source.as_bytes())),
        );
        // Ensure content exists at destination.
        if std::fs::rename(&old_path, &new_path).is_err() {
            if !self.apply_save_result(&new_path, crate::save::atomic_write(&new_path, &source)) {
                cx.notify();
                return;
            }
            let _ = std::fs::remove_file(&old_path);
        }
        self.disk_hashes.remove(&old_path);
        if let Some(hash) = crate::watcher::disk_hash(&new_path) {
            self.disk_hashes.insert(new_path.clone(), hash);
        }
        self.missing.remove(&note);
        self.notes[note].path = Some(new_path.clone());
        self.notes[note].title = new_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&self.notes[note].title)
            .to_string();
        self.notes[note].folder = self.folder_for_path(&new_path);
        self.refresh_editor_base(note, cx);
        self.folds_renamed(&old_path, &new_path);
        self.index_rename_path(&old_path, &new_path);
        self.move_note_snapshots(&old_path, &new_path);
        self.rewrite_links_for_rename(link_candidates, &old_path, &new_path, cx);
        self.schedule_recovery_sync(cx);
        self.refresh_git_status(cx);
        self.persist_state(cx);
        cx.notify();
    }

    // ---- delete: confirm first, then the OS trash ------------------------

    fn set_status(&mut self, message: String, is_error: bool) {
        self.status_message = Some((message, is_error));
    }

    /// Ask before deleting a note. Every delete entry point (explorer and
    /// editor context menus) lands here; nothing is removed until the
    /// dialog's Delete button calls [`Self::confirm_delete`].
    fn request_delete_note(&mut self, note: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.notes.get(note) else {
            return;
        };
        self.pending_delete = Some(PendingDelete {
            kind: PendingDeleteKind::Note(note),
            name: entry.title.clone(),
            path: entry.path.clone(),
        });
        cx.notify();
    }

    fn request_delete_folder(&mut self, folder: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.folders.get(folder) else {
            return;
        };
        if entry.path.is_some() && entry.path == self.vault_path {
            self.set_status("The vault folder itself cannot be deleted.".into(), true);
            cx.notify();
            return;
        }
        self.pending_delete = Some(PendingDelete {
            kind: PendingDeleteKind::Folder(folder),
            name: entry.name.clone(),
            path: entry.path.clone(),
        });
        cx.notify();
    }

    fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        if self.pending_delete.take().is_some() {
            cx.notify();
        }
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_delete.take() else {
            return;
        };
        // Indices may have shifted while the dialog was up; only delete the
        // exact note/folder the dialog named.
        let still_same = match pending.kind {
            PendingDeleteKind::Note(note) => self
                .notes
                .get(note)
                .is_some_and(|n| n.path == pending.path && n.title == pending.name),
            PendingDeleteKind::Folder(folder) => self
                .folders
                .get(folder)
                .is_some_and(|f| f.path == pending.path && f.name == pending.name),
        };
        if !still_same {
            self.set_status(
                format!(
                    "\u{201c}{}\u{201d} changed while the dialog was open; nothing was deleted.",
                    pending.name
                ),
                true,
            );
            cx.notify();
            return;
        }
        match pending.kind {
            PendingDeleteKind::Note(note) => self.delete_note(note, cx),
            PendingDeleteKind::Folder(folder) => {
                self.delete_folder(folder, cx);
                self.snapshot_browser = None;
                self.schedule_recovery_sync(cx);
            }
        }
    }

    /// The folder indices under `folder` (itself included) and the notes in
    /// any of them.
    fn folder_subtree(&self, folder: usize) -> (HashSet<usize>, HashSet<usize>) {
        let mut folders = HashSet::new();
        let mut stack = vec![folder];
        while let Some(current) = stack.pop() {
            if !folders.insert(current) {
                continue;
            }
            for (index, entry) in self.folders.iter().enumerate() {
                if entry.parent == Some(current) {
                    stack.push(index);
                }
            }
        }
        let notes = self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| note.folder.is_some_and(|f| folders.contains(&f)))
            .map(|(index, _)| index)
            .collect();
        (folders, notes)
    }

    /// Delete a confirmed note: move its file to the OS trash (never a
    /// permanent delete), then close its tab and drop it from the vault.
    /// On any failure the note is kept and the error lands in the status bar.
    fn delete_note(&mut self, note: usize, cx: &mut Context<Self>) {
        if note >= self.notes.len() {
            return;
        }
        let title = self.notes[note].title.clone();
        let path = self.note_path(note);
        let had_path = path.is_some();
        self.commit(note, cx);
        if let Some(path) = path.as_ref() {
            // Write unsaved changes first so the trashed copy is the latest
            // version, not the stale one already on disk.
            if self.dirty.contains(&note) {
                self.ensure_loaded(note);
                if let Err(error) = crate::save::atomic_write(path, &self.notes[note].full_source())
                {
                    self.set_status(
                        format!(
                            "Could not save \u{201c}{title}\u{201d} before deleting it: {error}"
                        ),
                        true,
                    );
                    cx.notify();
                    return;
                }
                self.dirty.remove(&note);
            }
            self.own_writes.record_removal(path);
            self.disk_hashes.remove(path);
            // Already gone (external delete via watcher): nothing to trash.
            if std::fs::symlink_metadata(path).is_ok()
                && let Err(error) = crate::trash::move_to_trash(path)
            {
                self.set_status(
                    format!("Could not move \u{201c}{title}\u{201d} to the trash: {error}"),
                    true,
                );
                cx.notify();
                return;
            }
        }
        if let Some(path) = path.as_ref() {
            self.index_remove_path(path);
        }
        // Remove from tabs/open/history/bookmarks/dirty.
        self.tabs.close(&note);
        self.drop_open(note, cx);
        self.dirty.remove(&note);
        self.bookmarked.remove(&note);
        self.history.retain(|n| *n != note);
        if self.history.is_empty() {
            self.history_at = 0;
        } else {
            self.history_at = self.history_at.min(self.history.len() - 1);
        }

        // Remove note and fix indices.
        self.notes.remove(note);
        // Fix tabs
        let order: Vec<usize> = self
            .tabs
            .tabs()
            .iter()
            .copied()
            .filter(|n| *n != note)
            .map(|n| if n > note { n - 1 } else { n })
            .collect();
        let active = self.tabs.active().copied().and_then(|n| {
            if n == note {
                None
            } else if n > note {
                Some(n - 1)
            } else {
                Some(n)
            }
        });
        self.tabs = Strip::from_iter(order.clone());
        if let Some(active) = active {
            self.tabs.open(active);
        } else if let Some(last) = order.last().copied() {
            self.tabs.open(last);
        }
        self.remap_other_pane(&|n| {
            if n == note {
                None
            } else if n > note {
                Some(n - 1)
            } else {
                Some(n)
            }
        });

        // Fix open map keys
        let old_open = std::mem::take(&mut self.open);
        for (k, v) in old_open {
            if k == note {
                continue;
            }
            let k = if k > note { k - 1 } else { k };
            self.open.insert(k, v);
        }
        // Fix dirty/bookmarked/history
        self.dirty = self
            .dirty
            .iter()
            .copied()
            .filter(|n| *n != note)
            .map(|n| if n > note { n - 1 } else { n })
            .collect();
        self.bookmarked = self
            .bookmarked
            .iter()
            .copied()
            .filter(|n| *n != note)
            .map(|n| if n > note { n - 1 } else { n })
            .collect();
        self.autosave.shift_after_removal(note);
        self.close_guard_armed = match self.close_guard_armed {
            Some(n) if n == note => None,
            Some(n) if n > note => Some(n - 1),
            other => other,
        };
        self.conflicts = self
            .conflicts
            .iter()
            .copied()
            .filter(|n| *n != note)
            .map(|n| if n > note { n - 1 } else { n })
            .collect();
        self.missing = self
            .missing
            .iter()
            .copied()
            .filter(|n| *n != note)
            .map(|n| if n > note { n - 1 } else { n })
            .collect();
        for n in &mut self.history {
            if *n > note {
                *n -= 1;
            }
        }
        // pending focus / cursor
        if let Some(p) = self.pending_focus {
            if p == note {
                self.pending_focus = self.tabs.active().copied();
            } else if p > note {
                self.pending_focus = Some(p - 1);
            }
        }
        if self.tree_cursor >= self.notes.len() && !self.notes.is_empty() {
            self.tree_cursor = self.notes.len() - 1;
        }
        if let Some(active) = self.tabs.active().copied() {
            self.pending_focus = Some(active);
        }
        self.set_status(
            if had_path {
                format!("Moved \u{201c}{title}\u{201d} to the trash")
            } else {
                format!("Discarded \u{201c}{title}\u{201d}")
            },
            false,
        );
        // Indices shifted: a snapshot dialog naming a note index would
        // now point at a different note. Its snapshots stay on disk.
        self.snapshot_browser = None;
        self.schedule_recovery_sync(cx);
        self.refresh_git_status(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Delete a confirmed folder. A folder on disk is trashed whole, with
    /// every note and subfolder in it; a virtual folder (no path) is only
    /// removed from the explorer and its children move up to its parent.
    /// On any failure nothing is removed and the error lands in the status bar.
    fn delete_folder(&mut self, folder: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.folders.get(folder) else {
            return;
        };
        let name = entry.name.clone();
        let path = entry.path.clone();
        let parent = entry.parent;
        if path.is_some() && path == self.vault_path {
            self.set_status("The vault folder itself cannot be deleted.".into(), true);
            cx.notify();
            return;
        }
        let (removed_folders, removed_notes) = if path.is_some() {
            self.folder_subtree(folder)
        } else {
            (HashSet::from([folder]), HashSet::new())
        };
        if let Some(path) = path.as_ref() {
            // Save dirty notes in the subtree so their trashed copies are
            // the latest versions.
            for &note in &removed_notes {
                if !self.dirty.contains(&note) {
                    continue;
                }
                self.commit(note, cx);
                if let Some(note_path) = self.note_path(note) {
                    self.ensure_loaded(note);
                    if let Err(error) =
                        crate::save::atomic_write(&note_path, &self.notes[note].full_source())
                    {
                        self.set_status(
                            format!(
                                "Could not save \u{201c}{}\u{201d} before deleting the folder: {error}",
                                self.notes[note].title
                            ),
                            true,
                        );
                        cx.notify();
                        return;
                    }
                }
            }
            self.own_writes.record_removal(path);
            self.disk_hashes.retain(|p, _| !p.starts_with(path));
            if self.index_building {
                // Reconciled from disk when the build lands (the files
                // will be gone, so their entries drop out).
                for &note in &removed_notes {
                    if let Some(note_path) = self.note_path(note) {
                        self.index_pending.insert(note_path);
                    }
                }
            }
            self.index.remove_prefix(path);
            if let Err(error) = crate::trash::move_to_trash(path) {
                self.set_status(
                    format!("Could not move folder \u{201c}{name}\u{201d} to the trash: {error}"),
                    true,
                );
                cx.notify();
                return;
            }
        } else {
            for child in &mut self.folders {
                if child.parent == Some(folder) {
                    child.parent = parent;
                }
            }
            for note in &mut self.notes {
                if note.folder == Some(folder) {
                    note.folder = parent;
                }
            }
            for attachment in &mut self.attachments {
                if attachment.folder == Some(folder) {
                    attachment.folder = parent;
                }
            }
        }
        self.remove_notes_and_folders(&removed_notes, &removed_folders);
        self.set_status(
            if path.is_some() {
                format!("Moved folder \u{201c}{name}\u{201d} to the trash")
            } else {
                format!("Removed folder \u{201c}{name}\u{201d}")
            },
            false,
        );
        self.refresh_git_status(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Drop the given notes/folders and remap every index that pointed at
    /// the survivors (tabs, open editors, history, expansion, focus).
    fn remove_notes_and_folders(
        &mut self,
        removed_notes: &HashSet<usize>,
        removed_folders: &HashSet<usize>,
    ) {
        let note_map: HashMap<usize, usize> = (0..self.notes.len())
            .filter(|index| !removed_notes.contains(index))
            .enumerate()
            .map(|(new, old)| (old, new))
            .collect();
        let folder_map: HashMap<usize, usize> = (0..self.folders.len())
            .filter(|index| !removed_folders.contains(index))
            .enumerate()
            .map(|(new, old)| (old, new))
            .collect();

        let mut notes = Vec::new();
        for (old, mut note) in std::mem::take(&mut self.notes).into_iter().enumerate() {
            if removed_notes.contains(&old) {
                continue;
            }
            note.folder = note.folder.and_then(|f| folder_map.get(&f).copied());
            notes.push(note);
        }
        self.notes = notes;

        let mut folders = Vec::new();
        for (old, mut folder) in std::mem::take(&mut self.folders).into_iter().enumerate() {
            if removed_folders.contains(&old) {
                continue;
            }
            folder.parent = folder.parent.and_then(|f| folder_map.get(&f).copied());
            folders.push(folder);
        }
        self.folders = folders;

        self.attachments.retain(|attachment| {
            attachment
                .folder
                .is_none_or(|folder| !removed_folders.contains(&folder))
        });
        for attachment in &mut self.attachments {
            attachment.folder = attachment.folder.and_then(|f| folder_map.get(&f).copied());
        }
        if let Some(preview) = &self.attachment_preview {
            if !self.attachments.iter().any(|a| &a.path == preview) {
                self.attachment_preview = None;
            }
        }

        let order: Vec<usize> = self
            .tabs
            .tabs()
            .iter()
            .filter_map(|note| note_map.get(note).copied())
            .collect();
        let active = self
            .tabs
            .active()
            .copied()
            .and_then(|note| note_map.get(&note).copied());
        self.tabs = Strip::from_iter(order.clone());
        if let Some(active) = active.or_else(|| order.last().copied()) {
            self.tabs.open(active);
        }
        self.remap_other_pane(&|n| note_map.get(&n).copied());

        self.open = std::mem::take(&mut self.open)
            .into_iter()
            .filter_map(|(note, open)| note_map.get(&note).map(|&new| (new, open)))
            .collect();
        self.dirty = self
            .dirty
            .iter()
            .filter_map(|note| note_map.get(note).copied())
            .collect();
        self.bookmarked = self
            .bookmarked
            .iter()
            .filter_map(|note| note_map.get(note).copied())
            .collect();
        self.history = self
            .history
            .iter()
            .filter_map(|note| note_map.get(note).copied())
            .collect();
        self.history_at = if self.history.is_empty() {
            0
        } else {
            self.history_at.min(self.history.len() - 1)
        };
        self.expanded = self
            .expanded
            .iter()
            .filter_map(|folder| folder_map.get(folder).copied())
            .collect();
        self.pending_focus = self
            .pending_focus
            .and_then(|note| note_map.get(&note).copied())
            .or_else(|| self.tabs.active().copied());
        let history_note = self
            .version_history
            .as_ref()
            .map(|history| note_map.get(&history._note).copied());
        match history_note {
            Some(Some(new)) => {
                if let Some(history) = self.version_history.as_mut() {
                    history._note = new;
                }
            }
            Some(None) => {
                self.version_history = None;
                self.history_tab_active = false;
            }
            None => {}
        }
        if self.tree_cursor >= self.notes.len() && !self.notes.is_empty() {
            self.tree_cursor = self.notes.len() - 1;
        }
    }

    /// The delete-confirmation modal, styled after the settings overlay:
    /// scrim, dialog card, Cancel / Delete. Backdrop click and Escape
    /// (via `on_close_settings`) cancel.
    fn render_delete_confirm(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(pending) = self.pending_delete.as_ref() else {
            return gpui::div().into_any_element();
        };
        let (title, body, confirm_label) = match pending.kind {
            PendingDeleteKind::Note(note) => {
                let mut body = if pending.path.is_some() {
                    format!(
                        "\u{201c}{}\u{201d} will be moved to the trash. You can restore it from there until the trash is emptied.",
                        pending.name
                    )
                } else {
                    format!(
                        "\u{201c}{}\u{201d} has not been saved to a file yet. It will be discarded.",
                        pending.name
                    )
                };
                if self.dirty.contains(&note) {
                    body.push_str(
                        " It has unsaved changes; the latest version will be written to the file first, so the trashed copy is current.",
                    );
                }
                ("Delete note?", body, "Delete")
            }
            PendingDeleteKind::Folder(folder) => {
                if pending.path.is_some() {
                    let (_, notes) = self.folder_subtree(folder);
                    let contents = match notes.len() {
                        0 => "It contains no notes.".to_string(),
                        1 => "It contains 1 note.".to_string(),
                        count => format!("It contains {count} notes."),
                    };
                    (
                        "Delete folder?",
                        format!(
                            "\u{201c}{}\u{201d} and everything in it will be moved to the trash. {contents} You can restore it from there until the trash is emptied.",
                            pending.name
                        ),
                        "Delete",
                    )
                } else {
                    (
                        "Remove folder?",
                        format!(
                            "\u{201c}{}\u{201d} is not a folder on disk. It will be removed from the explorer, and anything in it will move to its parent.",
                            pending.name
                        ),
                        "Remove",
                    )
                }
            }
        };
        let hover = theme.element_hover;
        let danger = theme.danger;
        let danger_hover = theme.danger_muted;
        let card = gpui::div()
            .id("delete-confirm-card")
            .w(px(420.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_dialog)
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                gpui::div()
                    .text_size(px(15.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(title),
            )
            .child(
                gpui::div()
                    .text_size(px(13.0))
                    .text_color(theme.text_muted)
                    .child(body),
            )
            .child(
                stack::row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        gpui::div()
                            .id("delete-confirm-cancel")
                            .px(px(14.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.border)
                            .hover(move |style| style.bg(hover))
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .text_color(theme.text)
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_delete(cx))),
                    )
                    .child(
                        gpui::div()
                            .id("delete-confirm-delete")
                            .px(px(14.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .bg(danger)
                            .hover(move |style| style.bg(danger_hover))
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.on_accent)
                            .child(confirm_label)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_delete(cx))),
                    ),
            );
        gpui::div()
            .id("delete-confirm-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel_delete(cx)),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(card)
            .into_any_element()
    }

    /// MCP master switch for the open vault. Written through to
    /// `<vault>/.mindvault/state.json` immediately; a running
    /// `mindvault-mcp` re-reads it on every request, so turning this
    /// off revokes connected clients without a restart.
    pub(crate) fn toggle_mcp_enabled(&mut self, cx: &mut Context<Self>) {
        self.settings.mcp_enabled = !self.settings.mcp_enabled;
        self.persist_state(cx);
        cx.notify();
    }

    /// MCP write capability for the open vault (see
    /// `toggle_mcp_enabled`); write-through like every setting.
    pub(crate) fn toggle_mcp_allow_write(&mut self, cx: &mut Context<Self>) {
        self.settings.mcp_allow_write = !self.settings.mcp_allow_write;
        self.persist_state(cx);
        cx.notify();
    }

    // ---- plugins (host v1; see `plugins.rs`) ------------------------------

    pub(crate) fn plugin_entries(&self) -> Vec<crate::plugins::EntryInfo> {
        self.plugins.entries()
    }

    pub(crate) fn plugin_settings(&self) -> &crate::plugins::PluginVaultSettings {
        &self.plugin_settings
    }

    pub(crate) fn plugin_commands(&self) -> Vec<crate::plugins::PluginCommand> {
        self.plugins.commands()
    }

    pub(crate) fn plugin_generation(&self) -> u64 {
        self.plugins.generation()
    }

    pub(crate) fn plugin_setting_field(
        &self,
        plugin_id: &str,
        key: &str,
    ) -> Option<Entity<TextField>> {
        self.plugin_setting_fields
            .get(&format!("{plugin_id}:{key}"))
            .cloned()
    }

    /// (Re)discover and load this vault's plugins under the current
    /// decisions, rebuild the host-rendered setting fields, and
    /// surface/persist whatever `onload` produced.
    fn reload_plugins(&mut self, cx: &mut Context<Self>) {
        let effects = self
            .plugins
            .load(self.vault_path.as_deref(), &self.plugin_settings);
        self.apply_plugin_effects(effects, cx, false);
        self.rebuild_plugin_setting_fields(cx);
        cx.notify();
    }

    fn rebuild_plugin_setting_fields(&mut self, cx: &mut Context<Self>) {
        self.plugin_setting_fields.clear();
        for entry in self.plugins.entries() {
            if entry.status != crate::plugins::PluginStatus::Loaded {
                continue;
            }
            for def in &entry.setting_defs {
                if def.kind != crate::plugins::SettingKind::Text {
                    continue;
                }
                let value = entry
                    .setting_value(def)
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let field = cx.new(|cx| {
                    let mut field = TextField::new(cx);
                    field.set_content(value, cx);
                    field
                });
                let plugin_id = def.plugin_id.clone();
                let key = def.key.clone();
                cx.subscribe(&field, move |this, field, event, cx| {
                    if let FieldEvent::Changed(_) = event {
                        let value = field.read(cx).content().to_string();
                        this.set_plugin_setting_text(&plugin_id, &key, value, cx);
                    }
                })
                .detach();
                self.plugin_setting_fields
                    .insert(format!("{}:{}", def.plugin_id, def.key), field);
            }
        }
    }

    /// Surface plugin side effects: last notice wins the status bar,
    /// written notes refresh explorer/index (a dirty open buffer is
    /// never overwritten — it becomes a conflict, exactly like an
    /// external edit), settings data persists through immediately.
    fn apply_plugin_effects(
        &mut self,
        effects: crate::plugins::Effects,
        cx: &mut Context<Self>,
        show_notices: bool,
    ) {
        if let Some((plugin_id, data)) = effects.data {
            self.plugin_settings.data.insert(plugin_id, data);
            self.persist_state(cx);
        }
        if let Some((plugin_id, secret_keys)) = effects.secret_keys {
            self.plugin_settings
                .secret_keys
                .insert(plugin_id, secret_keys);
            self.persist_state(cx);
        }
        for path in &effects.written {
            match self.note_index_for_path(path) {
                Some(note) if self.dirty.contains(&note) => {
                    self.index_path_from_disk(path);
                    self.conflicts.insert(note);
                    self.watcher_status = Some(format!(
                        "\u{201c}{}\u{201d} was changed by a plugin; your unsaved edits are kept.",
                        self.notes[note].title
                    ));
                }
                Some(note) => {
                    self.reload_note_from_disk(note, cx, false);
                }
                None => {
                    self.handle_external_change(
                        crate::watcher::VaultChange {
                            path: path.clone(),
                            kind: crate::watcher::ChangeKind::Created,
                        },
                        cx,
                    );
                }
            }
        }
        if show_notices {
            if let Some(notice) = effects.notices.last() {
                self.show_notice(notice.clone(), cx);
            }
        }
        if !effects.written.is_empty() {
            self.refresh_git_status(cx);
            cx.notify();
        }
    }

    /// Snapshot the active note (live buffer, frontmatter included)
    /// for `workspace.activeNote()`.
    fn sync_plugin_active_note(&mut self, cx: &App) {
        let active = self.active_note().and_then(|note| {
            self.commit(note, cx);
            let note = self.notes.get(note)?;
            let path = note.path.as_ref().and_then(|path| {
                self.vault_path
                    .as_ref()
                    .and_then(|vault| path.strip_prefix(vault).ok())
                    .map(|relative| relative.to_string_lossy().replace('\\', "/"))
            });
            Some(crate::plugins::ActiveNote {
                path,
                title: note.title.clone(),
                content: note.full_source(),
            })
        });
        self.plugins.set_active_note(active);
    }

    pub(crate) fn run_plugin_command(
        &mut self,
        plugin_id: &str,
        command_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.sync_plugin_active_note(cx);
        let (effects, result) = self.plugins.run_command(plugin_id, command_id);
        self.apply_plugin_effects(effects, cx, true);
        if let Err(error) = result {
            self.show_notice(format!("Plugin {plugin_id} error: {error}"), cx);
        }
        cx.notify();
    }

    /// Markdown post-processors for host-driven renders (PDF export).
    /// Returns the transformed markdown; processor errors are
    /// notices, never export failures. The stored note is untouched.
    pub(crate) fn apply_plugin_post_processors(
        &mut self,
        markdown: &str,
        path: Option<&str>,
        cx: &mut Context<Self>,
    ) -> String {
        let (transformed, effects, errors) = self.plugins.apply_post_processors(markdown, path);
        self.apply_plugin_effects(effects, cx, true);
        if let Some(error) = errors.first() {
            self.show_notice(format!("Plugin post-processor error: {error}"), cx);
        }
        transformed
    }

    /// Plugin fence rendering for the markdown block-renderer
    /// dispatch in `tasks.rs`: `(generation, result)` when a loaded
    /// plugin claims `language`.
    pub(crate) fn render_plugin_fence(
        &self,
        language: &str,
        code: &str,
    ) -> Option<(u64, Result<String, String>)> {
        self.plugins
            .render_fence(language, code)
            .map(|result| (self.plugins.generation(), result))
    }

    /// OS-keychain availability for Settings -> Plugins.
    pub(crate) fn plugin_secrets_status(&self) -> Result<(), String> {
        self.plugins.secrets_status()
    }

    /// Delete one stored plugin secret from the OS keychain and
    /// the key-name index (Settings -> Plugins). Values never
    /// enter the vault; only the name was indexed there.
    pub(crate) fn delete_plugin_secret(
        &mut self,
        plugin_id: &str,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        match self.plugins.delete_secret(plugin_id, key) {
            Ok(effects) => {
                if let Some(keys) = self.plugin_settings.secret_keys.get_mut(plugin_id) {
                    keys.retain(|stored| stored != key);
                }
                self.persist_state(cx);
                self.apply_plugin_effects(effects, cx, false);
                self.show_notice(
                    format!("Deleted secret \u{201c}{key}\u{201d} for {plugin_id}"),
                    cx,
                );
            }
            Err(error) => self.show_notice(error, cx),
        }
        cx.notify();
    }

    pub(crate) fn toggle_plugin_enabled(&mut self, plugin_id: &str, cx: &mut Context<Self>) {
        if self.plugin_settings.is_enabled(plugin_id) {
            self.plugin_settings.disable(plugin_id);
        } else {
            let declared = self
                .plugins
                .entries()
                .into_iter()
                .find(|entry| entry.id() == plugin_id)
                .and_then(|entry| entry.manifest)
                .map(|manifest| manifest.permissions)
                .unwrap_or_default();
            self.plugin_settings.enable(plugin_id, &declared);
        }
        self.persist_state(cx);
        self.reload_plugins(cx);
    }

    pub(crate) fn toggle_plugin_grant(
        &mut self,
        plugin_id: &str,
        permission: crate::plugins::Permission,
        cx: &mut Context<Self>,
    ) {
        self.plugin_settings.toggle_grant(plugin_id, permission);
        self.persist_state(cx);
        self.reload_plugins(cx);
    }

    pub(crate) fn toggle_plugin_safe_mode(&mut self, cx: &mut Context<Self>) {
        self.plugin_settings.safe_mode = !self.plugin_settings.safe_mode;
        self.persist_state(cx);
        self.reload_plugins(cx);
    }

    pub(crate) fn rescan_plugins(&mut self, cx: &mut Context<Self>) {
        self.reload_plugins(cx);
        let count = self.plugins.entries().len();
        self.show_notice(
            format!("Plugins rescanned: {count} found in this vault"),
            cx,
        );
    }

    pub(crate) fn install_example_plugin(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to install the example plugin", cx);
            return;
        };
        match crate::plugins::install_example(&vault) {
            Ok(()) => {
                self.reload_plugins(cx);
                self.show_notice(
                    "Example plugin installed (Word Count). Enable it below to run it.",
                    cx,
                );
            }
            Err(error) => self.show_notice(error, cx),
        }
    }

    pub(crate) fn set_plugin_setting_toggle(
        &mut self,
        plugin_id: &str,
        key: &str,
        value: bool,
        cx: &mut Context<Self>,
    ) {
        match self
            .plugins
            .set_setting_value(plugin_id, key, serde_json::Value::Bool(value))
        {
            Ok(effects) => {
                self.apply_plugin_effects(effects, cx, false);
                cx.notify();
            }
            Err(error) => self.show_notice(error, cx),
        }
    }

    fn set_plugin_setting_text(
        &mut self,
        plugin_id: &str,
        key: &str,
        value: String,
        cx: &mut Context<Self>,
    ) {
        // The field-change echo of a rebuild/restore carries the
        // value already stored; only real edits write through.
        let current = self
            .plugin_settings
            .data
            .get(plugin_id)
            .and_then(|data| data.get(key))
            .and_then(|value| value.as_str())
            .map(str::to_string);
        if current.as_deref() == Some(value.as_str()) {
            return;
        }
        match self
            .plugins
            .set_setting_value(plugin_id, key, serde_json::Value::String(value))
        {
            Ok(effects) => self.apply_plugin_effects(effects, cx, false),
            Err(error) => self.show_notice(error, cx),
        }
    }

    pub(crate) fn toggle_git_integration(&mut self, cx: &mut Context<Self>) {
        self.settings.git_integration_enabled = !self.settings.git_integration_enabled;
        self.refresh_git_status(cx);
        self.arm_git_auto_commit_timer(cx);
        if self.left_view == LeftView::Git {
            self.refresh_git_panel(cx);
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// Drop any pending/in-flight badge result without starting a
    /// load (quit/vault-switch flush has only `&mut App`, no entity
    /// context to spawn on; the next vault open refreshes).
    fn invalidate_git_status(&mut self) {
        self.git_status_generation = self.git_status_generation.wrapping_add(1);
        self.git_status_pending = false;
    }

    /// Request a git-badge refresh. Never runs git on the UI thread:
    /// `git status` measured 124-258ms on a 10k-untracked repo, and
    /// this is called on every save/rename/delete (~40 call sites).
    /// Loads run on a background thread, coalesced to one in flight
    /// plus one trailing reload; stale results (vault switched) are
    /// dropped by generation. Badges keep showing the previous map
    /// until the new one lands.
    pub(crate) fn refresh_git_status(&mut self, cx: &mut Context<Self>) {
        if !self.settings.git_integration_enabled || self.vault_path.is_none() {
            self.git_status = crate::git::GitStatusMap::default();
            self.invalidate_git_status();
            return;
        }
        if self.git_status_loading {
            self.git_status_pending = true;
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        self.git_status_generation = self.git_status_generation.wrapping_add(1);
        let generation = self.git_status_generation;
        self.git_status_loading = true;
        cx.spawn(async move |this, cx| {
            let map = cx
                .background_spawn(async move { crate::git::load_status(&vault) })
                .await;
            this.update(cx, |this, cx| {
                this.git_status_loading = false;
                if this.git_status_generation == generation {
                    this.git_status = map;
                }
                if this.git_status_pending {
                    this.git_status_pending = false;
                    this.refresh_git_status(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `(status, staged)` for the explorer badge.
    fn git_status_for_note(&self, note: usize) -> Option<(crate::git::GitFileStatus, bool)> {
        if !self.settings.git_integration_enabled {
            return None;
        }
        let path = self.notes.get(note)?.path.as_ref()?;
        Some((
            self.git_status.status_for_path(path)?,
            self.git_status.is_staged(path),
        ))
    }

    fn git_status_for_folder(&self, folder: usize) -> Option<(crate::git::GitFileStatus, bool)> {
        if !self.settings.git_integration_enabled {
            return None;
        }
        let path = self.folders.get(folder)?.path.as_ref()?;
        Some((
            self.git_status.status_for_folder(path)?,
            self.git_status.folder_has_staged(path),
        ))
    }

    fn git_status_for_attachment(&self, index: usize) -> Option<(crate::git::GitFileStatus, bool)> {
        if !self.settings.git_integration_enabled {
            return None;
        }
        let path = &self.attachments.get(index)?.path;
        Some((
            self.git_status.status_for_path(path)?,
            self.git_status.is_staged(path),
        ))
    }

    fn git_status_color(&self, theme: &Theme, status: crate::git::GitFileStatus) -> gpui::Hsla {
        match status {
            crate::git::GitFileStatus::Modified => theme.warning,
            crate::git::GitFileStatus::Added | crate::git::GitFileStatus::Untracked => {
                theme.success
            }
            crate::git::GitFileStatus::Deleted | crate::git::GitFileStatus::Conflict => {
                theme.danger
            }
            crate::git::GitFileStatus::Renamed => theme.accent,
            crate::git::GitFileStatus::Ignored => theme.text_faint,
        }
    }

    /// `M●` staged, `M○` worktree-only: staged and unstaged used to
    /// paint the identical letter. Untracked/conflict/ignored have
    /// no index state, so they stay bare.
    fn git_status_label(status: crate::git::GitFileStatus, staged: bool) -> String {
        use crate::git::GitFileStatus as S;
        match status {
            S::Modified | S::Added | S::Deleted | S::Renamed => {
                format!("{}{}", status.label(), if staged { "●" } else { "○" })
            }
            S::Untracked | S::Conflict | S::Ignored => status.label().to_string(),
        }
    }

    /// Parse `git show`'s unified diff into displayable rows, counting the
    /// additions/deletions the header reports.
    /// Rebuild the painted diff rows for the current mode.
    fn refresh_diff_display(&mut self) {
        let Some(state) = self.version_history.as_mut() else {
            return;
        };
        // While loading, rows are empty and display holds the progress
        // notice; rebuilding from empty rows used to erase it, leaving
        // a blank pane until the diff arrived (scenario audit).
        if state.loading && state.rows.is_empty() {
            return;
        }
        state.display = diff_view::display_rows(&state.rows, state.mode);
    }

    pub(crate) fn open_version_history_for_note(&mut self, note: usize, cx: &mut Context<Self>) {
        let Some(path) = self.note_path(note) else {
            return;
        };
        let title = self.note_title(note);
        self.version_history = Some(VersionHistoryState {
            _note: note,
            title,
            path: path.clone(),
            commits: Vec::new(),
            selected: None,
            rows: Vec::new(),
            loading_more: false,
            is_repo: None,
            commit_scroll: gpui::UniformListScrollHandle::default(),
            display: vec![DiffDisplayRow::Notice {
                text: "Scanning git history…".to_string(),
                tone: DiffNoticeTone::Loading,
            }],
            mode: if self.settings.diff_view_mode == "unified" {
                DiffViewMode::Unified
            } else {
                DiffViewMode::Split
            },
            loading: true,
            show_commits: self.settings.diff_show_commits,
            scanned_commits: 0,
            total_commits: None,
            progress_label: "Scanning git history…".to_string(),
            additions: 0,
            deletions: 0,
        });
        self.history_tab_active = true;
        self.refresh_diff_display();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let path_bg = path.clone();
            // Phase 1: count total commits for this file (quick indicator baseline).
            let (total, is_repo) = cx
                .background_spawn({
                    let path_bg = path_bg.clone();
                    async move {
                        (
                            crate::git::file_history_count(&path_bg),
                            crate::git::is_repo(&path_bg),
                        )
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                let Some(state) = this.version_history.as_mut() else {
                    return;
                };
                if state.path != path {
                    return;
                }
                state.total_commits = total;
                state.is_repo = Some(is_repo);
                state.progress_label = match total {
                    Some(t) => format!("Scanning git history… 0/{t} commits"),
                    None => "Scanning git history…".to_string(),
                };
                if state.rows.is_empty() {
                    state.display = vec![DiffDisplayRow::Notice {
                        text: state.progress_label.clone(),
                        tone: DiffNoticeTone::Loading,
                    }];
                    this.refresh_diff_display();
                }
                cx.notify();
            })
            .ok();

            // Phase 2: load commits (bounded) + first diff.
            let path_bg2 = path.clone();
            let Ok(result) = this.update(cx, |_this, cx| {
                cx.background_spawn(async move {
                    let commits = crate::git::file_history(&path_bg2, HISTORY_PAGE);
                    let diff = commits
                        .first()
                        .and_then(|c| crate::git::show_commit_diff(&path_bg2, &c.hash))
                        .unwrap_or_else(|| "No diff available for this file.".to_string());
                    let (diff, notice) = crate::git::cap_diff(&diff);
                    let mut parsed = diff_view::parse_unified_diff(&diff);
                    if let Some(notice) = notice {
                        parsed.0.insert(0, DiffRow::Hunk { header: notice });
                    } else if parsed.0.is_empty() && diff.contains("Binary files") {
                        parsed.0.insert(
                            0,
                            DiffRow::Hunk {
                                header: "Binary file: no text diff.".to_string(),
                            },
                        );
                    }
                    (commits, parsed)
                })
            }) else {
                return;
            };

            let (commits, (rows, additions, deletions)) = result.await;

            this.update(cx, |this, cx| {
                {
                    let Some(state) = this.version_history.as_mut() else {
                        return;
                    };
                    if state.path != path {
                        return;
                    }
                    let scanned = commits.len();
                    state.scanned_commits = scanned;
                    state.total_commits = state.total_commits.or(Some(scanned));
                    state.progress_label = if state.is_repo == Some(false) {
                        "Not a git repository".to_string()
                    } else if commits.is_empty() {
                        "No commits for this file yet".to_string()
                    } else {
                        match state.total_commits {
                            Some(total) => format!("Scanned {scanned}/{total} commits"),
                            None => format!("Scanned {scanned} commits"),
                        }
                    };
                    state.selected = if commits.is_empty() { None } else { Some(0) };
                    state.commits = commits;
                    state.rows = rows;
                    if state.commits.is_empty() {
                        // Explain the empty pane (non-git vault vs
                        // untracked/uncommitted file) instead of a
                        // bare "no diff" notice.
                        state.display = vec![DiffDisplayRow::Notice {
                            text: if state.is_repo == Some(false) {
                                "This vault is not a git repository, so there is no \
                                 version history. Initialise one from the Git panel \
                                 (source-control icon) to start tracking versions."
                                    .to_string()
                            } else {
                                "No commits touch this file yet — it is untracked or \
                                 its changes have not been committed. Commit it \
                                 from the Git panel and its history will appear here."
                                    .to_string()
                            },
                            tone: DiffNoticeTone::Info,
                        }];
                    }
                    state.additions = additions;
                    state.deletions = deletions;
                    state.loading = false;
                }
                if !this
                    .version_history
                    .as_ref()
                    .is_some_and(|state| state.commits.is_empty())
                {
                    this.refresh_diff_display();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Page in the next `HISTORY_PAGE` older commits. Background
    /// load; appends deduped by hash (a commit landing between
    /// pages shifts the window by one).
    fn load_more_history_commits(&mut self, cx: &mut Context<Self>) {
        let (path, skip) = {
            let Some(state) = self.version_history.as_mut() else {
                return;
            };
            if state.loading || state.loading_more {
                return;
            }
            if state
                .total_commits
                .is_some_and(|total| state.commits.len() >= total)
            {
                return;
            }
            state.loading_more = true;
            (state.path.clone(), state.commits.len())
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let path_bg = path.clone();
            let page = cx
                .background_spawn(async move {
                    crate::git::file_history_page(&path_bg, skip, HISTORY_PAGE)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(state) = this.version_history.as_mut()
                    && state.path == path
                {
                    state.loading_more = false;
                    let known: std::collections::HashSet<&str> =
                        state.commits.iter().map(|c| c.hash.as_str()).collect();
                    let fresh: Vec<_> = page
                        .into_iter()
                        .filter(|c| !known.contains(c.hash.as_str()))
                        .collect();
                    let exhausted = fresh.is_empty();
                    state.commits.extend(fresh);
                    state.scanned_commits = state.commits.len();
                    if exhausted {
                        state.total_commits = Some(state.commits.len());
                    }
                    state.progress_label = match state.total_commits {
                        Some(total) => {
                            format!("Scanned {}/{total} commits", state.commits.len())
                        }
                        None => format!("Scanned {} commits", state.commits.len()),
                    };
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn close_version_history(&mut self, cx: &mut Context<Self>) {
        self.version_history = None;
        self.history_tab_active = false;
        self.pending_focus = self.tabs.active().copied();
        cx.notify();
    }

    fn select_version_history_commit(&mut self, index: usize, cx: &mut Context<Self>) {
        let (path, hash) = {
            let Some(state) = self.version_history.as_mut() else {
                return;
            };
            let Some(commit) = state.commits.get(index) else {
                return;
            };
            state.selected = Some(index);
            state.loading = true;
            state.rows.clear();
            state.additions = 0;
            state.deletions = 0;
            state.display = vec![DiffDisplayRow::Notice {
                text: "Loading diff…".to_string(),
                tone: DiffNoticeTone::Loading,
            }];
            (state.path.clone(), commit.hash.clone())
        };
        self.refresh_diff_display();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let path_bg = path.clone();
            let hash_bg = hash.clone();
            let result = cx
                .background_spawn(async move {
                    let diff = crate::git::show_commit_diff(&path_bg, &hash_bg)
                        .unwrap_or_else(|| "Could not load this diff from git.".to_string());
                    let (diff, notice) = crate::git::cap_diff(&diff);
                    let mut parsed = diff_view::parse_unified_diff(&diff);
                    if let Some(notice) = notice {
                        parsed.0.insert(0, DiffRow::Hunk { header: notice });
                    } else if parsed.0.is_empty() && diff.contains("Binary files") {
                        parsed.0.insert(
                            0,
                            DiffRow::Hunk {
                                header: "Binary file: no text diff.".to_string(),
                            },
                        );
                    }
                    parsed
                })
                .await;
            this.update(cx, |this, cx| {
                {
                    let Some(state) = this.version_history.as_mut() else {
                        return;
                    };
                    if state.path != path || state.selected != Some(index) {
                        return;
                    }
                    state.rows = result.0;
                    state.additions = result.1;
                    state.deletions = result.2;
                    state.loading = false;
                }
                this.refresh_diff_display();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_version_history_mode(&mut self, mode: DiffViewMode, cx: &mut Context<Self>) {
        let changed = {
            let Some(state) = self.version_history.as_mut() else {
                return;
            };
            if state.mode == mode {
                false
            } else {
                state.mode = mode;
                true
            }
        };
        if changed {
            self.settings.diff_view_mode = match mode {
                DiffViewMode::Unified => "unified".into(),
                DiffViewMode::Split => "split".into(),
            };
            self.persist_state(cx);
            self.refresh_diff_display();
            cx.notify();
        }
    }

    fn toggle_version_history_commits(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.version_history.as_mut() {
            state.show_commits = !state.show_commits;
            self.settings.diff_show_commits = state.show_commits;
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// The history pane's selected commit, for the Git panel's
    /// restore confirmation: `(note, path, hash, short, title)`.
    pub(crate) fn version_history_selection(
        &self,
    ) -> Option<(usize, PathBuf, String, String, String)> {
        let state = self.version_history.as_ref()?;
        let commit = state.commits.get(state.selected?)?;
        Some((
            state._note,
            state.path.clone(),
            commit.hash.clone(),
            commit.short_hash.clone(),
            state.title.clone(),
        ))
    }

    /// Restore a note's content from a git commit, with the same
    /// safety as snapshot restore: the current text (dirty buffer
    /// included) is snapshotted first — if that fails, nothing is
    /// restored — and the restored text lands through the normal
    /// edit path as unsaved changes, never written straight to disk
    /// behind the editor's back. The caller confirms first.
    pub(crate) fn restore_history_version(
        &mut self,
        note: usize,
        path: &Path,
        hash: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.note_path(note).as_deref() != Some(path) {
            return Err(
                "This note changed while history was open; nothing was restored.".to_string(),
            );
        }
        let content = crate::git::show_commit_file(path, hash).ok_or_else(|| {
            "Could not read that version from git (the file may not exist in              that commit)."
                .to_string()
        })?;
        self.commit(note, cx);
        self.ensure_loaded(note);
        let current = self.notes[note].full_source();
        if current == content {
            return Err("That version is identical to the current note; nothing changed.".into());
        }
        self.take_snapshot_for(
            path,
            &current,
            crate::recovery::SnapshotKind::PreRestore,
            true,
        )
        .map_err(|error| {
            format!(
                "Could not snapshot the current version first, so nothing was restored: {error}"
            )
        })?;
        let (frontmatter, body) = frontmatter::split(&content);
        self.notes[note].frontmatter = frontmatter;
        self.notes[note].source = body;
        self.drop_open(note, cx);
        self.ensure_open(note, cx);
        self.tabs.open(note);
        self.pending_focus = Some(note);
        self.version_history = None;
        self.history_tab_active = false;
        self.on_note_edited(note, cx);
        Ok(())
    }

    /// The explorer's visible rows, in the order it paints them. Folders and
    /// notes are rendered recursively so nested vaults are fully visible.
    /// The explorer's flattened rows. Unfiltered rows are memoized:
    /// rebuilding them is quadratic in vault size (every folder
    /// rescans every note/attachment, sorts allocate a lowercase
    /// String per comparison) and painting asked twice per frame
    /// (once for the count, once inside the virtual-list closure).
    /// The fingerprint is linear in name bytes with no allocation.
    fn tree_rows(&self) -> std::rc::Rc<Vec<TreeEntry>> {
        let needle = self.filter.to_lowercase();
        let filtered = !needle.is_empty();
        if filtered {
            let mut rows = Vec::new();
            self.push_folder_rows(None, 0, &needle, true, &mut rows);
            return std::rc::Rc::new(rows);
        }
        let key = TreeCacheKey {
            sort_alpha: self.sort_alpha,
            expanded: {
                let (mut sum, mut xor) = (0u64, 0u64);
                for folder in &self.expanded {
                    let hashed = fingerprint_usize(0xcbf2_9ce4_8422_2325, *folder);
                    sum = sum.wrapping_add(hashed);
                    xor ^= hashed;
                }
                (self.expanded.len(), sum, xor)
            },
            fingerprint: self.tree_fingerprint(),
        };
        if let Some((cached_key, rows)) = self.tree_cache.borrow().as_ref()
            && *cached_key == key
        {
            return rows.clone();
        }
        let mut rows = Vec::new();
        self.push_folder_rows(None, 0, &needle, false, &mut rows);
        let rows = std::rc::Rc::new(rows);
        *self.tree_cache.borrow_mut() = Some((key, rows.clone()));
        rows
    }

    /// Names + structure the explorer rows are built from, hashed.
    fn tree_fingerprint(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        hash = fingerprint_usize(hash, self.notes.len());
        for note in &self.notes {
            hash = fingerprint_bytes(hash, note.title.as_bytes());
            hash = fingerprint_usize(hash, note.folder.unwrap_or(usize::MAX));
        }
        hash = fingerprint_usize(hash, self.folders.len());
        for folder in &self.folders {
            hash = fingerprint_bytes(hash, folder.name.as_bytes());
            hash = fingerprint_usize(hash, folder.parent.unwrap_or(usize::MAX));
        }
        hash = fingerprint_usize(hash, self.attachments.len());
        for attachment in &self.attachments {
            hash = fingerprint_bytes(hash, attachment.name.as_bytes());
            hash = fingerprint_usize(hash, attachment.folder.unwrap_or(usize::MAX));
        }
        hash
    }

    fn push_folder_rows(
        &self,
        parent: Option<usize>,
        depth: usize,
        needle: &str,
        filtered: bool,
        rows: &mut Vec<TreeEntry>,
    ) {
        let mut folder_ids: Vec<usize> = self
            .folders
            .iter()
            .enumerate()
            .filter(|(_, f)| f.parent == parent)
            .map(|(i, _)| i)
            .collect();
        folder_ids.sort_by(|a, b| {
            if self.sort_alpha {
                self.folders[*a]
                    .name
                    .to_lowercase()
                    .cmp(&self.folders[*b].name.to_lowercase())
            } else {
                self.folders[*a].name.cmp(&self.folders[*b].name)
            }
        });

        for folder in folder_ids {
            let has_visible_notes = self.notes.iter().any(|note| {
                note.folder == Some(folder) && (!filtered || self.matches(note, needle))
            }) || self.attachments.iter().any(|attachment| {
                attachment.folder == Some(folder)
                    && (!filtered || attachment.name.to_lowercase().contains(needle))
            });
            let has_child_folders = self.folders.iter().any(|f| f.parent == Some(folder));
            let has_any_descendant = has_child_folders || self.folder_has_descendants(folder);
            if filtered
                && !has_visible_notes
                && !self.folder_has_matching_descendant(folder, needle)
            {
                continue;
            }
            if !filtered && !has_any_descendant && !has_visible_notes {
                continue;
            }

            let open = filtered || self.expanded.contains(&folder);
            rows.push(TreeEntry {
                row: Row::branch(depth, open),
                kind: TreeKind::Folder(folder),
                label: self.folders[folder].name.clone(),
            });
            if open {
                self.push_folder_rows(Some(folder), depth + 1, needle, filtered, rows);
            }
        }

        let mut root_notes: Vec<usize> = self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| note.folder == parent && (!filtered || self.matches(note, needle)))
            .map(|(i, _)| i)
            .collect();
        root_notes.sort_by(|a, b| {
            if self.sort_alpha {
                self.notes[*a]
                    .title
                    .to_lowercase()
                    .cmp(&self.notes[*b].title.to_lowercase())
            } else {
                self.notes[*a].title.cmp(&self.notes[*b].title)
            }
        });
        rows.extend(root_notes.into_iter().map(|note| TreeEntry {
            row: Row::leaf(depth),
            kind: TreeKind::Note(note),
            label: self.notes[note].title.clone(),
        }));

        // Attachments after the notes in the same folder, by name. The
        // explorer filter matches their file names; search/index stay
        // notes-only.
        let mut folder_attachments: Vec<usize> = self
            .attachments
            .iter()
            .enumerate()
            .filter(|(_, attachment)| {
                attachment.folder == parent
                    && (!filtered || attachment.name.to_lowercase().contains(needle))
            })
            .map(|(i, _)| i)
            .collect();
        folder_attachments.sort_by(|a, b| {
            if self.sort_alpha {
                self.attachments[*a]
                    .name
                    .to_lowercase()
                    .cmp(&self.attachments[*b].name.to_lowercase())
            } else {
                self.attachments[*a].name.cmp(&self.attachments[*b].name)
            }
        });
        rows.extend(folder_attachments.into_iter().map(|index| TreeEntry {
            row: Row::leaf(depth),
            kind: TreeKind::Attachment(index),
            label: self.attachments[index].name.clone(),
        }));
    }

    fn folder_has_descendants(&self, folder: usize) -> bool {
        if self.notes.iter().any(|n| n.folder == Some(folder))
            || self.attachments.iter().any(|a| a.folder == Some(folder))
        {
            return true;
        }
        self.folders
            .iter()
            .enumerate()
            .any(|(i, f)| f.parent == Some(folder) && self.folder_has_descendants(i))
    }

    fn folder_has_matching_descendant(&self, folder: usize, needle: &str) -> bool {
        if self
            .notes
            .iter()
            .any(|n| n.folder == Some(folder) && self.matches(n, needle))
            || self
                .attachments
                .iter()
                .any(|a| a.folder == Some(folder) && a.name.to_lowercase().contains(needle))
        {
            return true;
        }
        self.folders.iter().enumerate().any(|(i, f)| {
            f.parent == Some(folder) && self.folder_has_matching_descendant(i, needle)
        })
    }

    /// An arrow key in the explorer. [`tree::step`] says what it meant; opening
    /// a folder is the app's, because the open set is the app's.
    fn tree_step(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let rows = self.tree_rows();
        let shape: Vec<Row> = rows.iter().map(|entry| entry.row).collect();
        if shape.is_empty() {
            return;
        }
        self.tree_cursor = self.tree_cursor.min(shape.len() - 1);
        match tree::step(&shape, self.tree_cursor, direction) {
            Some(tree::Move::To(index)) => self.tree_cursor = index,
            Some(tree::Move::Expand(index)) => {
                if let TreeKind::Folder(folder) = rows[index].kind {
                    self.expanded.insert(folder);
                    self.persist_state(cx);
                }
            }
            Some(tree::Move::Collapse(index)) => {
                if let TreeKind::Folder(folder) = rows[index].kind {
                    self.expanded.remove(&folder);
                    self.persist_state(cx);
                }
            }
            None => {}
        }
        cx.notify();
    }

    /// A click on a row: a folder opens or closes, a note is shown. Both move
    /// the keyboard cursor so the two ways of getting around agree.
    fn tree_click(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.tree_rows();
        let Some(entry) = rows.get(index) else {
            return;
        };
        self.tree_cursor = index;
        match entry.kind {
            TreeKind::Folder(folder) => self.toggle_folder(folder, cx),
            TreeKind::Note(note) => self.show(note, cx),
            TreeKind::Attachment(index) => self.open_attachment(index, cx),
        }
        window.focus(&self.tree_focus, cx);
        cx.notify();
    }

    fn jump_to(&mut self, block: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.tabs.active().copied() else {
            return;
        };
        let Some(open) = self.open.get(&note) else {
            return;
        };
        open.editor.update(cx, |editor, cx| {
            editor.select_to_top(Selection::at(Cursor::new(block, Part::Body, 0)), cx);
        });
        let handle = open.editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    fn focus_search(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.left_open = true;
        self.left_view = LeftView::Search;
        self.focus_search_next = true;
        self.persist_state(cx);
        cx.notify();
    }

    /// Switch the left panel to one of its views, opening it if it was shut.
    pub(crate) fn show_in_left(&mut self, view: LeftView, cx: &mut Context<Self>) {
        self.left_open = true;
        self.left_view = view;
        self.persist_state(cx);
        cx.notify();
    }

    /// Switch the right panel to one of its views, opening it if it was shut.
    fn show_in_right(&mut self, tab: RightTab, cx: &mut Context<Self>) {
        self.right_open = true;
        self.right_tab = tab;
        self.persist_state(cx);
        cx.notify();
    }

    // ---- wikilinks -------------------------------------------------------

    /// Every note a wikilink can name, in explorer order: title, the
    /// vault-relative path that disambiguates a shared title, and the
    /// frontmatter aliases the index parsed.
    pub(crate) fn wikilink_candidates(&self) -> Vec<crate::wikilinks::Candidate> {
        self.notes
            .iter()
            .map(|note| {
                let relative = note.path.as_deref().and_then(|path| {
                    let vault = self.vault_path.as_deref()?;
                    let relative = path.strip_prefix(vault).ok()?;
                    let relative = relative.with_extension("");
                    Some(
                        relative
                            .components()
                            .filter_map(|component| component.as_os_str().to_str())
                            .collect::<Vec<_>>()
                            .join("/"),
                    )
                });
                let aliases = note
                    .path
                    .as_deref()
                    .and_then(|path| self.index.get(path))
                    .map(|entry| entry.aliases.clone())
                    .unwrap_or_default();
                crate::wikilinks::Candidate {
                    title: note.title.clone(),
                    relative,
                    aliases,
                }
            })
            .collect()
    }

    // ---- tasks (see `tasks.rs`) -------------------------------------------

    pub(crate) fn task_notice(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.show_notice(message, cx);
    }

    pub(crate) fn ensure_task_note_open(&mut self, note: usize, cx: &mut Context<Self>) {
        self.ensure_open(note, cx);
    }

    /// Replace a note's body through its editor document: one undo
    /// step, dirty/autosave/index exactly as a typed edit. `false`
    /// when the note or its document is gone.
    pub(crate) fn apply_task_source(
        &mut self,
        note: usize,
        new_source: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.ensure_open(note, cx);
        let Some(open) = self.open.get(&note) else {
            return false;
        };
        let document = open.document.clone();
        let (revision, current) = {
            let document = document.read(cx);
            (document.revision(), document.source())
        };
        let Some(edit) = editor::SourceEdit::between(&current, new_source) else {
            return true;
        };
        document
            .update(cx, |document, cx| document.apply(revision, &[edit], cx))
            .is_ok()
    }

    /// Open the note a task lives in (by path, else untitled title).
    pub(crate) fn open_task_note(
        &mut self,
        path: Option<&Path>,
        title: &str,
        cx: &mut Context<Self>,
    ) {
        let found = match path {
            Some(path) => self.note_index_for_path(path),
            None => self
                .notes
                .iter()
                .position(|note| note.path.is_none() && note.title == title),
        };
        match found {
            Some(note) => self.show(note, cx),
            None => self.show_notice("That task's note is no longer in the vault", cx),
        }
    }

    /// The active note and the 0-based body line the caret is on.
    pub(crate) fn active_cursor_line(&self, cx: &App) -> Option<(usize, usize)> {
        let note = self.active_note()?;
        let open = self.open.get(&note)?;
        let selection = open.editor.read(cx).selection();
        let offset = match open.editor.read(cx).mode() {
            Mode::Source => selection.head.offset,
            Mode::Blocks => {
                let marks = <App as markdown::AppExt>::marks(cx);
                let (_source, offsets) = markdown::serialize_at_many(
                    open.document.read(cx).doc(),
                    &[selection.head],
                    &marks,
                );
                offsets.first().copied().flatten()?
            }
        };
        let source = self.notes.get(note)?.source.clone();
        // The offset comes from the editor's serialization; clamp it to
        // a char boundary so slicing can never panic on multi-byte text.
        let mut offset = offset.min(source.len());
        while offset > 0 && !source.is_char_boundary(offset) {
            offset -= 1;
        }
        Some((note, source[..offset].matches('\n').count()))
    }

    /// A clicked wikilink: open the note it names (creating it when it does
    /// not exist yet, as Obsidian does), then jump to its heading or block.
    pub(crate) fn open_wikilink(
        &mut self,
        target: &markdown::Wikilink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note = target.note();
        if crate::excalidraw::is_drawing_name(note) {
            // `[[Sketch.excalidraw]]`: the note behind it, opened as
            // a drawing. Resolve by title (Sketch.excalidraw) first,
            // then by vault file name.
            let candidates = self.wikilink_candidates();
            if let Some(found) = crate::wikilinks::resolve(note, &candidates) {
                self.show(found, cx);
            } else if let Some(path) = self
                .notes
                .iter()
                .filter_map(|entry| entry.path.clone())
                .find(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            name.eq_ignore_ascii_case(&format!("{note}.md"))
                                || name.eq_ignore_ascii_case(note)
                        })
                })
            {
                self.open_drawing_path(path, cx);
            } else {
                self.show_notice(format!("No drawing in the vault matches [[{note}]]"), cx);
            }
            return;
        }
        if crate::wikilinks::is_attachment(note) {
            self.open_wikilink_attachment(note, cx);
            return;
        }
        if note.is_empty() {
            // `[[#heading]]` names this note.
            if let Some(active) = self.tabs.active().copied() {
                self.jump_to_fragment(active, target, window, cx);
            }
            return;
        }
        let candidates = self.wikilink_candidates();
        match crate::wikilinks::resolve(note, &candidates) {
            Some(found) => {
                self.show(found, cx);
                self.jump_to_fragment(found, target, window, cx);
            }
            None => self.create_note_for_wikilink(note, cx),
        }
    }

    /// An attachment wikilink or embed header (`[[pic.png]]`,
    /// `![[report.pdf]]`): an image opens in the in-app preview, anything
    /// else in its own app, and a name no vault file answers to is a
    /// notice, not silence.
    fn open_wikilink_attachment(&mut self, note: &str, cx: &mut Context<Self>) {
        let base = self
            .tabs
            .active()
            .copied()
            .and_then(|active| self.note_dir(active));
        match crate::embeds::find_attachment(self, note, base.as_deref()) {
            Some(path)
                if crate::attachments::classify(&path) == crate::attachments::Kind::Image =>
            {
                self.history_tab_active = false;
                self.attachment_preview = Some(path);
                cx.notify();
            }
            Some(path) => self.open_path_in_default_app(&path, cx),
            None => self.show_notice(format!("No file in the vault matches [[{note}]]"), cx),
        }
    }

    /// Create the note an unresolved wikilink names and open it. A
    /// destination with folders creates them; one that would leave the
    /// vault is refused with a notice rather than written.
    fn create_note_for_wikilink(&mut self, note: &str, cx: &mut Context<Self>) {
        let title = note
            .trim()
            .trim_end_matches(".md")
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let Some(vault) = self.vault_path.clone() else {
            // No vault: the note lives in memory, like `add_note`'s.
            let id = self.notes.len();
            self.notes.push(Note {
                title: title.clone(),
                source: format!("# {title}\n\n"),
                frontmatter: None,
                folder: None,
                path: None,
            });
            self.show(id, cx);
            return;
        };
        let Some(path) = crate::wikilinks::create_path(&vault, note) else {
            self.show_notice(format!("[[{note}]] does not name a note in this vault"), cx);
            return;
        };
        if let Some(existing) = self.note_index_for_path(&path) {
            self.show(existing, cx);
            return;
        }
        let exists = path.is_file();
        if !exists {
            if let Some(parent) = path.parent()
                && let Err(error) = std::fs::create_dir_all(parent)
            {
                self.show_notice(format!("Could not create [[{note}]]: {error}"), cx);
                return;
            }
            let source = format!("# {title}\n\n");
            let hash = crate::watcher::content_hash(source.as_bytes());
            self.own_writes.record_write(&path, hash);
            if let Err(error) = crate::save::atomic_write(&path, &source) {
                self.show_notice(format!("Could not create [[{note}]]: {error}"), cx);
                return;
            }
            self.disk_hashes.insert(path.clone(), hash);
        }
        let folder = self.ensure_folder_for_path(&path);
        let id = self.notes.len();
        self.index_path_from_disk(&path);
        self.notes.push(Note {
            title,
            // An existing file the scan missed is read lazily by `ensure_open`.
            source: if exists {
                String::new()
            } else {
                let stem = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or_default();
                format!("# {stem}\n\n")
            },
            folder,
            path: Some(path),
            frontmatter: None,
        });
        self.refresh_git_status(cx);
        self.show(id, cx);
    }

    /// Scroll `note` (already shown) to the heading or `^block` a wikilink
    /// names. A fragment that names nothing there is a notice, not silence.
    fn jump_to_fragment(
        &mut self,
        note: usize,
        target: &markdown::Wikilink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(heading) = target.heading() {
            let found = self
                .outline(note, cx)
                .into_iter()
                .find_map(|(block, _, text)| {
                    (text.eq_ignore_ascii_case(heading)
                        || markdown::doc::slug(&text) == markdown::doc::slug(heading))
                    .then_some(block)
                });
            match found {
                Some(block) => self.jump_to(block, window, cx),
                None => self.show_notice(
                    format!("No heading \"{heading}\" in {}", self.note_title(note)),
                    cx,
                ),
            }
        } else if let Some(id) = target.block_id() {
            let found = self
                .open
                .get(&note)
                .and_then(|open| open.document.read(cx).doc().block_index_for_id(id));
            match found {
                Some(block) => self.jump_to(block, window, cx),
                None => {
                    self.show_notice(format!("No block ^{id} in {}", self.note_title(note)), cx)
                }
            }
        }
    }

    /// Open today's daily note, creating it first if it does not
    /// exist (template-aware; see `open_period_note_inner`). With no
    /// folder configured this keeps the classic rule: the vault's
    /// `Daily/` folder when it has one, otherwise the vault root.
    fn find_note(&self, title: &str) -> Option<usize> {
        self.notes.iter().position(|note| note.title == title)
    }

    fn open_daily_note(&mut self, cx: &mut Context<Self>) {
        self.open_daily_for_date(chrono::Local::now().date_naive(), cx);
    }

    // ---- templates, periodic notes, calendar -----------------------------
    //
    // Configuration lives on the app and persists per vault through
    // `persist_state` (templates folder + periodic config in
    // `.mindvault/state.json`); every settings edit writes through
    // immediately. The pure halves are `templates.rs` / `periodic.rs`
    // / `calendar_view.rs`.

    pub(crate) fn templates_field(&self) -> Entity<TextField> {
        self.templates_field.clone()
    }

    /// The templates folder as the picker/settings name it.
    pub(crate) fn templates_folder_display(&self) -> String {
        let folder = self.templates_folder.trim();
        if folder.is_empty() {
            crate::templates::DEFAULT_FOLDER.to_string()
        } else {
            folder.to_string()
        }
    }

    pub(crate) fn template_list(&self) -> Vec<crate::templates::Template> {
        match &self.vault_path {
            Some(vault) => crate::templates::list_templates(vault, &self.templates_folder),
            None => Vec::new(),
        }
    }

    pub(crate) fn periodic_config(&self) -> &crate::periodic::PeriodicConfig {
        &self.periodic
    }

    pub(crate) fn periodic_field(
        &self,
        period: crate::periodic::Period,
        kind: crate::periodic::PeriodField,
    ) -> Entity<TextField> {
        self.periodic_fields
            .iter()
            .find(|(p, k, _)| *p == period && *k == kind)
            .map(|(_, _, field)| field.clone())
            .unwrap_or_else(|| self.templates_field.clone())
    }

    pub(crate) fn toggle_period_enabled(
        &mut self,
        period: crate::periodic::Period,
        cx: &mut Context<Self>,
    ) {
        let config = self.periodic.get_mut(period);
        config.enabled = !config.enabled;
        self.persist_state(cx);
        cx.notify();
    }

    /// Push the periodic config into its settings text fields (vault
    /// restore). The config is set first, so the field-change echo
    /// compares equal and does not persist mid-restore.
    fn sync_periodic_fields(&self, cx: &mut Context<Self>) {
        let fields: Vec<(Entity<TextField>, String)> = self
            .periodic_fields
            .iter()
            .map(|(period, kind, field)| {
                (
                    field.clone(),
                    self.periodic.get(*period).field(*kind).to_string(),
                )
            })
            .collect();
        for (field, value) in fields {
            field.update(cx, |field, cx| field.set_content(value, cx));
        }
    }

    pub(crate) fn open_template_picker(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault before using templates", cx);
            return;
        }
        self.template_picker_open = true;
        cx.notify();
    }

    pub(crate) fn close_template_picker(&mut self, cx: &mut Context<Self>) {
        if self.template_picker_open {
            self.template_picker_open = false;
            cx.notify();
        }
    }

    pub(crate) fn open_templates_settings(&mut self, cx: &mut Context<Self>) {
        self.template_picker_open = false;
        self.settings.open = true;
        self.settings.tab = crate::settings::SettingsTab::Templates;
        self.rebuild_period_template_comboboxes(cx);
        cx.notify();
    }

    pub(crate) fn template_prompt(&self) -> Option<&crate::templater::PendingTemplate> {
        self.template_prompt.as_ref()
    }

    pub(crate) fn templater_allow_execution(&self) -> bool {
        self.templater_allow_execution
    }

    /// Toggle whether dynamic templates in this vault may run shell
    /// commands (`tp.system.command`). Written through to the vault
    /// config immediately, like every other setting.
    pub(crate) fn toggle_templater_execution(&mut self, cx: &mut Context<Self>) {
        self.templater_allow_execution = !self.templater_allow_execution;
        self.persist_state(cx);
        cx.notify();
    }

    /// Insert a template into the active note at the caret (replacing
    /// the selection), expanding core `{{…}}` variables and dynamic
    /// `<% tp.* %>` blocks (prompting when the template asks). The
    /// splice happens on the markdown source — the caret's source
    /// offset comes from the serializer, so it is exact through
    /// marks — and the document is reloaded with the result, which
    /// resets that tab's undo history (the same trade external-change
    /// reloads make). The note is marked dirty, so autosave / the
    /// unsaved guard treat it as the edit it is. `{{cursor}}` /
    /// `tp.file.cursor()` decides where the caret lands.
    pub(crate) fn insert_template(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.template_picker_open = false;
        let Some(note) = self.tabs.active().copied() else {
            self.show_notice("Open a note before inserting a template", cx);
            return;
        };
        let contents = match std::fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(error) => {
                self.show_notice(format!("Could not read template: {error}"), cx);
                return;
            }
        };
        let Some(open) = self.open.get(&note) else {
            self.show_notice("Open a note before inserting a template", cx);
            return;
        };
        let document = open.document.clone();
        let editor = open.editor.clone();
        let mode = editor.read(cx).mode();
        let selection = editor.read(cx).selection();
        let (source, start, end) = match mode {
            Mode::Source => (
                document.read(cx).source(),
                selection.anchor.offset,
                selection.head.offset,
            ),
            Mode::Blocks => {
                let marks = <App as markdown::AppExt>::marks(cx);
                let (source, offsets) = markdown::serialize_at_many(
                    document.read(cx).doc(),
                    &[selection.anchor, selection.head],
                    &marks,
                );
                let end_of_source = source.len();
                (
                    source,
                    offsets.first().copied().flatten().unwrap_or(end_of_source),
                    offsets.get(1).copied().flatten().unwrap_or(end_of_source),
                )
            }
        };
        let (low, high) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let selected = source
            .get(low.min(source.len())..high.min(source.len()))
            .unwrap_or_default()
            .to_string();
        let title = self.note_title(note);
        let now = chrono::Local::now().naive_local();
        let context = self.note_template_context(note, &title, now, &selected);
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("template")
            .to_string();
        self.begin_template(
            contents,
            context,
            crate::templater::TemplateAction::Insert {
                note,
                source,
                start,
                end,
                name: name.clone(),
            },
            name,
            cx,
        );
    }

    /// Create a new note from a template and open it. The note is
    /// named after the template (uniquified); `{{title}}` /
    /// `tp.file.title` expand to that name. With a vault the file is
    /// written immediately, like wikilink/daily-note creation;
    /// without one it is an in-memory note, like `add_note`. A
    /// template that prompts asks before anything is created, so
    /// abandoning the dialog creates nothing.
    pub(crate) fn create_note_from_template(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.template_picker_open = false;
        let contents = match std::fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(error) => {
                self.show_notice(format!("Could not read template: {error}"), cx);
                return;
            }
        };
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| !stem.is_empty())
            .unwrap_or("Untitled")
            .to_string();
        let now = chrono::Local::now().naive_local();
        let (note_path, title) = match self.vault_path.clone() {
            Some(vault) => {
                let note_path = self.unique_note_path(&vault, &stem);
                let title = note_path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or(&stem)
                    .to_string();
                (Some(note_path), title)
            }
            None => {
                let mut title = stem.clone();
                let mut n = 2;
                while self.notes.iter().any(|note| note.title == title) {
                    title = format!("{stem} {n}");
                    n += 1;
                }
                (None, title)
            }
        };
        let relative = match (&self.vault_path, &note_path) {
            (Some(vault), Some(path)) => {
                crate::vault_config::relativize(vault, path).replace('\\', "/")
            }
            _ => format!("{title}.md"),
        };
        let context = self.new_note_template_context(&title, &relative, &contents, now);
        self.begin_template(
            contents,
            context,
            crate::templater::TemplateAction::Create {
                path: note_path,
                title,
            },
            stem,
            cx,
        );
    }

    /// `tp.*` context for inserting into an existing note: its
    /// title/path/frontmatter/tags/content, file times from disk.
    fn note_template_context(
        &self,
        note: usize,
        title: &str,
        now: chrono::NaiveDateTime,
        selection: &str,
    ) -> crate::templater::TemplateContext {
        let current = self.notes.get(note);
        let path = current.and_then(|note| note.path.clone());
        let relative_path = match (&self.vault_path, &path) {
            (Some(vault), Some(path)) => {
                crate::vault_config::relativize(vault, path).replace('\\', "/")
            }
            _ => format!("{title}.md"),
        };
        let metadata = path
            .as_deref()
            .and_then(|path| std::fs::metadata(path).ok());
        let file_time = |time: Option<std::time::SystemTime>| {
            time.map(|time| chrono::DateTime::<chrono::Local>::from(time).naive_local())
        };
        let frontmatter = current
            .map(|note| template_frontmatter(note.frontmatter.as_deref()))
            .unwrap_or_default();
        let mut tags: Vec<String> = Vec::new();
        if let Some(current) = current {
            for property in crate::properties::parse(current.frontmatter.as_deref()) {
                if let crate::properties::PropValue::Tags(items) = property.value {
                    for tag in items {
                        if !tags.iter().any(|known| known.eq_ignore_ascii_case(&tag)) {
                            tags.push(tag);
                        }
                    }
                }
            }
            let lines: Vec<&str> = current.source.lines().collect();
            for tag in crate::vault_index::extract_tags(&lines) {
                if !tags.iter().any(|known| known.eq_ignore_ascii_case(&tag)) {
                    tags.push(tag);
                }
            }
        }
        crate::templater::TemplateContext {
            title: title.to_string(),
            relative_path,
            now,
            creation: file_time(metadata.as_ref().and_then(|meta| meta.created().ok())),
            modified: file_time(metadata.as_ref().and_then(|meta| meta.modified().ok())),
            frontmatter,
            tags,
            content: current.map(|note| note.full_source()).unwrap_or_default(),
            selection: selection.to_string(),
            allow_system_commands: self.templater_allow_execution,
        }
    }

    /// `tp.*` context for a note being created from a template. The
    /// note has no file yet, so creation/modification are `now`,
    /// content is empty, and `tp.frontmatter` reads the template's
    /// own frontmatter — the properties the new note will carry.
    fn new_note_template_context(
        &self,
        title: &str,
        relative_path: &str,
        contents: &str,
        now: chrono::NaiveDateTime,
    ) -> crate::templater::TemplateContext {
        let (block, _) = frontmatter::split(contents);
        let frontmatter = template_frontmatter(block.as_deref());
        let tags = crate::properties::parse(block.as_deref())
            .into_iter()
            .filter_map(|property| match property.value {
                crate::properties::PropValue::Tags(items) => Some(items),
                crate::properties::PropValue::Text(_)
                | crate::properties::PropValue::Number(_)
                | crate::properties::PropValue::Bool(_)
                | crate::properties::PropValue::Date(_)
                | crate::properties::PropValue::List(_)
                | crate::properties::PropValue::Empty
                | crate::properties::PropValue::Raw(_) => None,
            })
            .flatten()
            .collect();
        crate::templater::TemplateContext {
            title: title.to_string(),
            relative_path: relative_path.to_string(),
            now,
            creation: Some(now),
            modified: Some(now),
            frontmatter,
            tags,
            content: String::new(),
            selection: String::new(),
            allow_system_commands: self.templater_allow_execution,
        }
    }

    /// Expand a template for `action`, pausing on a prompt dialog
    /// when it asks a question. Templates without dynamic blocks
    /// take the plain core-variable path and never show a dialog.
    fn begin_template(
        &mut self,
        contents: String,
        context: crate::templater::TemplateContext,
        action: crate::templater::TemplateAction,
        template_name: String,
        cx: &mut Context<Self>,
    ) {
        if self.template_prompt.is_some() {
            self.template_failed(action, "another template is waiting for an answer", cx);
            return;
        }
        let title = context.title.clone();
        let now = context.now;
        if !crate::templater::Session::has_dynamic_blocks(&contents) {
            let expanded = crate::templates::expand(&contents, &title, now);
            self.finish_template(action, expanded, cx);
            return;
        }
        let mut session = crate::templater::Session::new(contents, context);
        match session.run() {
            Ok(crate::templater::Step::Done(expanded)) => {
                let expanded = expand_core_after(expanded, &title, now);
                self.finish_template(action, expanded, cx);
            }
            Ok(crate::templater::Step::Ask(question)) => {
                self.ask_template_question(
                    session,
                    action,
                    question,
                    template_name,
                    title,
                    now,
                    cx,
                );
            }
            Err(message) => self.template_failed(action, &message, cx),
        }
    }

    fn ask_template_question(
        &mut self,
        session: crate::templater::Session,
        action: crate::templater::TemplateAction,
        question: crate::templater::Question,
        template_name: String,
        title: String,
        now: chrono::NaiveDateTime,
        cx: &mut Context<Self>,
    ) {
        let field = make_template_prompt_field(&question, cx);
        // Filter-as-you-type for the suggester: the field changing
        // re-renders the option list.
        cx.subscribe(&field, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        self.template_prompt = Some(crate::templater::PendingTemplate {
            session,
            action,
            question,
            field,
            focus_next: true,
            template_name,
            title,
            now,
        });
        cx.notify();
    }

    /// Resume a paused template with an answer (`None` = cancelled
    /// prompt, which templates see as `null` unless they asked to
    /// throw on cancel).
    fn answer_template_question(
        &mut self,
        answer: Option<crate::templater::Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut pending) = self.template_prompt.take() else {
            return;
        };
        pending.session.answer(answer);
        match pending.session.run() {
            Ok(crate::templater::Step::Done(expanded)) => {
                let expanded = expand_core_after(expanded, &pending.title, pending.now);
                self.finish_template(pending.action, expanded, cx);
            }
            Ok(crate::templater::Step::Ask(question)) => {
                self.ask_template_question(
                    pending.session,
                    pending.action,
                    question,
                    pending.template_name,
                    pending.title,
                    pending.now,
                    cx,
                );
            }
            Err(message) => self.template_failed(pending.action, &message, cx),
        }
    }

    pub(crate) fn submit_template_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = &self.template_prompt else {
            return;
        };
        match &pending.question {
            crate::templater::Question::Prompt { .. } => {
                let answer = pending.field.read(cx).content().to_string();
                self.answer_template_question(Some(crate::templater::Value::Str(answer)), cx);
            }
            crate::templater::Question::Suggester { .. } => {
                // Enter in the filter field chooses the first match.
                if let Some((index, _)) = pending.filtered_options(cx).first().cloned() {
                    self.choose_template_option(index, cx);
                }
            }
        }
    }

    fn on_submit_template_prompt(
        &mut self,
        _: &SubmitTemplatePrompt,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.template_prompt.is_some() {
            self.submit_template_prompt(cx);
        }
    }

    pub(crate) fn choose_template_option(&mut self, index: usize, cx: &mut Context<Self>) {
        let value = match &self.template_prompt {
            Some(pending) => match &pending.question {
                crate::templater::Question::Suggester { values, .. } => values.get(index).cloned(),
                crate::templater::Question::Prompt { .. } => None,
            },
            None => None,
        };
        if let Some(value) = value {
            self.answer_template_question(Some(value), cx);
        }
    }

    /// The dialog's Cancel button: answer `null` and let the
    /// template decide what that means.
    pub(crate) fn cancel_template_prompt(&mut self, cx: &mut Context<Self>) {
        if self.template_prompt.is_some() {
            self.answer_template_question(None, cx);
        }
    }

    /// Esc / scrim / close button: abandon the whole template.
    /// Nothing is inserted or created — except a periodic note,
    /// which still opens as a plain note (the user asked for their
    /// daily note; only its template was abandoned).
    pub(crate) fn abort_template_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.template_prompt.take() else {
            return;
        };
        match pending.action {
            crate::templater::TemplateAction::Period { path, title } => {
                self.show_notice("Template cancelled; created a plain note", cx);
                self.open_or_create_note_at(&path, &title, None, cx);
            }
            crate::templater::TemplateAction::Insert { .. }
            | crate::templater::TemplateAction::Create { .. } => {
                self.show_notice("Template cancelled", cx);
                cx.notify();
            }
        }
    }

    /// A template error is a notice and no change — except a
    /// periodic note, which falls back to a plain heading so the
    /// daily note still opens.
    fn template_failed(
        &mut self,
        action: crate::templater::TemplateAction,
        message: &str,
        cx: &mut Context<Self>,
    ) {
        match action {
            crate::templater::TemplateAction::Period { path, title } => {
                self.show_notice(
                    format!("Template failed ({message}); created a plain note"),
                    cx,
                );
                self.open_or_create_note_at(&path, &title, None, cx);
            }
            crate::templater::TemplateAction::Insert { .. }
            | crate::templater::TemplateAction::Create { .. } => {
                self.show_notice(format!("Template failed: {message}"), cx);
                cx.notify();
            }
        }
    }

    /// Land an expanded template on its target.
    fn finish_template(
        &mut self,
        action: crate::templater::TemplateAction,
        expanded: crate::templates::Expanded,
        cx: &mut Context<Self>,
    ) {
        use crate::templater::TemplateAction;
        match action {
            TemplateAction::Insert {
                note,
                source,
                start,
                end,
                name,
            } => {
                let (new_source, caret) = crate::templates::splice(&source, start, end, &expanded);
                if let Some(current) = self.notes.get_mut(note) {
                    current.source = new_source.clone();
                }
                self.reload_open_document(note, &new_source, cx);
                self.place_caret(note, &new_source, caret, cx);
                self.on_note_edited(note, cx);
                self.pending_focus = Some(note);
                self.show_notice(format!("Inserted template {name}"), cx);
            }
            TemplateAction::Create { path, title } => match path {
                Some(path) => {
                    self.open_or_create_note_at(&path, &title, Some(expanded), cx);
                }
                None => {
                    let (frontmatter, body) = frontmatter::split(&expanded.text);
                    let caret = expanded
                        .cursor
                        .and_then(|offset| body_cursor_offset(&expanded.text, &body, offset));
                    let id = self.notes.len();
                    self.notes.push(Note {
                        title,
                        source: body.clone(),
                        frontmatter,
                        folder: None,
                        path: None,
                    });
                    self.show(id, cx);
                    if let Some(caret) = caret {
                        self.place_caret(id, &body, caret, cx);
                    }
                }
            },
            TemplateAction::Period { path, title } => {
                self.open_or_create_note_at(&path, &title, Some(expanded), cx);
            }
        }
    }

    /// Open (creating if needed) the `period` note for the period
    /// containing `date`. A disabled period says so instead of
    /// silently doing nothing — except through the daily-note paths
    /// (ribbon, calendar grid), which are core and always work.
    pub(crate) fn open_period_note(
        &mut self,
        period: crate::periodic::Period,
        date: chrono::NaiveDate,
        cx: &mut Context<Self>,
    ) {
        self.open_period_note_inner(period, date, false, cx);
    }

    pub(crate) fn open_period_note_current(
        &mut self,
        period: crate::periodic::Period,
        cx: &mut Context<Self>,
    ) {
        let today = chrono::Local::now().date_naive();
        self.open_period_note_inner(period, today, false, cx);
    }

    /// The calendar grid / ribbon daily-note path: always allowed.
    pub(crate) fn open_daily_for_date(&mut self, date: chrono::NaiveDate, cx: &mut Context<Self>) {
        self.open_period_note_inner(crate::periodic::Period::Daily, date, true, cx);
    }

    fn open_period_note_inner(
        &mut self,
        period: crate::periodic::Period,
        date: chrono::NaiveDate,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        use crate::periodic::Period;
        let config = self.periodic.get(period).clone();
        if !config.enabled && !force {
            self.show_notice(
                format!(
                    "{} notes are disabled in Settings → Templates",
                    period.label()
                ),
                cx,
            );
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice(
                format!("Open a vault before creating a {} note", period.noun()),
                cx,
            );
            return;
        };
        let candidates = self.period_note_candidates(&vault, period, &config, date);
        let Some(path) = candidates
            .iter()
            .find(|candidate| candidate.is_file())
            .cloned()
            .or_else(|| candidates.first().cloned())
        else {
            self.show_notice(
                format!(
                    "The {} note format/folder would leave the vault; check Settings → Templates",
                    period.noun()
                ),
                cx,
            );
            return;
        };
        let title = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default()
            .to_string();
        self.last_period = Some((period, crate::periodic::period_start(period, date)));
        if period == Period::Daily {
            self.calendar.year = chrono::Datelike::year(&date);
            self.calendar.month = chrono::Datelike::month(&date);
        }
        // Template content only matters when the note is created.
        // A dynamic template may prompt first; the note is created
        // when the dialog finishes (or as a plain note if the
        // template is abandoned or fails).
        if !path.is_file()
            && let Some((contents, name)) = self.period_template(period, &config, cx)
        {
            let when = date.and_time(chrono::Local::now().time());
            let relative = crate::vault_config::relativize(&vault, &path).replace('\\', "/");
            let context = self.new_note_template_context(&title, &relative, &contents, when);
            self.begin_template(
                contents,
                context,
                crate::templater::TemplateAction::Period { path, title },
                name,
                cx,
            );
            return;
        }
        self.open_or_create_note_at(&path, &title, None, cx);
    }

    /// Where a period note may live, most-preferred first. The
    /// configured path wins; for daily notes the legacy locations
    /// (`Daily/<date>.md`, `<date>.md` at the root) are also checked
    /// so notes created before periodic config existed — or by
    /// Obsidian — are opened rather than duplicated.
    fn period_note_candidates(
        &self,
        vault: &Path,
        period: crate::periodic::Period,
        config: &crate::periodic::PeriodConfig,
        date: chrono::NaiveDate,
    ) -> Vec<PathBuf> {
        use crate::periodic::Period;
        let mut candidates = Vec::new();
        if period == Period::Daily && config.folder.trim().is_empty() {
            // Legacy rule, unchanged from before periodic notes: the
            // Daily folder when the vault has one, else the root —
            // still honouring a custom filename format.
            let name = crate::periodic::note_name(period, config, date);
            if let Some(name) = name {
                let base = if vault.join("Daily").is_dir() {
                    vault.join("Daily")
                } else {
                    vault.to_path_buf()
                };
                let mut path = base;
                for part in name.split('/') {
                    path.push(part);
                }
                path.set_extension("md");
                candidates.push(path);
            }
        } else if let Some(path) = crate::periodic::note_path(vault, period, config, date) {
            candidates.push(path);
        }
        if period == Period::Daily {
            let title = daily_note_title(date);
            for legacy in [
                daily_note_path(vault, true, &title),
                daily_note_path(vault, false, &title),
            ] {
                if !candidates.contains(&legacy) {
                    candidates.push(legacy);
                }
            }
        }
        candidates
    }

    /// The configured template for a new period note as
    /// `(contents, display name)`, or `None` for a plain heading
    /// (no template configured). A configured template that cannot
    /// be found/read is a notice plus the plain heading, never a
    /// silent empty note.
    fn period_template(
        &mut self,
        period: crate::periodic::Period,
        config: &crate::periodic::PeriodConfig,
        cx: &mut Context<Self>,
    ) -> Option<(String, String)> {
        let template_name = config.template.trim();
        if template_name.is_empty() {
            return None;
        }
        let vault = self.vault_path.clone()?;
        let Some(template) =
            crate::templates::find_template(&vault, &self.templates_folder, template_name)
        else {
            self.show_notice(
                format!(
                    "{} template \u{201c}{template_name}\u{201d} not found in {}; created a plain note",
                    period.label(),
                    self.templates_folder_display()
                ),
                cx,
            );
            return None;
        };
        match std::fs::read_to_string(&template.path) {
            Ok(contents) => Some((contents, template.name)),
            Err(error) => {
                self.show_notice(
                    format!("Could not read {} template: {error}", period.noun()),
                    cx,
                );
                None
            }
        }
    }

    /// Open the note at `path`, creating it first (with `expanded`
    /// content, or a plain heading) when it does not exist. Shared by
    /// template creation and periodic notes; mirrors the wikilink /
    /// daily-note creation pattern (own-write recording, index,
    /// git status, lazy load for an existing file the scan missed).
    fn open_or_create_note_at(
        &mut self,
        path: &Path,
        title: &str,
        expanded: Option<crate::templates::Expanded>,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = self.note_index_for_path(path) {
            self.show(existing, cx);
            return;
        }
        let exists = path.is_file();
        let mut caret = None;
        let (frontmatter, body) = if exists {
            (None, String::new())
        } else {
            let expanded = expanded.unwrap_or_else(|| crate::templates::Expanded {
                text: format!("# {title}\n\n"),
                cursor: None,
            });
            if let Some(parent) = path.parent()
                && let Err(error) = std::fs::create_dir_all(parent)
            {
                self.show_notice(format!("Could not create {title}: {error}"), cx);
                return;
            }
            let hash = crate::watcher::content_hash(expanded.text.as_bytes());
            self.own_writes.record_write(path, hash);
            if let Err(error) = crate::save::atomic_write(path, &expanded.text) {
                self.show_notice(format!("Could not create {title}: {error}"), cx);
                return;
            }
            self.disk_hashes.insert(path.to_path_buf(), hash);
            let (frontmatter, body) = frontmatter::split(&expanded.text);
            caret = expanded
                .cursor
                .and_then(|offset| body_cursor_offset(&expanded.text, &body, offset));
            (frontmatter, body)
        };
        let folder = self.ensure_folder_for_path(path);
        let id = self.notes.len();
        self.index_path_from_disk(path);
        self.notes.push(Note {
            title: title.to_string(),
            source: body.clone(),
            frontmatter,
            folder,
            path: Some(path.to_path_buf()),
        });
        self.refresh_git_status(cx);
        self.show(id, cx);
        if let Some(caret) = caret {
            self.place_caret(id, &body, caret, cx);
            self.pending_focus = Some(id);
        }
    }

    /// Put `note`'s caret at byte `offset` into its body `source`.
    fn place_caret(&mut self, note: usize, source: &str, offset: usize, cx: &mut Context<Self>) {
        let Some(open) = self.open.get(&note) else {
            return;
        };
        let editor = open.editor.clone();
        let cursor = match editor.read(cx).mode() {
            Mode::Source => Cursor::new(0, Part::Code, offset.min(source.len())),
            Mode::Blocks => {
                let marks = <App as markdown::AppExt>::marks(cx);
                markdown::parse_at(source, offset.min(source.len()), &marks).1
            }
        };
        editor.update(cx, |editor, cx| editor.select(Selection::at(cursor), cx));
    }

    pub(crate) fn calendar_state(&self) -> &crate::calendar_view::CalendarState {
        &self.calendar
    }

    pub(crate) fn calendar_shift_month(&mut self, delta: i64, cx: &mut Context<Self>) {
        self.calendar.shift_months(delta);
        cx.notify();
    }

    pub(crate) fn calendar_go_today(&mut self, cx: &mut Context<Self>) {
        self.calendar = crate::calendar_view::CalendarState::today();
        cx.notify();
    }

    /// Whether a daily note exists for `date` (the calendar dot):
    /// any candidate location, in the explorer or on disk.
    pub(crate) fn daily_note_exists(&self, date: chrono::NaiveDate) -> bool {
        let Some(vault) = &self.vault_path else {
            return false;
        };
        let config = self.periodic.get(crate::periodic::Period::Daily);
        self.period_note_candidates(vault, crate::periodic::Period::Daily, config, date)
            .iter()
            .any(|path| path.is_file() || self.note_index_for_path(path).is_some())
    }

    /// Previous/next period note relative to the current one: the
    /// active note when its name parses as a default-format period
    /// note, else the last period note opened this session.
    pub(crate) fn period_nav(&mut self, delta: i64, cx: &mut Context<Self>) {
        let Some((period, date)) = self.current_period() else {
            self.show_notice(
                "Open a daily/weekly/monthly/quarterly/yearly note first, then step",
                cx,
            );
            return;
        };
        let Some(target) = crate::periodic::shift(period, date, delta) else {
            self.show_notice("That period is out of range", cx);
            return;
        };
        self.open_period_note_inner(period, target, true, cx);
    }

    fn current_period(&self) -> Option<(crate::periodic::Period, chrono::NaiveDate)> {
        if let Some(note) = self.tabs.active().copied()
            && let Some(found) = crate::periodic::detect_period(&self.note_title(note))
        {
            return Some(found);
        }
        self.last_period
    }

    /// Label for the calendar pane's previous/next row.
    pub(crate) fn current_period_label(&self) -> String {
        match self.current_period() {
            Some((period, date)) => {
                let config = self.periodic.get(period);
                let name = crate::periodic::note_name(period, config, date)
                    .unwrap_or_else(|| date.to_string());
                format!("{} · {name}", period.label())
            }
            None => "No period note open".to_string(),
        }
    }

    pub(crate) fn periodic_template_combobox(
        &self,
        period: crate::periodic::Period,
    ) -> Entity<ui::combobox::Combobox> {
        self.periodic_template_boxes
            .iter()
            .find(|(p, _)| *p == period)
            .map(|(_, combo)| combo.clone())
            .unwrap_or_else(|| self.periodic_template_boxes[0].1.clone())
    }

    /// (Re)build the per-period template comboboxes (Bezel
    /// `ui::combobox::Combobox`) from the templates currently in the
    /// folder. The combobox's item list is fixed at construction, so
    /// this runs on vault restore and whenever the Templates settings
    /// tab is shown. Choosing an item writes the period's template
    /// through to the vault config immediately. A configured template
    /// that is not in the folder shows as "(none)" but is left in the
    /// config untouched until the user picks something.
    fn rebuild_period_template_comboboxes(&mut self, cx: &mut Context<Self>) {
        let templates = self.template_list();
        let mut boxes = Vec::new();
        for period in crate::periodic::Period::ALL {
            let mut names = vec![String::new()];
            names.extend(templates.iter().map(|template| template.relative.clone()));
            let items: Vec<SharedString> = std::iter::once(SharedString::from("(none)"))
                .chain(
                    templates
                        .iter()
                        .map(|template| SharedString::from(template.relative.clone())),
                )
                .collect();
            let current = self
                .periodic
                .get(period)
                .template
                .trim()
                .trim_end_matches(".md")
                .to_string();
            let selected = if current.is_empty() {
                0
            } else {
                templates
                    .iter()
                    .position(|template| {
                        template.relative.eq_ignore_ascii_case(&current)
                            || template.name.eq_ignore_ascii_case(&current)
                    })
                    .map(|index| index + 1)
                    .unwrap_or(0)
            };
            let combo = cx.new(|cx| {
                ui::combobox::Combobox::new(items, "Template", cx).with_selection(selected)
            });
            cx.subscribe(&combo, move |this, _, event, cx| {
                if let ui::combobox::ComboboxEvent::Selected(index) = event
                    && let Some(name) = names.get(*index)
                {
                    this.periodic.get_mut(period).template = name.clone();
                    this.persist_state(cx);
                    cx.notify();
                }
            })
            .detach();
            boxes.push((period, combo));
        }
        self.periodic_template_boxes = boxes;
    }

    // ---- quick capture / unique notes -----------------------------------
    //
    // The pure parts (config, format expansion, insertion, naming) live
    // in `quick_capture.rs`; what lives here is everything that must
    // respect note buffers. Capture into a target follows the same
    // rule as link rewriting: a dirty target is captured into its
    // buffer only (the next save/autosave carries it, unsaved edits
    // are never silently saved or clobbered), a clean open target is
    // written through atomically after the external-change check, and
    // a closed target is read fresh from disk, inserted into, and
    // written back atomically with the watcher told it was us.

    pub(crate) fn capture_state(&self) -> &crate::quick_capture::CaptureState {
        &self.capture
    }

    /// Every path-backed note as (path, title, vault-relative path),
    /// title-sorted — the note picker's items.
    fn capture_note_list(&self) -> Vec<(PathBuf, String, String)> {
        let mut notes: Vec<(PathBuf, String, String)> = self
            .notes
            .iter()
            .filter_map(|note| {
                let path = note.path.clone()?;
                let relative = match self.vault_path.as_deref() {
                    Some(vault) => crate::vault_config::relativize(vault, &path),
                    None => path.to_string_lossy().to_string(),
                };
                Some((path, note.title.clone(), relative))
            })
            .collect();
        notes.sort_by_key(|a| a.1.to_lowercase());
        notes
    }

    /// Load this vault's capture config (vault open/switch). Choices
    /// are per-vault, so switching vaults swaps the whole config.
    fn load_quick_capture_config(&mut self, vault: &Path, cx: &mut Context<Self>) {
        self.capture.config = crate::quick_capture::load_config(vault);
        self.capture.selected = 0;
        self.capture.picked_note = None;
        self.capture.error = None;
        self.capture.open = false;
        self.capture.settings_message = None;
        self.capture.sync_unique_fields(cx);
    }

    /// Write the capture config through immediately — every settings
    /// change calls this, never a deferred persist.
    fn persist_capture_config(&self) -> Result<(), String> {
        let Some(vault) = self.vault_path.as_deref() else {
            return Err("Open a vault before configuring quick capture".to_string());
        };
        crate::quick_capture::save_config(vault, &self.capture.config)
            .map_err(|error| format!("Could not save quick-capture config: {error}"))
    }

    pub(crate) fn open_quick_capture(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault before capturing", cx);
            return;
        }
        // Default the picker to the active note: capturing into the
        // note you are looking at is the common case.
        if self.capture.picked_note.is_none()
            && let Some(path) = self.active_note().and_then(|note| self.note_path(note))
        {
            self.capture.picked_note = Some(path);
        }
        self.rebuild_note_picker(cx);
        self.capture.open = true;
        self.capture.error = None;
        self.capture.focus_next = true;
        cx.notify();
    }

    /// Rebuild the Bezel combobox with the vault's current notes. Its
    /// items are fixed at construction, so each dialog open builds a
    /// fresh one (preselecting the picked note) and subscribes anew;
    /// the old entity and its subscription are dropped with it.
    fn rebuild_note_picker(&mut self, cx: &mut Context<Self>) {
        let notes = self.capture_note_list();
        let items: Vec<SharedString> = notes
            .iter()
            .map(|(_, title, relative)| {
                if relative == &format!("{title}.md") {
                    SharedString::from(title.clone())
                } else {
                    SharedString::from(format!("{title} \u{2014} {relative}"))
                }
            })
            .collect();
        let selected = self
            .capture
            .picked_note
            .as_ref()
            .and_then(|picked| notes.iter().position(|(path, _, _)| path == picked));
        self.capture.picker_paths = notes.into_iter().map(|(path, _, _)| path).collect();
        let picker = cx.new(|cx| {
            let combobox = ui::combobox::Combobox::new(items, "Pick a note\u{2026}", cx);
            match selected {
                Some(index) => combobox.with_selection(index),
                None => combobox,
            }
        });
        cx.subscribe(
            &picker,
            |this, _, event: &ui::combobox::ComboboxEvent, cx| {
                let ui::combobox::ComboboxEvent::Selected(index) = event;
                this.capture.picked_note = this.capture.picker_paths.get(*index).cloned();
                this.capture.error = None;
                cx.notify();
            },
        )
        .detach();
        self.capture.note_picker = picker;
    }

    pub(crate) fn close_quick_capture(&mut self, cx: &mut Context<Self>) {
        if self.capture.open {
            self.capture.open = false;
            self.capture.error = None;
            cx.notify();
        }
    }

    pub(crate) fn select_capture_choice(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.capture.config.choices.len() {
            self.capture.selected = index;
            self.capture.error = None;
            cx.notify();
        }
    }

    fn on_submit_capture(&mut self, _: &SubmitCapture, _: &mut Window, cx: &mut Context<Self>) {
        if self.capture.open {
            self.submit_quick_capture(cx);
        }
    }

    /// Run the dialog's selected choice over its text. Failure keeps
    /// the dialog open with the text intact and the reason shown.
    pub(crate) fn submit_quick_capture(&mut self, cx: &mut Context<Self>) {
        use crate::quick_capture::{CaptureTarget, expand_format, resolve_note_path};
        let Some(choice) = self.capture.selected_choice().cloned() else {
            self.capture.error = Some("No capture choices configured".to_string());
            cx.notify();
            return;
        };
        let raw = self.capture.text.read(cx).content().to_string();
        let text = raw.trim();
        if text.is_empty() {
            self.capture.error = Some("Type something to capture first".to_string());
            cx.notify();
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.capture.error = Some("Open a vault before capturing".to_string());
            cx.notify();
            return;
        };
        let now = chrono::Local::now().naive_local();
        let entry = expand_format(&choice.format, text, now);
        let result = match choice.target {
            CaptureTarget::DailyNote => {
                let title = daily_note_title(now.date());
                // An existing daily note wins wherever it lives (the
                // same lookup open_daily_note does); otherwise the
                // Daily/-or-root rule decides where it is created.
                let path = self
                    .find_note(&title)
                    .and_then(|note| self.note_path(note))
                    .unwrap_or_else(|| {
                        daily_note_path(&vault, vault.join("Daily").is_dir(), &title)
                    });
                self.capture_into_path(&path, &title, &choice, &entry, cx)
            }
            CaptureTarget::InboxNote => {
                let relative = choice.target_path.as_deref().unwrap_or("Inbox.md");
                match resolve_note_path(&vault, relative) {
                    Some(path) => {
                        let title = path
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            .unwrap_or("Inbox")
                            .to_string();
                        self.capture_into_path(&path, &title, &choice, &entry, cx)
                    }
                    None => Err(format!(
                        "Inbox path \u{201c}{relative}\u{201d} is not a note inside the vault"
                    )),
                }
            }
            CaptureTarget::ExistingNote => {
                let path = match choice.target_path.as_deref() {
                    Some(relative) => resolve_note_path(&vault, relative),
                    None => self.capture.picked_note.clone(),
                };
                match path {
                    Some(path) => {
                        let title = self
                            .note_index_for_path(&path)
                            .map(|note| self.note_title(note))
                            .unwrap_or_else(|| {
                                path.file_stem()
                                    .and_then(|stem| stem.to_str())
                                    .unwrap_or("Note")
                                    .to_string()
                            });
                        self.capture_into_path(&path, &title, &choice, &entry, cx)
                    }
                    None => Err("Pick a note to capture into".to_string()),
                }
            }
            CaptureTarget::NewNote => self
                .create_note_from_capture(&choice, text, &entry, now, cx)
                .map(|note| {
                    let title = self.note_title(note);
                    self.show(note, cx);
                    format!("Captured to new note {title}")
                }),
        };
        match result {
            Ok(message) => {
                self.capture.open = false;
                self.capture.error = None;
                self.capture
                    .text
                    .update(cx, |field, cx| field.set_content("", cx));
                self.show_notice(message, cx);
            }
            Err(error) => {
                self.capture.error = Some(error);
                cx.notify();
            }
        }
    }

    /// Insert `entry` into the note at `path`, creating it (and its
    /// folders, and the configured heading) when missing. See the
    /// section comment for the open/dirty/closed rules.
    fn capture_into_path(
        &mut self,
        path: &Path,
        title: &str,
        choice: &crate::quick_capture::CaptureChoice,
        entry: &str,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        use crate::quick_capture::insert_capture;
        let heading = choice.heading.as_deref();
        if let Some(note) = self.note_index_for_path(path) {
            let title = self.note_title(note);
            self.commit(note, cx);
            if self.dirty.contains(&note) {
                // Buffer only: the capture rides the next save with
                // the user's unsaved edits; nothing is written or
                // clobbered now. Reloading the document resets that
                // tab's undo history, as link rewriting does.
                let new_body =
                    insert_capture(&self.notes[note].source, entry, heading, choice.position);
                self.notes[note].source = new_body.clone();
                if self.open.contains_key(&note) {
                    self.reload_open_document(note, &new_body, cx);
                }
                self.on_note_edited(note, cx);
                return Ok(format!("Captured to {title}"));
            }
            if self.open.contains_key(&note) {
                // Clean and open: write through, but never over an
                // external edit made since the note was loaded.
                let baseline = self.disk_hashes.get(path).copied();
                let current = crate::watcher::disk_hash(path);
                if crate::watcher::save_decision(baseline, current, false)
                    == crate::watcher::SaveDecision::RefuseChangedOnDisk
                {
                    self.conflicts.insert(note);
                    return Err(format!(
                        "\u{201c}{title}\u{201d} changed on disk \u{2014} reload it before capturing"
                    ));
                }
                let new_body =
                    insert_capture(&self.notes[note].source, entry, heading, choice.position);
                let full = frontmatter::join(self.notes[note].frontmatter.as_deref(), &new_body);
                let previous = std::fs::read_to_string(path).ok();
                self.write_capture_file(path, &full, previous.as_deref())?;
                self.notes[note].source = new_body.clone();
                self.reload_open_document(note, &new_body, cx);
                self.conflicts.remove(&note);
                self.missing.remove(&note);
                self.index_note_content(note);
                self.refresh_git_status(cx);
                return Ok(format!("Captured to {title}"));
            }
        }
        // Closed (known or unknown to the explorer): read the file as
        // it is now so an external edit is appended to, never lost.
        let (frontmatter_block, body, previous) = match std::fs::read_to_string(path) {
            Ok(raw) => {
                let (block, body) = frontmatter::split(&raw);
                (block, body, Some(raw))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (None, format!("# {title}\n\n"), None)
            }
            Err(error) => {
                return Err(format!("Could not read {}: {error}", path.display()));
            }
        };
        let new_body = insert_capture(&body, entry, heading, choice.position);
        let full = frontmatter::join(frontmatter_block.as_deref(), &new_body);
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            return Err(format!("Could not create {}: {error}", parent.display()));
        }
        self.write_capture_file(path, &full, previous.as_deref())?;
        match self.note_index_for_path(path) {
            Some(note) => {
                self.notes[note].frontmatter = frontmatter_block;
                self.notes[note].source = new_body;
                self.missing.remove(&note);
                self.index_note_content(note);
            }
            None => {
                self.register_note_at_path(path, title, new_body, frontmatter_block);
                self.index_path_from_disk(path);
            }
        }
        self.refresh_git_status(cx);
        Ok(format!("Captured to {title}"))
    }

    /// Atomically write a capture, recording the write so the watcher
    /// does not report it back as an external change, snapshotting
    /// the version it replaces, and updating the disk baseline.
    fn write_capture_file(
        &mut self,
        path: &Path,
        full_source: &str,
        previous: Option<&str>,
    ) -> Result<(), String> {
        let hash = crate::watcher::content_hash(full_source.as_bytes());
        self.own_writes.record_write(path, hash);
        crate::save::atomic_write(path, full_source)
            .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
        if let Some(previous) = previous.filter(|old| *old != full_source) {
            self.snapshot_previous_version(path, previous);
        }
        self.disk_hashes.insert(path.to_path_buf(), hash);
        Ok(())
    }

    /// Add a note the explorer has not seen yet (just created by a
    /// capture), returning its index.
    fn register_note_at_path(
        &mut self,
        path: &Path,
        title: &str,
        body: String,
        frontmatter_block: Option<String>,
    ) -> usize {
        if let Some(note) = self.note_index_for_path(path) {
            return note;
        }
        let folder = self.ensure_folder_for_path(path);
        let id = self.notes.len();
        self.notes.push(Note {
            title: title.to_string(),
            source: body,
            frontmatter: frontmatter_block,
            folder,
            path: Some(path.to_path_buf()),
        });
        id
    }

    /// Create a note file that must not overwrite anything, trying
    /// collision candidates until `create_new` succeeds. `candidate`
    /// maps an attempt number to (stem, full contents).
    fn create_note_file(
        &mut self,
        dir: &Path,
        cx: &mut Context<Self>,
        mut candidate: impl FnMut(usize) -> (String, String),
    ) -> Result<(usize, String), String> {
        if let Err(error) = std::fs::create_dir_all(dir) {
            return Err(format!("Could not create {}: {error}", dir.display()));
        }
        for attempt in 0..1000 {
            let (stem, contents) = candidate(attempt);
            let path = dir.join(format!("{stem}.md"));
            if self.note_index_for_path(&path).is_some() || path.exists() {
                continue;
            }
            let hash = crate::watcher::content_hash(contents.as_bytes());
            self.own_writes.record_write(&path, hash);
            match crate::quick_capture::create_new_file(&path, &contents) {
                Ok(()) => {
                    self.disk_hashes.insert(path.clone(), hash);
                    let note = self.register_note_at_path(&path, &stem, contents, None);
                    self.index_path_from_disk(&path);
                    self.refresh_git_status(cx);
                    return Ok((note, stem));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(format!("Could not create {}: {error}", path.display()));
                }
            }
        }
        Err("Could not find a free note name".to_string())
    }

    /// The dialog's Unique note button: create a timestamp-ID note,
    /// carrying the capture text when there is any, and open it.
    pub(crate) fn capture_unique_note(&mut self, cx: &mut Context<Self>) {
        let raw = self.capture.text.read(cx).content().to_string();
        let text = raw.trim();
        let text = (!text.is_empty()).then(|| text.to_string());
        match self.create_unique_note(text, cx) {
            Ok(note) => {
                let title = self.note_title(note);
                self.capture.open = false;
                self.capture.error = None;
                self.capture
                    .text
                    .update(cx, |field, cx| field.set_content("", cx));
                self.show(note, cx);
                self.show_notice(format!("Created unique note {title}"), cx);
            }
            Err(error) => {
                self.capture.error = Some(error);
                cx.notify();
            }
        }
    }

    fn create_unique_note(
        &mut self,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        use crate::quick_capture::{resolve_in_vault, unique_candidate, unique_stem};
        let Some(vault) = self.vault_path.clone() else {
            return Err("Open a vault before creating a unique note".to_string());
        };
        let dir =
            resolve_in_vault(&vault, &self.capture.config.unique.folder).ok_or_else(|| {
                format!(
                    "Unique-note folder \u{201c}{}\u{201d} is outside the vault",
                    self.capture.config.unique.folder
                )
            })?;
        let base = unique_stem(
            &self.capture.config.unique.format,
            chrono::Local::now().naive_local(),
        );
        let (note, _) = self.create_note_file(&dir, cx, |attempt| {
            let stem = unique_candidate(&base, attempt);
            let contents = match &text {
                Some(text) => format!("# {stem}\n\n{text}\n"),
                None => format!("# {stem}\n\n"),
            };
            (stem, contents)
        })?;
        Ok(note)
    }

    /// A new note from capture text: first line is the title, the
    /// rest (or the formatted entry, for a non-default format) the
    /// body. Collision-safe like the unique creator.
    fn create_note_from_capture(
        &mut self,
        choice: &crate::quick_capture::CaptureChoice,
        text: &str,
        entry: &str,
        now: chrono::NaiveDateTime,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        use crate::quick_capture::{resolve_in_vault, title_candidate, title_from_capture};
        let Some(vault) = self.vault_path.clone() else {
            return Err("Open a vault before capturing".to_string());
        };
        let folder = choice.target_path.as_deref().unwrap_or("");
        let dir = resolve_in_vault(&vault, folder).ok_or_else(|| {
            format!("New-note folder \u{201c}{folder}\u{201d} is outside the vault")
        })?;
        let base = title_from_capture(text)
            .unwrap_or_else(|| format!("Capture {}", now.format("%Y-%m-%d")));
        // With the plain `{{VALUE}}` format the title line is not
        // repeated in the body; any other format's entry is the body
        // under the title heading.
        let rest: String = if choice.format.trim() == "{{VALUE}}" {
            let mut lines = text.lines();
            for line in lines.by_ref() {
                if !line.trim().is_empty() {
                    break;
                }
            }
            lines.collect::<Vec<_>>().join("\n").trim().to_string()
        } else {
            entry.trim().to_string()
        };
        let (note, _) = self.create_note_file(&dir, cx, |attempt| {
            let stem = title_candidate(&base, attempt);
            let contents = if rest.is_empty() {
                format!("# {stem}\n\n")
            } else {
                format!("# {stem}\n\n{rest}\n")
            };
            (stem, contents)
        })?;
        Ok(note)
    }

    // ---- quick-capture settings -----------------------------------------
    // Every change writes the config through immediately.

    pub(crate) fn cycle_capture_add_kind(&mut self, cx: &mut Context<Self>) {
        self.capture.add_kind = self.capture.add_kind.next();
        cx.notify();
    }

    pub(crate) fn toggle_capture_add_position(&mut self, cx: &mut Context<Self>) {
        self.capture.add_position = self.capture.add_position.toggled();
        cx.notify();
    }

    pub(crate) fn add_capture_choice(&mut self, cx: &mut Context<Self>) {
        use crate::quick_capture::{CaptureChoice, CaptureTarget};
        if self.vault_path.is_none() {
            self.capture.settings_message =
                Some("Open a vault before configuring quick capture.".to_string());
            cx.notify();
            return;
        }
        let name = self.capture.add_name.read(cx).content().trim().to_string();
        if name.is_empty() {
            self.capture.settings_message = Some("Give the choice a name first.".to_string());
            cx.notify();
            return;
        }
        let field = |entity: &Entity<TextField>| {
            let value = entity.read(cx).content().trim().to_string();
            (!value.is_empty()).then_some(value)
        };
        let target_path = field(&self.capture.add_target);
        let heading = field(&self.capture.add_heading);
        let format = field(&self.capture.add_format).unwrap_or_else(|| "{{VALUE}}".to_string());
        let kind = self.capture.add_kind;
        // Validate the target now, not at capture time.
        if let (Some(vault), Some(target)) = (self.vault_path.as_deref(), target_path.as_deref()) {
            let valid = match kind {
                CaptureTarget::InboxNote | CaptureTarget::ExistingNote => {
                    crate::quick_capture::resolve_note_path(vault, target).is_some()
                }
                CaptureTarget::NewNote => {
                    crate::quick_capture::resolve_in_vault(vault, target).is_some()
                }
                CaptureTarget::DailyNote => true,
            };
            if !valid {
                self.capture.settings_message = Some(format!(
                    "Target \u{201c}{target}\u{201d} is not inside the vault."
                ));
                cx.notify();
                return;
            }
        }
        self.capture.config.choices.push(CaptureChoice {
            name: name.clone(),
            target: kind,
            target_path,
            heading,
            format,
            position: self.capture.add_position,
        });
        self.capture.settings_message = Some(match self.persist_capture_config() {
            Ok(()) => format!("Added \u{201c}{name}\u{201d}."),
            Err(error) => error,
        });
        for entity in [
            &self.capture.add_name,
            &self.capture.add_target,
            &self.capture.add_heading,
            &self.capture.add_format,
        ] {
            entity.update(cx, |field, cx| field.set_content("", cx));
        }
        cx.notify();
    }

    pub(crate) fn delete_capture_choice(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.capture.settings_message =
                Some("Open a vault before configuring quick capture.".to_string());
            cx.notify();
            return;
        }
        if self.capture.config.choices.len() <= 1 {
            self.capture.settings_message = Some("Keep at least one capture choice.".to_string());
            cx.notify();
            return;
        }
        if index >= self.capture.config.choices.len() {
            return;
        }
        let removed = self.capture.config.choices.remove(index);
        if self.capture.selected >= self.capture.config.choices.len() {
            self.capture.selected = self.capture.config.choices.len() - 1;
        }
        self.capture.settings_message = Some(match self.persist_capture_config() {
            Ok(()) => format!("Deleted \u{201c}{}\u{201d}.", removed.name),
            Err(error) => error,
        });
        cx.notify();
    }

    pub(crate) fn reset_capture_choices(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.capture.settings_message =
                Some("Open a vault before configuring quick capture.".to_string());
            cx.notify();
            return;
        }
        self.capture.config.choices = crate::quick_capture::default_choices();
        self.capture.selected = 0;
        self.capture.settings_message = Some(match self.persist_capture_config() {
            Ok(()) => "Capture choices reset to defaults.".to_string(),
            Err(error) => error,
        });
        cx.notify();
    }

    pub(crate) fn save_unique_settings(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.capture.settings_message =
                Some("Open a vault before configuring quick capture.".to_string());
            cx.notify();
            return;
        }
        let format = self
            .capture
            .unique_format
            .read(cx)
            .content()
            .trim()
            .to_string();
        let folder = self
            .capture
            .unique_folder
            .read(cx)
            .content()
            .trim()
            .to_string();
        if format.is_empty() {
            self.capture.settings_message =
                Some("The unique-note format cannot be empty.".to_string());
            cx.notify();
            return;
        }
        if let Some(vault) = self.vault_path.as_deref()
            && crate::quick_capture::resolve_in_vault(vault, &folder).is_none()
        {
            self.capture.settings_message = Some(format!(
                "Folder \u{201c}{folder}\u{201d} is outside the vault."
            ));
            cx.notify();
            return;
        }
        self.capture.config.unique.format = format;
        self.capture.config.unique.folder = folder;
        self.capture.settings_message = Some(match self.persist_capture_config() {
            Ok(()) => "Unique-note settings saved.".to_string(),
            Err(error) => error,
        });
        cx.notify();
    }

    /// Unique-note fields write through on every keystroke, like the
    /// attachments-folder field; the Save button only validates and
    /// confirms. The sync flag keeps a vault-switch field sync from
    /// being read back as an edit.
    fn unique_fields_changed(&mut self, cx: &mut Context<Self>) {
        if self.capture.syncing_unique {
            return;
        }
        let format = self.capture.unique_format.read(cx).content().to_string();
        let folder = self.capture.unique_folder.read(cx).content().to_string();
        if format == self.capture.config.unique.format
            && folder == self.capture.config.unique.folder
        {
            return;
        }
        self.capture.config.unique.format = format;
        self.capture.config.unique.folder = folder;
        if self.vault_path.is_some()
            && let Err(error) = self.persist_capture_config()
        {
            self.capture.settings_message = Some(error);
            cx.notify();
        }
    }

    fn toggle_source(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.tabs.active().copied() else {
            return;
        };
        let Some(open) = self.open.get(&note) else {
            return;
        };
        open.editor.update(cx, |editor, cx| {
            let next = match editor.mode() {
                Mode::Source => Mode::Blocks,
                Mode::Blocks => Mode::Source,
            };
            editor.set_mode(next, cx);
        });
        cx.notify();
    }

    // ---- actions ---------------------------------------------------------

    fn toggle_left(&mut self, _: &ToggleLeftSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.left_open = !self.left_open;
        self.persist_state(cx);
        cx.notify();
    }

    fn toggle_right(&mut self, _: &ToggleRightSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.right_open = !self.right_open;
        self.persist_state(cx);
        cx.notify();
    }

    fn new_note(&mut self, _: &NewNote, _: &mut Window, cx: &mut Context<Self>) {
        self.add_note(cx);
    }

    fn close_note(&mut self, _: &CloseNote, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(note) = self.tabs.active().copied() {
            self.close(note, cx);
        }
    }

    fn quick_switch(&mut self, _: &QuickSwitch, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_search(window, cx);
    }

    fn toggle_source_action(&mut self, _: &ToggleSource, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_source(cx);
    }

    fn save(&mut self, _: &SaveNote, _: &mut Window, cx: &mut Context<Self>) {
        // Keep the dirty dot and say why on failure: a failed manual save
        // used to look exactly like a successful one (see `save_active`).
        self.save_active(cx);
    }

    fn open_search_result(&mut self, _: &OpenSearchResult, _: &mut Window, cx: &mut Context<Self>) {
        if self.filter.trim().is_empty() {
            return;
        }
        let Ok(results) = self.search_results() else {
            return;
        };
        let Some((_, target)) =
            results.get(self.search_cursor.min(results.len().saturating_sub(1)))
        else {
            return;
        };
        let target = target.clone();
        self.filter.clear();
        self.search_cursor = 0;
        self.search
            .update(cx, |field, cx| field.set_content("", cx));
        self.open_search_target(target, cx);
    }

    fn search_next_result(&mut self, _: &SearchNextResult, _: &mut Window, cx: &mut Context<Self>) {
        let count = self.search_results().map(|r| r.len()).unwrap_or(0);
        if count > 0 {
            self.search_cursor = (self.search_cursor + 1).min(count - 1);
            cx.notify();
        }
    }

    fn search_previous_result(
        &mut self,
        _: &SearchPreviousResult,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_cursor = self.search_cursor.saturating_sub(1);
        cx.notify();
    }

    fn open_search_target(&mut self, target: SearchTarget, cx: &mut Context<Self>) {
        match target {
            SearchTarget::Note(note) => self.show(note, cx),
            SearchTarget::Pdf(path) => {
                if !self.leave_panes(cx) {
                    return;
                }
                self.base_pane = None;
                self.history_tab_active = false;
                self.attachment_preview = Some(path);
                cx.notify();
            }
        }
    }

    // ---- back and forward ------------------------------------------------

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.history_at == 0 {
            return;
        }
        self.history_at -= 1;
        let note = self.history[self.history_at];
        self.activate(note, cx);
    }

    fn forward(&mut self, cx: &mut Context<Self>) {
        if self.history_at + 1 >= self.history.len() {
            return;
        }
        self.history_at += 1;
        let note = self.history[self.history_at];
        self.activate(note, cx);
    }

    // ---- queries ---------------------------------------------------------

    pub(crate) fn active_note(&self) -> Option<usize> {
        self.tabs.active().copied()
    }

    pub(crate) fn active_note_export_info(
        &self,
    ) -> Option<(String, String, Option<std::path::PathBuf>)> {
        let note = self.active_note()?;
        let n = self.notes.get(note)?;
        // Body only: frontmatter is metadata, not PDF document content.
        Some((n.title.clone(), n.source.clone(), n.path.clone()))
    }

    fn active_open(&self) -> Option<&OpenNote> {
        self.open.get(&self.active_note()?)
    }

    fn window_title_text(&self) -> String {
        match self.active_note() {
            Some(note) => format!("{} — {}", self.notes[note].title, self.vault_name),
            None => "MindVault".into(),
        }
    }

    /// Whether a note matches the explorer's filter needle (the
    /// file-tree filter, not the search panel): in-memory title/source
    /// for open notes, the vault index for everything on disk.
    fn matches(&self, note: &Note, needle: &str) -> bool {
        needle.is_empty()
            || crate::vault_index::contains_lower(&note.title, needle)
            || crate::vault_index::contains_lower(&note.source, needle)
            || note
                .path
                .as_deref()
                .is_some_and(|path| self.index.matches_path(path, needle))
    }

    /// Ranked search over the whole vault (see `search.rs`): BM25 +
    /// Obsidian operators over the vault index, in-memory buffers for
    /// open/unsaved notes (so live edits are findable before save),
    /// and extracted PDF text. The engine syncs incrementally — the
    /// sync key folds in the vault index revision, so watcher/save
    /// updates re-tokenise only the notes that changed, and the
    /// persisted index in `.mindvault/` is refreshed on change.
    fn search_results(&self) -> Result<Vec<(crate::search::Hit, SearchTarget)>, String> {
        let query = crate::search::parse_query(self.filter.trim())?;
        let root = self.vault_path.as_deref();
        let no_strings: Vec<String> = Vec::new();
        let no_headings: Vec<(u8, String)> = Vec::new();
        let mut rels: Vec<String> = Vec::new();
        let mut pdf_titles: Vec<String> = Vec::new();
        let mut targets: HashMap<String, SearchTarget> = HashMap::new();
        for (index, note) in self.notes.iter().enumerate() {
            let rel = match &note.path {
                Some(path) => crate::search::rel_path(root, path),
                None => note.title.clone(),
            };
            targets.insert(rel.clone(), SearchTarget::Note(index));
            rels.push(rel);
        }
        let pdf_attachments: Vec<usize> = self
            .attachments
            .iter()
            .enumerate()
            .filter(|(_, a)| a.kind == crate::attachments::Kind::Pdf)
            .map(|(index, _)| index)
            .collect();
        for &index in &pdf_attachments {
            let attachment = &self.attachments[index];
            let rel = crate::search::rel_path(root, &attachment.path);
            targets.insert(rel.clone(), SearchTarget::Pdf(attachment.path.clone()));
            rels.push(rel);
            pdf_titles.push(
                attachment
                    .path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("PDF")
                    .to_string(),
            );
        }
        let mut docs: Vec<crate::search::DocRef<'_>> = Vec::new();
        for (index, note) in self.notes.iter().enumerate() {
            let indexed = note.path.as_deref().and_then(|path| self.index.get(path));
            let loaded = self.open.contains_key(&index)
                || !note.source.is_empty()
                || self.dirty.contains(&index);
            match (indexed, loaded) {
                (Some(entry), false) => {
                    docs.push(crate::search::DocRef::from_indexed(entry, &rels[index]));
                }
                _ => {
                    // Open/unsaved (or index still building): the
                    // in-memory buffer is the truth; aliases/tags/
                    // headings still come from the index when present.
                    docs.push(crate::search::DocRef {
                        path: note.path.as_deref().unwrap_or(Path::new("")),
                        rel_path: &rels[index],
                        title: &note.title,
                        body: &note.source,
                        frontmatter: note.frontmatter.as_deref(),
                        aliases: indexed.map(|e| &e.aliases).unwrap_or(&no_strings),
                        tags: indexed.map(|e| &e.tags).unwrap_or(&no_strings),
                        headings: indexed.map(|e| &e.headings).unwrap_or(&no_headings),
                        kind: crate::search::DocKind::Note,
                    });
                }
            }
        }
        for (slot, &index) in pdf_attachments.iter().enumerate() {
            let attachment = &self.attachments[index];
            docs.push(crate::search::DocRef {
                path: &attachment.path,
                rel_path: &rels[self.notes.len() + slot],
                title: &pdf_titles[slot],
                body: "",
                frontmatter: None,
                aliases: &no_strings,
                tags: &no_strings,
                headings: &no_headings,
                kind: crate::search::DocKind::Pdf,
            });
        }
        // Sync key: vault index revision (watcher/saves), document
        // counts, and a hash of loaded buffers (unsaved edits).
        let mut key = self.index.revision().wrapping_mul(0x9e37_79b9_7f4a_7c15);
        key ^= (self.notes.len() as u64).rotate_left(17);
        key ^= (pdf_attachments.len() as u64).rotate_left(41);
        for note in &self.notes {
            if !note.source.is_empty() {
                for &byte in note.source.as_bytes() {
                    key = (key ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
        let sort = if self.settings.search_sort_title {
            crate::search::SortMode::Title
        } else {
            crate::search::SortMode::Relevance
        };
        let mut engine = self.search_engine.borrow_mut();
        engine.sync(key, root, &docs, true);
        let hits = engine.search(&query, &docs, sort, 200);
        drop(engine);
        Ok(hits
            .into_iter()
            .filter_map(|hit| {
                targets
                    .get(&hit.rel_path)
                    .cloned()
                    .map(|target| (hit, target))
            })
            .collect())
    }

    /// Notes linking to `note`. The vault index resolves wikilink and
    /// markdown-link targets (title, stem, frontmatter alias, or
    /// vault-relative path, case-insensitive) across every note on
    /// disk, opened or not; the in-memory scan remains as a fallback
    /// for unsaved edits and notes with no file yet.
    fn backlinks(&self, note: usize) -> Vec<usize> {
        let Some(target) = self.notes.get(note) else {
            return Vec::new();
        };
        // One path->index map per call: a linear scan per result
        // is O(results x notes) — a hub note at 10k notes paid a
        // million path compares.
        let by_path: HashMap<&Path, usize> = self
            .notes
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| entry.path.as_deref().map(|path| (path, index)))
            .collect();
        let mut found: HashSet<usize> = self
            .index
            .backlinks(&target.title, target.path.as_deref())
            .iter()
            .filter_map(|path| by_path.get(path.as_path()).copied())
            .filter(|index| *index != note)
            .collect();
        let title = &target.title;
        let markers = [
            format!("[[{title}]]"),
            format!("[[{title}|"),
            format!("[[{title}#"),
            format!("[[{title}^"),
        ];
        for (index, other) in self.notes.iter().enumerate() {
            if index != note
                && !other.source.is_empty()
                && markers.iter().any(|marker| other.source.contains(marker))
            {
                found.insert(index);
            }
        }
        let mut out: Vec<usize> = found.into_iter().collect();
        out.sort_unstable();
        out
    }

    fn outline(&self, note: usize, cx: &App) -> Vec<(usize, u8, String)> {
        let Some(open) = self.open.get(&note) else {
            return Vec::new();
        };
        let document = open.document.read(cx);
        document
            .doc()
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| {
                if let markdown::BlockKind::Heading { level, text } = &block.kind {
                    Some((index, *level, text.text.clone()))
                } else {
                    None
                }
            })
            .collect()
    }

    // ---- paint -----------------------------------------------------------

    fn install_theme(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        self.install_theme_inner(name, cx, true)
    }

    /// Install family `name` with the live custom overrides:
    /// palette builder (survives appearance switches), mirrored
    /// Brand (corner radius), and base text size. `persist` is
    /// false during startup/restore, where writing state back
    /// would clobber fields not yet read.
    fn install_theme_inner(&mut self, name: &str, cx: &mut Context<Self>, persist: bool) -> bool {
        let Some(def) = crate::themes::find_def(name) else {
            return false;
        };
        let opacity = self.settings.glass_opacity;
        let custom = self.custom_theme.clone();
        let built = crate::themes::build_custom(&def, opacity, &custom);
        let brand = crate::themes::brand_for(&built, &def, &custom);
        cx.set_palette(move |_| crate::themes::build_custom(&def, opacity, &custom));
        // set_brand rebuilds from the palette builder and moves
        // every corner radius; the mirrored brand keeps glass and
        // ink exactly as built.
        cx.set_brand(brand);
        cx.set_base_text_size(self.custom_theme.font_size);
        cx.set_appearance_mode(match def.appearance {
            Appearance::Dark => theme::appearance::AppearanceMode::Dark,
            Appearance::Light => theme::appearance::AppearanceMode::Light,
        });
        self.theme_name = def.name;
        if persist {
            self.persist_state(cx);
        }
        cx.notify();
        true
    }

    /// Reinstall the current family with the current overrides and
    /// write through to the global state file. Every theme-editor
    /// change funnels here: live preview, persisted immediately.
    fn refresh_custom_theme(&mut self, cx: &mut Context<Self>) {
        let name = self.theme_name;
        self.install_theme_inner(name, cx, false);
        self.persist_state(cx);
        cx.notify();
    }

    /// One slider/stepper edit from Settings → Appearance.
    pub(crate) fn update_custom_theme(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut crate::themes::CustomTheme),
    ) {
        edit(&mut self.custom_theme);
        self.custom_theme.sanitize();
        // The overrides no longer match the saved theme they came
        // from (if any) until saved again.
        self.active_custom_theme = None;
        self.theme_message = None;
        self.refresh_custom_theme(cx);
    }

    /// Exact-colour override from a picker (or `None` to clear it
    /// back to the sliders/family).
    pub(crate) fn set_custom_color(
        &mut self,
        slot: crate::themes::ColorSlot,
        hex: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.custom_theme.color(slot).map(str::to_string) == hex {
            return;
        }
        self.custom_theme.set_color(slot, hex);
        self.active_custom_theme = None;
        self.theme_message = None;
        self.refresh_custom_theme(cx);
        self.sync_theme_pickers(cx);
    }

    pub(crate) fn toggle_color_picker(
        &mut self,
        slot: crate::themes::ColorSlot,
        cx: &mut Context<Self>,
    ) {
        self.theme_open_slot = if self.theme_open_slot == Some(slot) {
            None
        } else {
            Some(slot)
        };
        if self.theme_open_slot.is_some() {
            self.sync_theme_pickers(cx);
        }
        cx.notify();
    }

    /// Point each picker at the colour currently in effect (the
    /// override, else the installed theme token) without emitting.
    fn sync_theme_pickers(&mut self, cx: &mut Context<Self>) {
        let theme = Theme::of(cx).clone();
        for slot in crate::themes::ColorSlot::ALL {
            let color = self
                .custom_theme
                .color(slot)
                .and_then(crate::themes::parse_hex)
                .unwrap_or(match slot {
                    crate::themes::ColorSlot::Accent => theme.accent,
                    crate::themes::ColorSlot::Background => theme.bg,
                    crate::themes::ColorSlot::Text => theme.text,
                });
            self.theme_pickers[slot as usize].update(cx, |picker, cx| picker.set_color(color, cx));
        }
    }

    /// Back to the family default: no tint, no overrides, default
    /// radius/font/line width. Saved themes are kept.
    pub(crate) fn reset_custom_theme(&mut self, cx: &mut Context<Self>) {
        self.custom_theme = crate::themes::CustomTheme::default();
        self.active_custom_theme = None;
        self.theme_message = Some(format!("Reset to {} default.", self.theme_name));
        self.refresh_custom_theme(cx);
        self.sync_theme_pickers(cx);
    }

    fn theme_snapshot(&self, cx: &App) -> crate::themes::CustomTheme {
        let mut snapshot = self.custom_theme.clone();
        let typed = self.theme_name_field.read(cx).content().trim().to_string();
        snapshot.name = if typed.is_empty() {
            self.active_custom_theme.clone().unwrap_or_default()
        } else {
            typed
        };
        snapshot.base_theme = self.theme_name.to_string();
        snapshot.glass_opacity = self.settings.glass_opacity;
        snapshot.sanitize();
        snapshot
    }

    /// Save the live overrides under the typed name (replacing a
    /// same-named theme), and mark it active.
    pub(crate) fn save_custom_theme(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.theme_snapshot(cx);
        if snapshot.name.is_empty() {
            self.theme_message = Some("Type a name first, then save.".into());
            cx.notify();
            return;
        }
        let name = snapshot.name.clone();
        match self
            .saved_themes
            .iter_mut()
            .find(|saved| saved.name.eq_ignore_ascii_case(&name))
        {
            Some(existing) => *existing = snapshot,
            None => self.saved_themes.push(snapshot),
        }
        self.custom_theme.name = name.clone();
        self.active_custom_theme = Some(name.clone());
        self.theme_message = Some(format!("Saved theme \u{201c}{name}\u{201d}."));
        self.persist_state(cx);
        cx.notify();
    }

    /// Load a saved theme: its family, glass, and every override.
    pub(crate) fn load_saved_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(saved) = self
            .saved_themes
            .iter()
            .find(|saved| saved.name == name)
            .cloned()
        else {
            return;
        };
        self.settings.glass_opacity = saved.glass_opacity.min(100);
        self.custom_theme = saved.clone();
        self.active_custom_theme = Some(saved.name.clone());
        self.theme_name_field
            .update(cx, |field, cx| field.set_content(saved.name.clone(), cx));
        self.theme_message = Some(format!("Loaded theme \u{201c}{}\u{201d}.", saved.name));
        let base = if crate::themes::find_def(&saved.base_theme).is_some() {
            saved.base_theme.clone()
        } else {
            self.theme_name.to_string()
        };
        self.install_theme_inner(&base, cx, false);
        self.persist_state(cx);
        self.sync_theme_pickers(cx);
        cx.notify();
    }

    pub(crate) fn delete_saved_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        self.saved_themes.retain(|saved| saved.name != name);
        if self.active_custom_theme.as_deref() == Some(name) {
            self.active_custom_theme = None;
        }
        self.theme_message = Some(format!("Deleted theme \u{201c}{name}\u{201d}."));
        self.persist_state(cx);
        cx.notify();
    }

    /// Export the live overrides as theme JSON via a save prompt.
    pub(crate) fn export_custom_theme(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.theme_snapshot(cx);
        let json = match snapshot.to_json() {
            Ok(json) => json,
            Err(error) => {
                self.theme_message = Some(format!("Export failed: {error}"));
                cx.notify();
                return;
            }
        };
        let slug: String = snapshot
            .name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect();
        let slug = slug.trim_matches('-');
        let suggested = if slug.is_empty() {
            "custom-theme.mindvault-theme.json".to_string()
        } else {
            format!("{slug}.mindvault-theme.json")
        };
        let dir = self
            .vault_path
            .clone()
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));
        let receiver = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let result = crate::save::atomic_write(&path, &json);
            this.update(cx, |this, cx| {
                this.theme_message = Some(match result {
                    Ok(()) => format!("Exported theme to {}.", path.display()),
                    Err(error) => format!("Export failed: {error}"),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Import a theme JSON file: saved under its name and applied.
    pub(crate) fn import_custom_theme(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import theme".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let loaded = std::fs::read_to_string(&path)
                .map_err(|error| error.to_string())
                .and_then(|text| crate::themes::CustomTheme::from_json(&text));
            this.update(cx, |this, cx| {
                match loaded {
                    Ok(mut theme) => {
                        if theme.name.is_empty() {
                            theme.name = path
                                .file_stem()
                                .and_then(|stem| stem.to_str())
                                .unwrap_or("Imported theme")
                                .trim_end_matches(".mindvault-theme")
                                .to_string();
                        }
                        let name = theme.name.clone();
                        match this
                            .saved_themes
                            .iter_mut()
                            .find(|saved| saved.name.eq_ignore_ascii_case(&name))
                        {
                            Some(existing) => *existing = theme,
                            None => this.saved_themes.push(theme),
                        }
                        this.load_saved_theme(&name, cx);
                        this.theme_message =
                            Some(format!("Imported theme \u{201c}{name}\u{201d}."));
                    }
                    Err(error) => {
                        this.theme_message = Some(format!("Import failed: {error}"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// SHOT_THEMES seed: a custom-coloured UI + open editor,
    /// in-memory only (see the hook in `new`).
    fn seed_theme_editor_shot(&mut self, cx: &mut Context<Self>) {
        let violet = crate::themes::CustomTheme {
            name: "Midnight Violet".into(),
            base_theme: "DBDelve Dark".into(),
            tint_hue: 257.417,
            tint_chroma: 0.046,
            accent_hue: 276.935,
            accent_chroma: 0.182,
            radius: 12.0,
            font_size: 14.0,
            line_width: 820.0,
            glass_opacity: 65,
            accent_color: Some("#a78bfa".into()),
            background_color: Some("#17141f".into()),
            text_color: Some("#ece7f5".into()),
        };
        let paper = crate::themes::CustomTheme {
            name: "Solar Paper".into(),
            base_theme: "DBDelve Light".into(),
            tint_hue: 58.071,
            tint_chroma: 0.013,
            accent_hue: 45.0,
            accent_chroma: 0.15,
            radius: 6.0,
            ..crate::themes::CustomTheme::default()
        };
        self.saved_themes = vec![violet.clone(), paper];
        self.custom_theme = violet;
        self.active_custom_theme = Some("Midnight Violet".into());
        self.theme_name_field
            .update(cx, |field, cx| field.set_content("Midnight Violet", cx));
        self.readable_line_length = true;
        self.settings.open = true;
        self.settings.tab = crate::settings::SettingsTab::Appearance;
        self.theme_open_slot = Some(crate::themes::ColorSlot::Accent);
        self.theme_message = Some("Loaded theme \u{201c}Midnight Violet\u{201d}.".into());
        self.install_theme_inner("DBDelve Dark", cx, false);
        self.sync_theme_pickers(cx);
    }

    pub(crate) fn apply_theme(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.install_theme(name, cx) {
            self.sync_theme_pickers(cx);
            let theme = Theme::of(cx);
            // Client-decorated windows must stay transparent so the frame's
            // rounded corners and shadow band don't get painted over.
            let appearance = match (
                theme.window_background_appearance(),
                window.window_decorations(),
            ) {
                (gpui::WindowBackgroundAppearance::Opaque, gpui::Decorations::Client { .. }) => {
                    gpui::WindowBackgroundAppearance::Transparent
                }
                (appearance, _) => appearance,
            };
            window.set_background_appearance(appearance);
            window.set_background_blur(theme.window_blur.into());
        }
    }

    /// Settings → Appearance Dark/Light: switch to the same family's
    /// theme in the other appearance (keeping glass), through
    /// `apply_theme`, so the choice persists like any theme pick.
    /// Families with no counterpart just flip the appearance mode.
    pub(crate) fn apply_appearance(
        &mut self,
        appearance: Appearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match crate::themes::counterpart(self.theme_name, appearance) {
            Some(name) => self.apply_theme(name, window, cx),
            None => {
                cx.set_appearance_mode(match appearance {
                    Appearance::Dark => theme::appearance::AppearanceMode::Dark,
                    Appearance::Light => theme::appearance::AppearanceMode::Light,
                });
                cx.notify();
            }
        }
    }

    pub(crate) fn set_glass_opacity(
        &mut self,
        opacity: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.glass_opacity = opacity.min(100);
        let name = self.theme_name;
        self.apply_theme(name, window, cx);
    }

    fn title_bar(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // The strip over the sidebar carries its switcher, exactly as wide as
        // the ribbon and the panel below it, so the tabs begin where the note
        // pane begins.
        let left_width = RIBBON_WIDTH + if self.left_open { self.left_width } else { 0.0 };
        let painter = self.painter;

        let view = |id: &'static str, icon: &'static [u8], active: bool| {
            shell::icon(theme, painter, id, icon, active).id(id)
        };

        titlebar::titlebar("notes-titlebar", false, window)
            .flex_none()
            .bg(theme.sidebar_bg())
            .child(
                stack::row()
                    .flex_none()
                    .w(px(left_width))
                    .h_full()
                    .gap(px(4.0))
                    .px(px(6.0))
                    .child(
                        shell::icon(
                            theme,
                            painter,
                            "toggle-left",
                            glyph::PanelLeft,
                            self.left_open,
                        )
                        .id("toggle-left")
                        .tooltip(shell::command_tip(
                            "Toggle left sidebar",
                            "toggle-left-sidebar",
                            &self.hotkey_overrides,
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.left_open = !this.left_open;
                            this.persist_state(cx);
                            cx.notify();
                        })),
                    )
                    .when(self.left_open, |row| {
                        row.child(
                            view(
                                "view-files",
                                glyph::Files,
                                self.left_view == LeftView::Files,
                            )
                            .tooltip(|window, cx| Tooltip::text("Files", window, cx))
                            .ml(px(12.0))
                            .on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.show_in_left(LeftView::Files, cx)
                                }),
                            ),
                        )
                        .child(
                            view(
                                "view-search",
                                glyph::Search,
                                self.left_view == LeftView::Search,
                            )
                            .tooltip(|window, cx| Tooltip::text("Search", window, cx))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.focus_search(window, cx)),
                            ),
                        )
                        .child(
                            view(
                                "view-bookmarks",
                                glyph::Bookmark,
                                self.left_view == LeftView::Bookmarks,
                            )
                            .tooltip(|window, cx| Tooltip::text("Bookmarks", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_in_left(LeftView::Bookmarks, cx)
                            })),
                        )
                    }),
            )
            .child(
                stack::row()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(4.0))
                    .px(px(6.0))
                    .child(if self.split.is_some() {
                        // Each pane paints its own tab strip.
                        shell::spacer().into_any_element()
                    } else {
                        self.tab_strip(theme, cx, &self.tabs.clone(), true, false)
                    })
                    // No spacer beside the grip: spacer and grip are both
                    // flex_1, which left the tab strip a third of the bar
                    // however many tabs were open. The grip alone takes
                    // whatever the (content-sized, shrinkable) strip leaves.
                    .child(titlebar::grip("notes-grip", &self.drag, window)),
            )
            .child({
                let tabs_dropdown = ContextMenu::trigger(
                    shell::icon(theme, painter, "tab-list", glyph::ChevronDown, false)
                        .id("tab-list")
                        .tooltip(|window, cx| Tooltip::text("Tabs", window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            ContextMenu::toggle(
                                this,
                                |this: &mut NotesApp| &mut this.tabs_menu,
                                (),
                                Place::BelowEnd,
                                |this, _, _cx| {
                                    (
                                        this.tabs_menu_items(),
                                        move |this: &mut NotesApp, path: &[usize], _window, cx| {
                                            this.handle_tabs_menu(path, cx);
                                        },
                                    )
                                },
                                window,
                                cx,
                            );
                        })),
                    |this: &mut NotesApp| &mut this.tabs_menu,
                    (),
                    cx,
                );
                let tabs_dropdown = gpui::div().relative().child(tabs_dropdown).children(
                    self.tabs_menu.render_for(
                        &(),
                        "tabs-menu",
                        |this: &mut NotesApp| &mut this.tabs_menu,
                        window,
                        cx,
                    ),
                );

                let controls = window.window_controls();
                let maximized = window.is_maximized();
                stack::row()
                    .flex_none()
                    .h_full()
                    .items_center()
                    .gap(px(4.0))
                    .pr(px(4.0))
                    .child(tabs_dropdown)
                    .child(
                        shell::icon(
                            theme,
                            painter,
                            "toggle-right-top",
                            glyph::PanelRight,
                            self.right_open,
                        )
                        .id("toggle-right-top")
                        .tooltip(shell::command_tip(
                            "Toggle right sidebar",
                            "toggle-right-sidebar",
                            &self.hotkey_overrides,
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.right_open = !this.right_open;
                            this.persist_state(cx);
                            cx.notify();
                        })),
                    )
                    .child(gpui::div().w(px(4.0)))
                    .when(controls.minimize, |row| {
                        row.child(
                            shell::caption_button(theme, "window-minimize", glyph::Minus, false)
                                .tooltip(|window, cx| Tooltip::text("Minimize", window, cx))
                                .on_click(|_, window, _| window.minimize_window()),
                        )
                    })
                    .when(controls.maximize, |row| {
                        row.child(
                            shell::caption_button(
                                theme,
                                "window-maximize",
                                if maximized {
                                    glyph::Copy
                                } else {
                                    glyph::Square
                                },
                                false,
                            )
                            .tooltip(move |window, cx| {
                                Tooltip::text(
                                    if maximized { "Restore" } else { "Maximize" },
                                    window,
                                    cx,
                                )
                            })
                            .on_click(|_, window, _| window.zoom_window()),
                        )
                    })
                    .child(
                        shell::caption_button(theme, "window-close", glyph::X, true)
                            .tooltip(|window, cx| Tooltip::text("Close", window, cx))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.request_window_close(window, cx)
                            })),
                    )
            })
            .into_any_element()
    }

    /// One pane's tab strip. `focused_pane` is whether this strip
    /// belongs to the pane holding the keyboard; `visual_second`
    /// which side of a split it paints on (false when unsplit).
    /// Clicking a tab in the unfocused pane focuses that pane first.
    fn tab_strip(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
        strip: &Strip<usize>,
        focused_pane: bool,
        visual_second: bool,
    ) -> AnyElement {
        let pane = usize::from(visual_second);
        let mut items = Vec::new();
        for note in strip.tabs() {
            let note = *note;
            let key = SharedString::from(format!("note-{pane}-{note}"));
            let state = match (focused_pane, strip.active() == Some(&note)) {
                (true, true) => tabs::State::Focused,
                (false, true) => tabs::State::Front,
                _ => tabs::State::Resting,
            };
            let close = tabs::close(
                theme,
                key.clone(),
                match state {
                    tabs::State::Focused => Close::Always,
                    tabs::State::Resting | tabs::State::Front => Close::OnHover,
                },
            )
            .tooltip(shell::command_tip(
                "Close tab",
                "close-tab",
                &self.hotkey_overrides,
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.focus_pane(visual_second, cx);
                this.close(note, cx);
            }));
            let title = if self.conflicts.contains(&note) || self.missing.contains(&note) {
                format!("! {}", self.notes[note].title)
            } else {
                self.notes[note].title.clone()
            };
            let mut label = Label::new(title);
            if self.dirty.contains(&note) {
                label = label.mark(Icon::glyph(glyph::Circle).solid());
            }
            let tab = tabs::tab(theme, key, label.with_close(close), state)
                .h(px(32.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.focus_pane(visual_second, cx);
                    this.show(note, cx);
                }));
            items.push((note, tab));
        }

        // Reorder state is per visual pane; the strip it mutates is
        // whichever of tabs/other currently paints on that side.
        let reorder = if visual_second {
            &self.reorder_other
        } else {
            &self.reorder
        };
        let mut bar = reorder
            .bar(
                SharedString::from(format!("bezel-note-tabs-{pane}")),
                strip,
                items,
            )
            .on_reorder(cx.listener(move |this, step: &tabs::Move, _, cx| {
                let is_other = this
                    .split
                    .as_ref()
                    .is_some_and(|split| split.focused_second != visual_second);
                if is_other {
                    if let Some(split) = &mut this.split {
                        split.other.reorder(step.from, step.to);
                    }
                } else {
                    this.tabs.reorder(step.from, step.to);
                }
                this.persist_state(cx);
                cx.notify();
            }));

        if focused_pane && let Some(state) = &self.version_history {
            let title = format!("History: {}", state.title);
            let key = SharedString::from("version-history-tab");
            let close = tabs::close(theme, key.clone(), Close::Always)
                .tooltip(|window, cx| Tooltip::text("Close version history", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.close_version_history(cx)));
            let label = Label::new(title).with_close(close);
            let tab_state = if self.history_tab_active {
                tabs::State::Focused
            } else {
                tabs::State::Resting
            };
            let tab = tabs::tab(theme, key, label, tab_state)
                .h(px(32.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.history_tab_active = true;
                    this.pending_focus = None;
                    cx.notify();
                }));
            bar = bar.trailing(tab);
        }

        let plus = shell::icon(
            theme,
            self.painter,
            SharedString::from(format!("tab-new-note-{pane}")),
            glyph::Plus,
            false,
        )
        .id(SharedString::from(format!("tab-new-note-{pane}")))
        .tooltip(shell::command_tip(
            "New note",
            "new-note",
            &self.hotkey_overrides,
        ))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.focus_pane(visual_second, cx);
            this.add_note(cx);
        }));

        // Content-sized but shrinkable: with few tabs the + sits right
        // after the last one (Obsidian-style); with many, the strip
        // shrinks, tabs narrow to their floor, then the bar scrolls —
        // the + itself never shrinks or leaves the row.
        stack::row()
            .flex_shrink_1()
            .min_w_0()
            .h_full()
            .items_center()
            .gap(px(2.0))
            .child(bar)
            .child(plus.flex_none())
            .into_any_element()
    }

    fn ribbon(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let files = self.left_open && self.left_view == LeftView::Files;
        let search = self.left_open && self.left_view == LeftView::Search;
        let bookmarks = self.left_open && self.left_view == LeftView::Bookmarks;
        let tags = self.left_open && self.left_view == LeftView::Tags;
        let calendar = self.left_open && self.left_view == LeftView::Calendar;
        let outline = self.right_open && self.right_tab == RightTab::Outline;
        let backlinks = self.right_open && self.right_tab == RightTab::Backlinks;
        let links = self.right_open && self.right_tab == RightTab::Links;
        let painter = self.painter;

        // Every ribbon button names itself and, where its command is
        // bound, shows the effective chord (rebinding moves the hint).
        let overrides = &self.hotkey_overrides;
        let item = |id: &'static str,
                    icon: &'static [u8],
                    active: bool,
                    tip: &'static str,
                    command: Option<&'static str>| {
            let chord = command
                .and_then(crate::commands::command)
                .and_then(|command| crate::commands::effective_chord(command, overrides))
                .map(|chord| chord.display());
            shell::icon(theme, painter, id, icon, active)
                .id(id)
                .w(px(34.0))
                .h(px(32.0))
                .tooltip(move |window, cx| match &chord {
                    Some(chord) => Tooltip::with_keystroke(tip, chord.clone(), window, cx),
                    None => Tooltip::text(tip, window, cx),
                })
        };

        let mut rail = shell::rail()
            .w(px(RIBBON_WIDTH))
            .h_full()
            .gap(px(3.0))
            .py(px(8.0))
            .bg(theme.sidebar_bg())
            .child(
                item(
                    "ribbon-files",
                    glyph::Files,
                    files,
                    "Files",
                    Some("show-files"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.left_open && this.left_view == LeftView::Files {
                        this.left_open = false;
                    } else {
                        this.left_open = true;
                        this.left_view = LeftView::Files;
                    }
                    this.persist_state(cx);
                    cx.notify();
                })),
            )
            .child(
                item(
                    "ribbon-search",
                    glyph::Search,
                    search,
                    "Search",
                    Some("show-search"),
                )
                .on_click(cx.listener(|this, _, window, cx| this.focus_search(window, cx))),
            )
            .child(
                item(
                    "ribbon-bookmarks",
                    glyph::Bookmark,
                    bookmarks,
                    "Bookmarks",
                    Some("show-bookmarks"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.show_in_left(LeftView::Bookmarks, cx))),
            )
            .child(
                item(
                    "ribbon-graph",
                    glyph::GitGraph,
                    self.graph.is_some(),
                    "Graph view",
                    Some("graph-global"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_graph(crate::graph_view::GraphMode::Global, cx)
                })),
            )
            .child(
                item(
                    "ribbon-canvas",
                    glyph::SquareDashed,
                    self.canvas_pane.is_some(),
                    "New canvas",
                    Some("new-canvas"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.create_canvas(cx))),
            )
            .child(
                item(
                    "ribbon-drawing",
                    glyph::Pencil,
                    self.drawing_pane.is_some(),
                    "New drawing",
                    Some("new-drawing"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.create_drawing(cx))),
            )
            .child(
                item(
                    "ribbon-daily",
                    glyph::CalendarDays,
                    false,
                    "Daily note",
                    Some("daily-note"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_daily_note(cx))),
            )
            .child(
                item(
                    "ribbon-quick-capture",
                    glyph::Zap,
                    self.capture.open,
                    "Quick capture",
                    Some("quick-capture"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_quick_capture(cx))),
            )
            .child(
                item(
                    "ribbon-command",
                    glyph::Command,
                    self.palette_open,
                    "Command palette",
                    Some("open-command-palette"),
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_palette(window, cx))),
            );

        // Commander-lite: commands pinned in Settings → Hotkeys.
        for pinned in &self.pinned_commands {
            if let Some(command) = crate::commands::command(pinned) {
                let id = command.id;
                rail = rail.child(
                    shell::icon(
                        theme,
                        painter,
                        SharedString::from(format!("ribbon-pinned-{id}")),
                        command.icon,
                        false,
                    )
                    .id(SharedString::from(format!("ribbon-pinned-{id}")))
                    .w(px(34.0))
                    .h(px(32.0))
                    .tooltip({
                        let chord =
                            crate::commands::effective_chord(command, &self.hotkey_overrides)
                                .map(|chord| chord.display());
                        move |window, cx| match &chord {
                            Some(chord) => {
                                Tooltip::with_keystroke(command.title, chord.clone(), window, cx)
                            }
                            None => Tooltip::text(command.title, window, cx),
                        }
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.run_command(id, window, cx)),
                    ),
                );
            }
        }
        // Plugin ribbon items (host-rendered; click runs the
        // plugin's command through the same dispatch as the palette).
        for ribbon_item in self.plugins.ribbon_items() {
            let full_id = format!("plugin:{}:{}", ribbon_item.plugin_id, ribbon_item.command);
            let element_id = SharedString::from(format!(
                "ribbon-plugin-{}-{}",
                ribbon_item.plugin_id, ribbon_item.id
            ));
            let title = SharedString::from(ribbon_item.title.clone());
            rail = rail.child(
                shell::icon(
                    theme,
                    painter,
                    element_id.clone(),
                    plugin_icon(&ribbon_item.icon),
                    false,
                )
                .id(element_id)
                .w(px(34.0))
                .h(px(32.0))
                .tooltip(move |window, cx| Tooltip::text(title.clone(), window, cx))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.run_command(&full_id, window, cx)),
                ),
            );
        }
        rail = rail
            .child(
                item(
                    "ribbon-calendar",
                    glyph::CalendarDays,
                    calendar,
                    "Calendar",
                    Some("show-calendar"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.left_open && this.left_view == LeftView::Calendar {
                        this.left_open = false;
                    } else {
                        this.show_in_left(LeftView::Calendar, cx);
                    }
                    this.persist_state(cx);
                    cx.notify();
                })),
            )
            .child(
                item(
                    "ribbon-templates",
                    glyph::CopyPlus,
                    false,
                    "Insert template",
                    Some("insert-template"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_template_picker(cx))),
            );

        rail.child(
            item(
                "ribbon-outline",
                glyph::ListTree,
                outline,
                "Outline",
                Some("show-outline"),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if this.right_open && this.right_tab == RightTab::Outline {
                    this.right_open = false;
                } else {
                    this.show_in_right(RightTab::Outline, cx);
                }
                this.persist_state(cx);
                cx.notify();
            })),
        )
        .child(
            item(
                "ribbon-backlinks",
                glyph::Link2,
                backlinks,
                "Backlinks",
                Some("show-backlinks"),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if this.right_open && this.right_tab == RightTab::Backlinks {
                    this.right_open = false;
                } else {
                    this.show_in_right(RightTab::Backlinks, cx);
                }
                this.persist_state(cx);
                cx.notify();
            })),
        )
        .child(
            item(
                "ribbon-links",
                glyph::ArrowRight,
                links,
                "Links: outgoing & unlinked mentions",
                None,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if this.right_open && this.right_tab == RightTab::Links {
                    this.right_open = false;
                } else {
                    this.show_in_right(RightTab::Links, cx);
                }
                this.persist_state(cx);
                cx.notify();
            })),
        )
        .child(
            item("ribbon-tags", glyph::Tag, tags, "Tags", Some("show-tags")).on_click(cx.listener(
                |this, _, _, cx| {
                    if this.left_open && this.left_view == LeftView::Tags {
                        this.left_open = false;
                    } else {
                        this.show_in_left(LeftView::Tags, cx);
                    }
                    this.persist_state(cx);
                    cx.notify();
                },
            )),
        )
        .child(
            item(
                "ribbon-git",
                glyph::Merge,
                self.left_open && self.left_view == LeftView::Git,
                "Git panel",
                Some("show-git-panel"),
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_git_panel(cx))),
        )
        .child(shell::spacer())
        .child(
            item(
                "ribbon-workspaces",
                glyph::LayoutGrid,
                self.workspace_switcher_open,
                "Workspaces",
                Some("manage-workspaces"),
            )
            .on_click(cx.listener(|this, _, _, cx| this.open_workspace_switcher(cx))),
        )
        .child(
            item(
                "ribbon-vaults",
                glyph::Vault,
                false,
                "Switch vault",
                Some("switch-vault"),
            )
            .on_click(cx.listener(|this, _, _, cx| this.open_vault_switcher(cx))),
        )
        .child(
            item(
                "ribbon-settings",
                glyph::Settings,
                false,
                "Settings",
                Some("open-settings"),
            )
            .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
        )
        .child(
            item(
                "ribbon-help",
                glyph::CircleQuestionMark,
                false,
                "Help",
                Some("open-help"),
            )
            .on_click(cx.listener(|this, _, _, cx| this.open_help(cx))),
        )
        .into_any_element()
    }

    fn workspace(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        stack::row()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(0.0))
            .on_drag_move::<LeftDrag>(cx.listener(
                |this, event: &DragMoveEvent<LeftDrag>, _, cx| {
                    let pointer = f32::from(event.event.position.x - event.bounds.origin.x);
                    this.left_width = pointer.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                    this.persist_state(cx);
                    cx.notify();
                },
            ))
            .on_drag_move::<RightDrag>(cx.listener(
                |this, event: &DragMoveEvent<RightDrag>, _, cx| {
                    let right = event.bounds.origin.x + event.bounds.size.width;
                    let pointer = f32::from(right - event.event.position.x);
                    this.right_width = pointer.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                    this.persist_state(cx);
                    cx.notify();
                },
            ))
            .when(self.left_open, |row| {
                row.child(self.file_explorer(theme, window, cx)).child(
                    theme
                        .split_handle(gpui::Axis::Horizontal, SplitStyle::Line { dragging: false })
                        .id("left-divider")
                        .on_drag(LeftDrag, |_, _, _, cx| cx.new(|_| gpui::Empty)),
                )
            })
            .child(self.editor_area(theme, window, cx))
            .when(self.right_open, |row| {
                row.child(
                    theme
                        .split_handle(gpui::Axis::Horizontal, SplitStyle::Line { dragging: false })
                        .id("right-divider")
                        .on_drag(RightDrag, |_, _, _, cx| cx.new(|_| gpui::Empty)),
                )
                .child(self.inspector(theme, cx))
            })
            .into_any_element()
    }

    fn file_explorer(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let painter = self.painter;
        let header = shell::bar()
            .h(px(38.0))
            .gap(px(2.0))
            .px(px(10.0))
            .child(
                shell::icon(
                    theme,
                    painter,
                    "sidebar-open-vault",
                    glyph::FolderOpen,
                    false,
                )
                .id("sidebar-open-vault")
                .tooltip(shell::command_tip(
                    "Open vault",
                    "open-vault",
                    &self.hotkey_overrides,
                ))
                .on_click(cx.listener(|this, _, window, cx| this.open_vault_picker(window, cx))),
            )
            .child(
                shell::icon(theme, painter, "sidebar-new-note", glyph::SquarePen, false)
                    .id("sidebar-new-note")
                    .tooltip(shell::command_tip(
                        "New note",
                        "new-note",
                        &self.hotkey_overrides,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.add_note(cx))),
            )
            .child(
                shell::icon(
                    theme,
                    painter,
                    "sidebar-new-canvas",
                    glyph::SquareDashed,
                    false,
                )
                .id("sidebar-new-canvas")
                .tooltip(shell::command_tip(
                    "New canvas",
                    "new-canvas",
                    &self.hotkey_overrides,
                ))
                .on_click(cx.listener(|this, _, _, cx| this.create_canvas(cx))),
            )
            .child(
                shell::icon(
                    theme,
                    painter,
                    "sidebar-new-folder",
                    glyph::FolderPlus,
                    false,
                )
                .id("sidebar-new-folder")
                .tooltip(shell::command_tip(
                    "New folder",
                    "new-folder",
                    &self.hotkey_overrides,
                ))
                .on_click(cx.listener(|this, _, _, cx| this.add_folder(cx))),
            )
            .child(
                shell::icon(
                    theme,
                    painter,
                    "sidebar-sort",
                    glyph::ArrowUpNarrowWide,
                    self.sort_alpha,
                )
                .id("sidebar-sort")
                .tooltip(|window, cx| Tooltip::text("Sort alphabetically", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sort_alpha = !this.sort_alpha;
                    this.persist_state(cx);
                    cx.notify();
                })),
            )
            .child(
                shell::icon(
                    theme,
                    painter,
                    "sidebar-collapse",
                    glyph::ChevronsDownUp,
                    false,
                )
                .id("sidebar-collapse")
                .tooltip(|window, cx| Tooltip::text("Collapse all folders", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.expanded.clear();
                    this.persist_state(cx);
                    cx.notify();
                })),
            )
            .child(
                shell::icon(theme, painter, "sidebar-close", glyph::X, false)
                    .id("sidebar-close")
                    .tooltip(|window, cx| Tooltip::text("Close sidebar", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.left_open = false;
                        this.persist_state(cx);
                        cx.notify();
                    })),
            );

        let body = match self.left_view {
            LeftView::Files => self.files_tree(theme, window, cx),
            LeftView::Search => self.search_panel(theme, cx),
            LeftView::Bookmarks => self.bookmarks_panel(theme, cx),
            LeftView::Tags => self.tags_panel(theme, cx),
            LeftView::Calendar => crate::calendar_view::render(self, theme, cx),
            LeftView::Git => self.render_git_panel(theme, cx),
        };

        shell::side_pane(theme)
            .w(px(self.left_width))
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn files_tree(
        &self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.vault_path.is_none() {
            return stack::column()
                .flex_1()
                .min_h_0()
                .child(shell::hint(
                    theme,
                    "Open a vault folder to browse your Markdown files.",
                ))
                .into_any_element();
        }
        let rows = self.tree_rows();
        let view = cx.entity().downgrade();
        let row_height = px(shell::TREE_ROW);
        let list = ui::list::virtual_list(
            "bezel-file-tree",
            rows.len(),
            row_height,
            &self.file_list_scroll,
            {
                move |range, window, cx| {
                    let Some(view) = view.upgrade() else {
                        return Vec::new();
                    };
                    view.update(cx, |this, cx| {
                        let rows = this.tree_rows();
                        let focused = this.tree_focus.is_focused(window);
                        let active = this.active_note();
                        let theme = Theme::of(cx).clone();
                        range
                            .filter_map(|index| {
                                let entry = rows.get(index)?.clone();
                                let selected = match entry.kind {
                                    TreeKind::Note(note) => {
                                        active == Some(note) && this.attachment_preview.is_none()
                                    }
                                    TreeKind::Attachment(index) => {
                                        this.attachments.get(index).is_some_and(|a| {
                                            this.attachment_preview.as_ref() == Some(&a.path)
                                                || this
                                                    .canvas_pane
                                                    .as_ref()
                                                    .is_some_and(|pane| pane.path == a.path)
                                                || this
                                                    .base_pane
                                                    .as_ref()
                                                    .is_some_and(|pane| pane.path == a.path)
                                        })
                                    }
                                    TreeKind::Folder(_) => false,
                                };
                                let dirty = match entry.kind {
                                    TreeKind::Note(note) => this.dirty.contains(&note),
                                    TreeKind::Attachment(index) => {
                                        this.attachments.get(index).is_some_and(|a| {
                                            this.canvas_pane.as_ref().is_some_and(|pane| {
                                                pane.path == a.path && pane.dirty
                                            })
                                        })
                                    }
                                    TreeKind::Folder(_) => false,
                                };
                                let flagged = match entry.kind {
                                    TreeKind::Note(note) => {
                                        this.conflicts.contains(&note)
                                            || this.missing.contains(&note)
                                    }
                                    TreeKind::Folder(_) | TreeKind::Attachment(_) => false,
                                };
                                let bookmarked = match entry.kind {
                                    TreeKind::Note(note) => this.bookmarked.contains(&note),
                                    TreeKind::Folder(_) | TreeKind::Attachment(_) => false,
                                };
                                let id = match entry.kind {
                                    TreeKind::Folder(folder) => ("folder", folder),
                                    TreeKind::Note(note) => ("note", note),
                                    TreeKind::Attachment(index) => ("attachment", index),
                                };
                                let default_icon = match entry.kind {
                                    TreeKind::Folder(folder) => {
                                        if this.expanded.contains(&folder) {
                                            glyph::FolderOpen
                                        } else {
                                            glyph::FolderClosed
                                        }
                                    }
                                    TreeKind::Note(note) => {
                                        if this
                                            .notes
                                            .get(note)
                                            .and_then(|n| n.path.as_deref())
                                            .is_some_and(crate::excalidraw::is_drawing_path)
                                        {
                                            glyph::Pencil
                                        } else {
                                            glyph::FileText
                                        }
                                    }
                                    TreeKind::Attachment(index) => {
                                        use crate::attachments::Kind;
                                        match this.attachments.get(index).map(|a| a.kind) {
                                            Some(Kind::Canvas) => glyph::SquareDashed,
                                            Some(Kind::Base) => glyph::Table,
                                            Some(Kind::Image) => glyph::FileImage,
                                            Some(Kind::Pdf) => glyph::FileType,
                                            Some(Kind::Audio) => glyph::FileMusic,
                                            Some(Kind::Video) => glyph::FileVideoCamera,
                                            Some(Kind::Archive) => glyph::FileArchive,
                                            _ => glyph::File,
                                        }
                                    }
                                };
                                // Iconize: a custom Lucide glyph and/or
                                // colour for this path (own or inherited
                                // from a folder) replaces the default.
                                let entry_path: Option<PathBuf> = match entry.kind {
                                    TreeKind::Folder(folder) => {
                                        this.folders.get(folder).and_then(|f| f.path.clone())
                                    }
                                    TreeKind::Note(note) => {
                                        this.notes.get(note).and_then(|n| n.path.clone())
                                    }
                                    TreeKind::Attachment(index) => {
                                        this.attachments.get(index).map(|a| a.path.clone())
                                    }
                                };
                                let custom = this.resolved_icon(entry_path.as_deref());
                                let icon: Icon = match custom.icon.as_deref() {
                                    Some(name) => {
                                        let mut cache = this.icon_cache.borrow_mut();
                                        // Bounded: icon names come from
                                        // vault config, so a hostile or
                                        // huge iconize map must not grow
                                        // this for the process lifetime.
                                        // Clear-all costs one re-resolve.
                                        if cache.len() >= 512 && !cache.contains_key(name) {
                                            cache.clear();
                                        }
                                        cache
                                            .entry(name.to_string())
                                            .or_insert_with(|| Icon::named(name))
                                            .clone()
                                            .unwrap_or_else(|| Icon::glyph(default_icon))
                                    }
                                    None => Icon::glyph(default_icon),
                                };
                                let custom_color =
                                    custom.color.as_deref().and_then(crate::themes::parse_hex);
                                let menu_key = match entry.kind {
                                    TreeKind::Folder(folder) => ExplorerMenu::Folder(folder),
                                    TreeKind::Note(note) => ExplorerMenu::Note(note),
                                    TreeKind::Attachment(index) => ExplorerMenu::Attachment(index),
                                };
                                let git_status = match entry.kind {
                                    TreeKind::Note(note) => this.git_status_for_note(note),
                                    TreeKind::Folder(folder) => this.git_status_for_folder(folder),
                                    TreeKind::Attachment(index) => {
                                        this.git_status_for_attachment(index)
                                    }
                                };
                                let git_color = git_status
                                    .map(|(status, _)| this.git_status_color(&theme, status));
                                let label_color = if let Some(color) = custom_color {
                                    color
                                } else if selected {
                                    theme.text
                                } else if let Some(color) = git_color {
                                    color
                                } else {
                                    theme.text_muted
                                };
                                let icon_color = if let Some(color) = custom_color {
                                    color
                                } else if selected {
                                    theme.text
                                } else if let Some(color) = git_color {
                                    color
                                } else {
                                    theme.text_muted
                                };
                                let row = tree::tree_row(
                                    &theme,
                                    &entry.row,
                                    RowSelection::new(selected, focused),
                                    index == this.tree_cursor,
                                )
                                .id(id)
                                .h(px(shell::TREE_ROW))
                                .gap(px(8.0))
                                .on_secondary_press(cx.listener(
                                    move |this, position: &Point<gpui::Pixels>, window, cx| {
                                        let items = this.explorer_menu_items(menu_key);
                                        this.explorer_menu.open(
                                            menu_key,
                                            Place::At(*position),
                                            items,
                                            move |this, path, window, cx| {
                                                this.handle_explorer_menu(
                                                    menu_key, path, window, cx,
                                                );
                                            },
                                            window,
                                            cx,
                                        );
                                    },
                                ))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.tree_click(index, window, cx)
                                }))
                                .child(theme.icon(icon).size(px(14.0)).text_color(icon_color))
                                .child(
                                    gpui::div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_color(label_color)
                                        .child(entry.label.clone()),
                                )
                                .when_some(git_status, |row, (status, staged)| {
                                    row.child(
                                        gpui::div()
                                            .text_size(px(10.0))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(git_color.unwrap_or(theme.text_faint))
                                            .child(Self::git_status_label(status, staged)),
                                    )
                                })
                                .when(bookmarked, |row| {
                                    row.child(
                                        theme
                                            .icon(glyph::Bookmark)
                                            .size(px(12.0))
                                            .text_color(theme.text_faint),
                                    )
                                })
                                .when(flagged, |row| {
                                    row.child(
                                        gpui::div()
                                            .text_size(px(11.0))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme.warning)
                                            .child("!"),
                                    )
                                })
                                .when(dirty, |row| {
                                    row.child(
                                        theme
                                            .icon(glyph::Circle)
                                            .size(px(6.0))
                                            .text_color(theme.text_faint),
                                    )
                                });
                                let row = row.children(this.explorer_menu.render_for(
                                    &menu_key,
                                    SharedString::from(format!("explorer-menu-{index}")),
                                    |this| &mut this.explorer_menu,
                                    window,
                                    cx,
                                ));
                                Some(row.into_any_element())
                            })
                            .collect::<Vec<_>>()
                    })
                }
            },
        );

        stack::column()
            .flex_1()
            .min_h_0()
            .key_context(tree::KEY_CONTEXT)
            .track_focus(&self.tree_focus)
            .on_action(cx.listener(|this, _: &tree::SelectPrevious, _, cx| {
                this.tree_step(Direction::Up, cx)
            }))
            .on_action(
                cx.listener(|this, _: &tree::SelectNext, _, cx| {
                    this.tree_step(Direction::Down, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &tree::Collapse, _, cx| this.tree_step(Direction::Left, cx)),
            )
            .on_action(
                cx.listener(|this, _: &tree::Expand, _, cx| this.tree_step(Direction::Right, cx)),
            )
            .child(
                gpui::div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .p(px(6.0))
                    .child(list),
            )
            .into_any_element()
    }

    /// Ranked search panel (Ctrl+Shift+F): BM25 results with
    /// highlighted snippets, keyboard cursor (↑/↓, Enter opens),
    /// context/sort toggles persisted in the global state. Query
    /// syntax is Obsidian's — see `search.rs`.
    fn search_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let field = stack::column()
            .flex_none()
            .px(px(10.0))
            .pt(px(8.0))
            .pb(px(6.0))
            .child(self.search.clone());

        if self.filter.trim().is_empty() {
            return stack::column()
                .flex_1()
                .min_h_0()
                .child(field)
                .child(shell::hint(
                    theme,
                    "Search titles and text across the vault, PDFs included. \
                     Operators: path: file: tag: line: section: task: task-todo: \
                     task-done: /regex/ -exclude OR \"exact phrase\" [property:value].",
                ))
                .into_any_element();
        }

        let results = self.search_results();
        let (count_label, body): (String, AnyElement) = match results {
            Err(error) => (
                "Invalid query".to_string(),
                shell::hint(theme, error).into_any_element(),
            ),
            Ok(results) if results.is_empty() => (
                "0 results".to_string(),
                theme
                    .empty_state(glyph::Search, "No matches", "Try a different word.")
                    .into_any_element(),
            ),
            Ok(results) => {
                let count = results.len();
                let cursor = self.search_cursor.min(count - 1);
                let show_context = self.settings.search_show_context;
                let rows = stack::column()
                    .gap(px(1.0))
                    .children(results.into_iter().enumerate().map(|(row, (hit, target))| {
                        let folder = hit
                            .rel_path
                            .rsplit_once('/')
                            .map(|(dir, _)| dir.to_string())
                            .unwrap_or_else(|| "Vault root".into());
                        let meta = match hit.match_count {
                            0 => folder,
                            1 => format!("{folder} · 1 match"),
                            count => format!("{folder} · {count} matches"),
                        };
                        let mut item = shell::item(theme, ("result", row))
                            .flex_col()
                            .items_start()
                            .gap(px(2.0))
                            .px(px(8.0))
                            .py(px(6.0))
                            .when(row == cursor, |item| item.bg(theme.element_hover))
                            .child(
                                stack::row()
                                    .gap(px(6.0))
                                    .items_center()
                                    .child(
                                        theme
                                            .icon(match hit.kind {
                                                crate::search::DocKind::Pdf => glyph::FileText,
                                                crate::search::DocKind::Note => glyph::File,
                                            })
                                            .size(px(13.0))
                                            .text_color(theme.text_faint),
                                    )
                                    .child(highlighted_text(
                                        theme,
                                        &hit.title,
                                        &hit.title_ranges,
                                        TextStyle::Callout,
                                        theme.text,
                                    )),
                            )
                            .child(shell::text(TextStyle::Caption2, theme.text_faint, meta));
                        if show_context {
                            for snippet in &hit.snippets {
                                item = item.child(gpui::div().w_full().pl(px(19.0)).child(
                                    highlighted_text(
                                        theme,
                                        &snippet.text,
                                        &snippet.ranges,
                                        TextStyle::Caption,
                                        theme.text_muted,
                                    ),
                                ));
                            }
                        }
                        item.on_click(cx.listener(move |this, _, _, cx| {
                            this.open_search_target(target.clone(), cx)
                        }))
                    }))
                    // The engine caps at 200 hits (the scenario audit's
                    // painted-row cap); say so instead of implying these
                    // are all the matches there are.
                    .when(count >= 200, |col| {
                        col.child(shell::hint(
                            theme,
                            "Showing the top 200 matches — refine the search if yours is missing.",
                        ))
                    });
                (
                    format!("{count} result{}", if count == 1 { "" } else { "s" }),
                    rows.into_any_element(),
                )
            }
        };

        let header = stack::row()
            .flex_none()
            .items_center()
            .px(px(10.0))
            .pb(px(4.0))
            .child(shell::text(
                TextStyle::Caption2,
                theme.text_faint,
                count_label,
            ))
            .child(shell::spacer())
            .child(
                shell::icon(
                    theme,
                    self.painter,
                    "search-context-toggle",
                    glyph::FileText,
                    self.settings.search_show_context,
                )
                .id("search-context-toggle")
                .tooltip(|window, cx| Tooltip::text("Show context", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_search_context(cx))),
            )
            .child(
                shell::icon(
                    theme,
                    self.painter,
                    "search-sort-toggle",
                    glyph::ArrowUpNarrowWide,
                    self.settings.search_sort_title,
                )
                .id("search-sort-toggle")
                .tooltip(|window, cx| Tooltip::text("Sort by title (off: relevance)", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_search_sort(cx))),
            );

        stack::column()
            .flex_1()
            .min_h_0()
            .child(field)
            .child(header)
            .child(
                scroll::pane("bezel-search-results", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .px(px(6.0))
                    .pb(px(6.0))
                    .child(body),
            )
            .into_any_element()
    }

    fn bookmarks_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut notes: Vec<usize> = self
            .bookmarked
            .iter()
            .copied()
            .filter(|n| *n < self.notes.len())
            .collect();
        notes.sort_by(|a, b| {
            self.notes[*a]
                .title
                .to_lowercase()
                .cmp(&self.notes[*b].title.to_lowercase())
        });

        if notes.is_empty() {
            return stack::column()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .child(theme.empty_state(
                    glyph::Bookmark,
                    "No bookmarks",
                    "Right-click a note and choose Bookmark.",
                ))
                .into_any_element();
        }

        stack::column()
            .flex_1()
            .min_h_0()
            .child(
                scroll::pane("bezel-bookmarks", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .p(px(6.0))
                    .child(
                        stack::column()
                            .gap(px(1.0))
                            .children(notes.into_iter().map(|note| {
                                let active = self.tabs.active() == Some(&note);
                                shell::item(theme, ("bookmark", note))
                                    .h(px(shell::TREE_ROW))
                                    .gap(px(8.0))
                                    .px(px(8.0))
                                    .child(theme.icon(glyph::Bookmark).size(px(14.0)).text_color(
                                        if active { theme.text } else { theme.text_muted },
                                    ))
                                    .child(shell::line(self.notes[note].title.clone()))
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.show(note, cx)),
                                    )
                            })),
                    ),
            )
            .into_any_element()
    }

    /// An image attachment previewed in the editor area: the picture at
    /// its natural size (capped to the pane), its name and path, and the
    /// way out — back to the note, or into the default application.
    fn render_attachment_preview(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(path) = self.attachment_preview.clone() else {
            return gpui::div().into_any_element();
        };
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("attachment")
            .to_string();
        let kind = crate::attachments::classify(&path);
        let exists = path.is_file();
        let open_path = path.clone();
        let body: AnyElement = if exists && kind == crate::attachments::Kind::Pdf {
            // PDFs preview as their extracted text (the same text
            // search indexes); the button above opens the real file.
            let rel = crate::search::rel_path(self.vault_path.as_deref(), &path);
            let text = self
                .search_engine
                .borrow()
                .cached_pdf_text(&rel)
                .filter(|text| !text.trim().is_empty())
                .or_else(|| crate::pdf_text::extract(&path));
            match text {
                Some(text) => scroll::pane("attachment-preview-scroll", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(
                        gpui::div()
                            .max_w(px(760.0))
                            .mx_auto()
                            .p(px(24.0))
                            .text_color(theme.text)
                            .text_size(px(13.0))
                            .child(text),
                    )
                    .into_any_element(),
                None => stack::column()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(theme.empty_state(
                        glyph::FileText,
                        "No extractable text",
                        "This PDF may be scanned images or encrypted. Open it in the default app to read it.",
                    ))
                    .into_any_element(),
            }
        } else if exists {
            scroll::pane("attachment-preview-scroll", Axes::Both)
                .flex_1()
                .min_h_0()
                .child(
                    gpui::div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(24.0))
                        .child(
                            gpui::img(path.clone())
                                .max_w(px(1100.0))
                                .object_fit(gpui::ObjectFit::Contain),
                        ),
                )
                .into_any_element()
        } else {
            stack::column()
                .flex_1()
                .items_center()
                .justify_center()
                .child(theme.empty_state(
                    glyph::FileImage,
                    "File not found",
                    "This attachment is no longer on disk.",
                ))
                .into_any_element()
        };
        shell::page(theme)
            .child(
                shell::bar()
                    .h(px(36.0))
                    .gap(px(8.0))
                    .px(px(8.0))
                    .child(
                        shell::icon(
                            theme,
                            self.painter,
                            "attachment-preview-back",
                            glyph::ChevronLeft,
                            false,
                        )
                        .id("attachment-preview-back")
                        .tooltip(|window, cx| Tooltip::text("Back to note", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| this.close_attachment_preview(cx))),
                    )
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .child(
                                gpui::div()
                                    .text_color(theme.text)
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(name),
                            )
                            .child(
                                gpui::div()
                                    .text_color(theme.text_muted)
                                    .text_size(px(11.0))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(format!("{} — {}", kind.label(), path.display())),
                            ),
                    )
                    .child(
                        theme
                            .button("Open in default app", ButtonStyle::Secondary, None)
                            .id("attachment-preview-open")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_path_in_default_app(&open_path, cx)
                            })),
                    ),
            )
            .child(body)
            .into_any_element()
    }

    fn editor_nav(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let back = self.history_at > 0;
        let forward = self.history_at + 1 < self.history.len();
        let source = self
            .active_open()
            .map(|open| open.editor.read(cx).mode() == Mode::Source)
            .unwrap_or(false);
        let painter = self.painter;

        let more_button = ContextMenu::trigger(
            shell::icon(
                theme,
                painter,
                "editor-more",
                glyph::EllipsisVertical,
                false,
            )
            .id("editor-more")
            .tooltip(|window, cx| Tooltip::text("More options", window, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                ContextMenu::toggle(
                    this,
                    |this: &mut NotesApp| &mut this.editor_menu,
                    (),
                    Place::BelowEnd,
                    |this, _, cx| {
                        (
                            this.editor_menu_items(cx),
                            move |this: &mut NotesApp, path: &[usize], window, cx| {
                                this.handle_editor_menu(path, window, cx);
                            },
                        )
                    },
                    window,
                    cx,
                );
            })),
            |this: &mut NotesApp| &mut this.editor_menu,
            (),
            cx,
        );

        let kanban_toggle = self
            .kanban_active()
            .then(|| crate::kanban::nav_toggle(self, theme, cx));
        let more = gpui::div()
            .relative()
            .child(more_button)
            .children(self.editor_menu.render_for(
                &(),
                "editor-more-menu",
                |this: &mut NotesApp| &mut this.editor_menu,
                window,
                cx,
            ));

        shell::bar()
            .h(px(36.0))
            .gap(px(2.0))
            .px(px(8.0))
            .child(
                shell::icon(theme, painter, "history-back", glyph::ArrowLeft, back)
                    .id("history-back")
                    .tooltip(shell::command_tip(
                        "Navigate back",
                        "go-back",
                        &self.hotkey_overrides,
                    ))
                    .when(back, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.back(cx)))
                    }),
            )
            .child(
                shell::icon(
                    theme,
                    painter,
                    "history-forward",
                    glyph::ArrowRight,
                    forward,
                )
                .id("history-forward")
                .tooltip(shell::command_tip(
                    "Navigate forward",
                    "go-forward",
                    &self.hotkey_overrides,
                ))
                .when(forward, |button| {
                    button.on_click(cx.listener(|this, _, _, cx| this.forward(cx)))
                }),
            )
            .child(shell::spacer())
            .child(
                shell::icon(
                    theme,
                    painter,
                    "tab-local-graph",
                    glyph::GitGraph,
                    matches!(
                        self.graph.as_ref().map(|state| state.mode),
                        Some(crate::graph_view::GraphMode::Local)
                    ),
                )
                .id("tab-local-graph")
                .tooltip(shell::command_tip(
                    "Local graph",
                    "graph-local",
                    &self.hotkey_overrides,
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_graph(crate::graph_view::GraphMode::Local, cx)
                })),
            )
            .child(
                shell::icon(theme, painter, "tab-source", glyph::Code, source)
                    .id("tab-source")
                    .tooltip(shell::command_tip(
                        "Toggle source/reading view",
                        "toggle-source-mode",
                        &self.hotkey_overrides,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_source(cx))),
            )
            .children(kanban_toggle)
            .child(more)
            .into_any_element()
    }

    fn editor_area(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.canvas_pane.is_some() {
            return crate::canvas_pane::render(self, theme, window, cx);
        }
        if self.drawing_pane.is_some() {
            return crate::excalidraw::render(self, theme, window, cx);
        }
        if self.kanban_showing() {
            return crate::kanban::render(self, theme, window, cx);
        }
        if self.base_pane.is_some() {
            return crate::bases::render(self, theme, window, cx);
        }
        if self.graph.is_some() {
            return crate::graph_view::render(self, theme, window, cx);
        }
        if self.git_panel.diff.is_some() {
            return self.render_git_diff(theme, cx);
        }
        if self.history_tab_active && self.version_history.is_some() {
            return self.render_version_history(theme, window, cx);
        }
        if self.attachment_preview.is_some() {
            return self.render_attachment_preview(theme, cx);
        }
        let find_bar = (self.find.open && self.find.note == self.active_note())
            .then(|| crate::find_replace::render_bar(self, theme, cx));
        let Some(split) = &self.split else {
            let banner = self
                .active_note()
                .and_then(|note| self.conflict_banner(theme, note, cx));
            return shell::page(theme)
                .child(self.editor_nav(theme, window, cx))
                .when_some(banner, |page, banner| page.child(banner))
                .when_some(find_bar, |page, bar| page.child(bar))
                .child(self.document(theme, self.active_note(), false, cx))
                .into_any_element();
        };
        // Bezel's Split: draggable divider, host owns + persists the
        // ratio (write-through on every drag step). In a compact
        // window it collapses to the focused pane by itself.
        let (first, second) = self.visual_strips();
        let second = second.unwrap_or_default();
        let axis = split.axis;
        let ratio = split.ratio;
        let focused_second = split.focused_second;
        let handle = cx.entity().downgrade();
        let split = match axis {
            crate::layout::SplitAxis::Right => ui::split::Split::horizontal(
                "editor-split",
                self.pane_area(theme, window, cx, &first, false),
                self.pane_area(theme, window, cx, &second, true),
            ),
            crate::layout::SplitAxis::Down => ui::split::Split::vertical(
                "editor-split",
                self.pane_area(theme, window, cx, &first, false),
                self.pane_area(theme, window, cx, &second, true),
            ),
        }
        .ratio(ratio)
        .min(px(220.0))
        .compact(if focused_second {
            ui::split::Pane::Second
        } else {
            ui::split::Pane::First
        })
        .on_resize(move |ratio, _window, cx| {
            let ratio = crate::layout::clamp_ratio(*ratio);
            handle
                .update(cx, |this, cx| {
                    if let Some(split) = &mut this.split
                        && (split.ratio - ratio).abs() > 0.0005
                    {
                        split.ratio = ratio;
                        this.persist_state(cx);
                        cx.notify();
                    }
                })
                .ok();
        });
        gpui::div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .when_some(find_bar, |page, bar| page.child(bar))
            .child(split)
            .into_any_element()
    }

    /// One split pane: its own tab strip + close-pane button, the
    /// editor nav when focused, and its active note's document.
    /// Clicking anywhere in the unfocused pane focuses it.
    fn pane_area(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
        strip: &Strip<usize>,
        visual_second: bool,
    ) -> AnyElement {
        let focused = self
            .split
            .as_ref()
            .is_some_and(|split| split.focused_second == visual_second);
        let pane = usize::from(visual_second);
        let header = stack::row()
            .flex_none()
            .w_full()
            .h(px(40.0))
            .items_center()
            .gap(px(2.0))
            .px(px(6.0))
            .bg(theme.sidebar_bg())
            .child(self.tab_strip(theme, cx, strip, focused, visual_second))
            .child(shell::spacer())
            .child(
                shell::icon(
                    theme,
                    self.painter,
                    SharedString::from(format!("close-pane-{pane}")),
                    glyph::X,
                    false,
                )
                .flex_none()
                .id(SharedString::from(format!("close-pane-{pane}")))
                .tooltip(|window, cx| Tooltip::text("Close pane", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.close_pane_at(visual_second, cx))),
            );
        let note = strip.active().copied();
        let banner = if focused {
            note.and_then(|note| self.conflict_banner(theme, note, cx))
        } else {
            None
        };
        let body = gpui::div()
            .id(SharedString::from(format!("pane-body-{pane}")))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .when(!focused, |body| {
                body.on_click(cx.listener(move |this, _, _, cx| this.focus_pane(visual_second, cx)))
            })
            .when(focused, |body| {
                body.child(self.editor_nav(theme, window, cx))
            })
            .when_some(banner, |body, banner| body.child(banner))
            .child(self.document(theme, note, !focused, cx));
        gpui::div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme.content_bg())
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// A note's document. `alt_editor` paints the duplicate editor
    /// (same note in front of both panes; see `ensure_split_editor`).
    fn document(
        &self,
        theme: &Theme,
        note: Option<usize>,
        alt_editor: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(note) = note else {
            return self.empty_state(theme, cx);
        };
        let open = if alt_editor
            && let Some((cached, open)) = &self.split_editor
            && *cached == note
        {
            Some(open)
        } else {
            self.open.get(&note)
        };
        let Some(open) = open else {
            return self.empty_state(theme, cx);
        };
        let content = stack::column()
            .w_full()
            .pt(px(16.0))
            .pb(px(120.0))
            .child(open.editor.clone());
        let content = if self.readable_line_length {
            content
                .max_w(px(self.custom_theme.line_width))
                .mx_auto()
                .px(px(34.0))
        } else {
            content.px(px(24.0))
        };
        let pane = scroll::pane(
            SharedString::from(format!(
                "bezel-note-body-{}",
                if alt_editor { "alt" } else { "main" }
            )),
            Axes::Vertical,
        )
        .flex_1()
        .min_h_0()
        .track_scroll(&open.scroll)
        .child(content);
        // Large-note mode banner (Wave 6.5): above the scroll pane so
        // it stays put, in both single and split panes via this one
        // hook. `None` for ordinary notes.
        match crate::large_note::banner(self, note, theme) {
            Some(banner) => gpui::div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(banner)
                .child(pane)
                .into_any_element(),
            None => pane.into_any_element(),
        }
    }

    /// The workspace switcher overlay: save the live layout under a
    /// name, load or delete a saved one. Same scrim pattern as the
    /// command palette / template picker.
    fn render_workspace_switcher(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut list = stack::column().gap(px(4.0));
        if self.workspaces.is_empty() {
            list = list.child(
                gpui::div()
                    .py(px(12.0))
                    .text_size(px(13.0))
                    .text_color(theme.text_muted)
                    .child("No saved workspaces yet. Name this layout and save it."),
            );
        }
        for workspace in &self.workspaces {
            let name = workspace.name.clone();
            let load_name = name.clone();
            let delete_name = name.clone();
            let layout = &workspace.layout;
            let summary = if layout.is_split() {
                format!(
                    "Split {} · {} + {} tabs",
                    layout.axis.as_str(),
                    layout.first.tabs.len(),
                    layout
                        .second
                        .as_ref()
                        .map(|pane| pane.tabs.len())
                        .unwrap_or(0)
                )
            } else {
                format!("{} tabs", layout.first.tabs.len())
            };
            let active = self.active_workspace.as_deref() == Some(name.as_str());
            let hover = theme.element_hover;
            list = list.child(
                stack::row()
                    .id(SharedString::from(format!("workspace-row-{name}")))
                    .w_full()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(if active {
                        theme.accent
                    } else {
                        theme.border_faint
                    })
                    .hover(move |style| style.bg(hover))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.load_workspace(&load_name, cx)),
                    )
                    .child(
                        ui::icons::icon(glyph::LayoutGrid)
                            .size(px(15.0))
                            .text_color(theme.text_muted),
                    )
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.0))
                            .child(
                                gpui::div()
                                    .text_size(px(13.0))
                                    .text_color(theme.text)
                                    .child(name),
                            )
                            .child(
                                gpui::div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_faint)
                                    .child(summary),
                            ),
                    )
                    .child(
                        shell::icon(
                            theme,
                            self.painter,
                            SharedString::from(format!("workspace-delete-{delete_name}")),
                            glyph::Trash,
                            false,
                        )
                        .id(SharedString::from(format!(
                            "workspace-delete-{delete_name}"
                        )))
                        .tooltip(|window, cx| Tooltip::text("Delete workspace", window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.delete_workspace(&delete_name, cx);
                        })),
                    ),
            );
        }
        gpui::div()
            .id("workspace-switcher-overlay")
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(96.0))
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_workspace_switcher(cx)),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                stack::column()
                    .w(px(480.0))
                    .max_w(px(560.0))
                    .gap(px(10.0))
                    .p(px(16.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border_faint)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        stack::row()
                            .w_full()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                gpui::div()
                                    .flex_1()
                                    .text_size(px(15.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child("Workspaces"),
                            )
                            .child(
                                shell::icon(
                                    theme,
                                    self.painter,
                                    "workspace-switcher-close",
                                    glyph::X,
                                    false,
                                )
                                .id("workspace-switcher-close")
                                .tooltip(|window, cx| {
                                    Tooltip::text("Close workspace switcher", window, cx)
                                })
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.close_workspace_switcher(cx)),
                                ),
                            ),
                    )
                    .child(list)
                    .child(
                        stack::row()
                            .w_full()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                gpui::div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.workspace_name_field.clone()),
                            )
                            .child(
                                theme
                                    .button("Save current layout", ButtonStyle::Prominent, None)
                                    .id("workspace-save")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.save_workspace(cx)),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn empty_state(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        // An open-but-empty vault is not "no vault open" (scenario audit).
        let (title, body) = if self.vault_path.is_none() {
            (
                "No vault open",
                "Open a folder to load your Markdown vault.",
            )
        } else if self.notes.is_empty() {
            (
                "This vault is empty",
                "Create your first note to get started.",
            )
        } else {
            (
                "No note open",
                "Pick a note from the explorer, or create a new one.",
            )
        };
        stack::column()
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(24.0))
            .child(theme.empty_state(glyph::FolderOpen, title, body))
            .child(
                stack::row()
                    .gap(px(8.0))
                    .pt(px(8.0))
                    .child(
                        theme
                            .button("New note", ButtonStyle::Prominent, None)
                            .id("empty-new-note")
                            .on_click(cx.listener(|this, _, _, cx| this.add_note(cx))),
                    )
                    .child(
                        theme
                            .button("Open vault", ButtonStyle::Secondary, None)
                            .id("empty-open-vault")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_vault_picker(window, cx)
                            })),
                    )
                    .child(
                        theme
                            .button("Quick switcher", ButtonStyle::Secondary, None)
                            .id("empty-quick-switch")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.focus_search(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn inspector(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let note = self.active_note();
        let painter = self.painter;
        // Responsive tab bar: labelled tabs when they fit, icon-only
        // (with tooltips) at narrow widths such as the 250px default,
        // where four labels + close squeezed past the pane edge.
        let icon_only = inspector_icon_only(self.right_width);
        let tabs: [(RightTab, &'static str, &'static str, &'static [u8]); 4] = [
            (
                RightTab::Outline,
                "Outline",
                "inspector-outline",
                glyph::ListTree,
            ),
            (
                RightTab::Backlinks,
                "Backlinks",
                "inspector-backlinks",
                glyph::Link2,
            ),
            (
                RightTab::Links,
                "Links",
                "inspector-links",
                glyph::ArrowRight,
            ),
            (
                RightTab::Properties,
                "Properties",
                "inspector-properties",
                glyph::Settings2,
            ),
        ];
        let mut tab_bar = theme
            .tab_bar()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .border_b_0();
        for (tab, label, id, icon) in tabs {
            let active = self.right_tab == tab;
            tab_bar = if icon_only {
                tab_bar.child(
                    shell::icon(theme, painter, id, icon, active)
                        .id(id)
                        .flex_none()
                        .tooltip(move |window, cx| Tooltip::text(label, window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.right_tab = tab;
                            this.persist_state(cx);
                            cx.notify();
                        })),
                )
            } else {
                tab_bar.child(theme.tab(label, active).id(id).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.right_tab = tab;
                        this.persist_state(cx);
                        cx.notify();
                    },
                )))
            };
        }
        let tabs_row = shell::bar().h(px(38.0)).px(px(8.0)).child(tab_bar).child(
            shell::icon(theme, painter, "inspector-close", glyph::X, false)
                .id("inspector-close")
                .flex_none()
                .tooltip(|window, cx| Tooltip::text("Close right sidebar", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.right_open = false;
                    this.persist_state(cx);
                    cx.notify();
                })),
        );

        let body = match note {
            None => shell::hint(theme, "Open a note to see its outline.").into_any_element(),
            Some(note) => match self.right_tab {
                RightTab::Outline => self.outline_panel(note, theme, cx),
                RightTab::Backlinks => self.backlinks_panel(note, theme, cx),
                RightTab::Links => self.links_panel(note, theme, cx),
                RightTab::Properties => self.properties_panel(note, theme, cx),
            },
        };

        shell::side_pane(theme)
            .w(px(self.right_width))
            .border_l_1()
            .border_color(theme.border_faint)
            .child(tabs_row)
            .child(
                scroll::pane("bezel-inspector-body", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .p(px(6.0))
                    .child(body),
            )
            .into_any_element()
    }

    fn outline_panel(&self, note: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let headings = self.outline(note, cx);
        if headings.is_empty() {
            return shell::hint(theme, "This note has no headings.").into_any_element();
        }
        stack::column()
            .gap(px(1.0))
            .children(headings.into_iter().map(|(block, level, text)| {
                let is_first = level == 1;
                theme
                    .nav_row(
                        None,
                        text,
                        RowSelection::None,
                        motion::Fade::new(self.painter, format!("outline-{block}")),
                    )
                    .id(("outline", block))
                    .h(px(26.0))
                    .pl(px(8.0 + level.saturating_sub(1) as f32 * 13.0))
                    .pr(px(8.0))
                    .text_style(match level {
                        1 => TextStyle::Subheadline,
                        _ => TextStyle::Callout,
                    })
                    .text_color(theme.text)
                    .when_some(Some(is_first), |row, _| {
                        row.child(
                            gpui::div()
                                .w_full()
                                .h(px(20.0))
                                .rounded(px(4.0))
                                .bg(theme.surface_raised)
                                .border_1()
                                .border_color(theme.border_faint),
                        )
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.jump_to(block, window, cx)),
                    )
            }))
            .into_any_element()
    }

    fn backlinks_panel(&self, note: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let links = self.backlinks(note);
        if links.is_empty() {
            return shell::hint(theme, "No backlinks to this note.").into_any_element();
        }
        stack::column()
            .gap(px(1.0))
            .children(links.into_iter().map(|link| {
                let link_title = self.notes[link].title.clone();
                let preview = self.notes[link]
                    .source
                    .lines()
                    .next()
                    .map(|l| l.trim())
                    .unwrap_or_default()
                    .chars()
                    .take(40)
                    .collect::<String>();
                theme
                    .nav_row(
                        Some(Icon::glyph(glyph::Link2)),
                        format!("{} (in {})", link_title, preview),
                        RowSelection::None,
                        motion::Fade::new(self.painter, format!("backlink-{link}")),
                    )
                    .id(("backlink", link))
                    .h(px(30.0))
                    .on_click(cx.listener(move |this, _, _, cx| this.show(link, cx)))
            }))
            .into_any_element()
    }

    // ---- links pane -------------------------------------------------------
    //
    // Outgoing links of the current note (grouped, unresolved ones
    // offering creation) and unlinked mentions of it elsewhere, each
    // with a one-click linkify. The pure half is `crate::links_pane`;
    // this is the data assembly, the painting (the inspector's
    // existing scroll pane and shell rows, as the backlinks/tags
    // panes use), and the writes.

    /// `#tag` rows for the editor's tag menu: the vault's tags from
    /// the same per-note lists the Tags pane paints, ranked by
    /// `crate::links_pane::tag_suggestions`.
    pub(crate) fn tag_suggestions(&self, query: &str) -> Vec<editor::TagSuggestion> {
        let mut per_note = self.note_tags();
        // The tag being typed is already in the active note's live
        // text, so its own list holds the partial (`#proj` while
        // typing toward `#project`): drop that one entry, or the
        // menu would offer the partial itself as the top row.
        let partial = query.trim().trim_start_matches('#');
        if !partial.is_empty()
            && let Some(active) = self.active_note()
            && let Some(tags) = per_note.get_mut(active)
        {
            tags.retain(|tag| !tag.eq_ignore_ascii_case(partial));
        }
        crate::links_pane::tag_suggestions(query, &per_note, 50)
            .into_iter()
            .map(|row| editor::TagSuggestion {
                label: format!("#{}", row.tag).into(),
                description: Some(
                    if row.count == 1 {
                        "1 note".to_string()
                    } else {
                        format!("{} notes", row.count)
                    }
                    .into(),
                ),
                tag: row.tag,
            })
            .collect()
    }

    /// A note's frontmatter aliases: the index's parse, plus the
    /// live frontmatter's, so an unsaved alias counts too.
    fn note_aliases(&self, note: usize) -> Vec<String> {
        let mut aliases: Vec<String> = Vec::new();
        if let Some(current) = self.notes.get(note) {
            if let Some(path) = &current.path
                && let Some(entry) = self.index.get(path)
            {
                aliases.extend(entry.aliases.iter().cloned());
            }
            if let Some(raw) = &current.frontmatter {
                aliases.extend(crate::vault_index::parse_frontmatter_fields(raw).1);
            }
        }
        aliases
    }

    /// The Links pane's rows for `note`, from the cache when nothing
    /// they depend on has moved (see [`LinksCacheKey`]).
    fn links_data(&self, note: usize) -> LinksData {
        let Some(current) = self.notes.get(note) else {
            return LinksData::default();
        };
        let key = LinksCacheKey {
            note,
            title: current.title.clone(),
            aliases: self.note_aliases(note),
            source_hash: crate::watcher::content_hash(current.source.as_bytes()),
            index_revision: self.index.revision(),
            index_building: self.index_building,
            notes: self
                .notes
                .iter()
                .map(|note| (note.title.clone(), note.path.clone()))
                .collect(),
            live: self
                .notes
                .iter()
                .enumerate()
                .filter(|(index, note)| {
                    self.open.contains_key(index)
                        || self.dirty.contains(index)
                        || note.path.is_none()
                })
                .map(|(index, note)| (index, crate::watcher::content_hash(note.source.as_bytes())))
                .collect(),
        };
        if let Some(cache) = self.links_cache.borrow().as_ref()
            && cache.key == key
        {
            return cache.data.clone();
        }
        let data = self.compute_links_data(note, &key.aliases);
        *self.links_cache.borrow_mut() = Some(LinksCache {
            key,
            data: data.clone(),
        });
        data
    }

    fn compute_links_data(&self, note: usize, aliases: &[String]) -> LinksData {
        use crate::links_pane;

        let Some(current) = self.notes.get(note) else {
            return LinksData::default();
        };
        let candidates = self.wikilink_candidates();
        let current_dir = candidates
            .get(note)
            .and_then(|candidate| candidate.relative.as_deref())
            .map(|relative| {
                relative
                    .rsplit_once('/')
                    .map_or("", |(dir, _)| dir)
                    .to_string()
            });
        let outgoing = links_pane::outgoing(&current.source, &candidates, current_dir.as_deref());

        // Unlinked mentions: the index's bodies for notes at rest,
        // live buffers for open/dirty/file-less ones — the same
        // override rule search and the Tags pane use.
        let names = links_pane::mention_names(&current.title, aliases);
        let mut mentions: Vec<MentionRow> = Vec::new();
        for (index, other) in self.notes.iter().enumerate() {
            if index == note {
                continue;
            }
            let live = self.open.contains_key(&index)
                || self.dirty.contains(&index)
                || other.path.is_none();
            let body: &str = if live {
                &other.source
            } else if let Some(entry) = other.path.as_deref().and_then(|path| self.index.get(path))
            {
                &entry.body
            } else if !other.source.is_empty() {
                &other.source
            } else {
                continue;
            };
            mentions.extend(
                links_pane::find_mentions(body, &names)
                    .into_iter()
                    .map(|mention| MentionRow {
                        source: index,
                        mention,
                    }),
            );
        }
        mentions.sort_by(|a, b| {
            self.notes[a.source]
                .title
                .to_lowercase()
                .cmp(&self.notes[b.source].title.to_lowercase())
                .then_with(|| a.mention.start.cmp(&b.mention.start))
        });
        let mentions_total = mentions.len();
        // A pane, not a report: cap the rows painted per frame. The
        // total is shown, and linkifying works through the list.
        mentions.truncate(200);
        LinksData {
            outgoing,
            mentions,
            mentions_total,
        }
    }

    fn links_panel(&self, note: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::links_pane::OutgoingKind;

        let data = self.links_data(note);
        let header = |label: &str, count: usize| {
            stack::row()
                .items_center()
                .gap(px(6.0))
                .px(px(6.0))
                .pt(px(8.0))
                .pb(px(4.0))
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text,
                    label.to_string(),
                ))
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    format!("{count}"),
                ))
        };
        let mut column = stack::column().gap(px(1.0));

        if self.index_building {
            column = column.child(shell::hint(
                theme,
                "Indexing the vault — unlinked mentions may be incomplete.",
            ));
        }

        // Outgoing links, grouped by destination.
        column = column.child(header(
            "Outgoing links",
            data.outgoing.iter().map(|group| group.count).sum(),
        ));
        if data.outgoing.is_empty() {
            column = column.child(shell::hint(theme, "This note links nowhere yet."));
        }
        for (row, group) in data.outgoing.iter().enumerate() {
            let group = group.clone();
            let icon = match group.kind {
                OutgoingKind::Note(_) => glyph::FileText,
                OutgoingKind::Unresolved => glyph::FilePlus,
                OutgoingKind::Attachment => glyph::File,
                OutgoingKind::External => glyph::ExternalLink,
                OutgoingKind::SelfLink => glyph::Link2,
            };
            let detail = match group.kind {
                OutgoingKind::Unresolved => Some("Not created yet".to_string()),
                OutgoingKind::Attachment => Some("Attachment".to_string()),
                _ if !group.fragments.is_empty() => Some(
                    group
                        .fragments
                        .iter()
                        .map(|fragment| {
                            if fragment.starts_with('^') {
                                fragment.clone()
                            } else {
                                format!("#{fragment}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
                OutgoingKind::Note(_) | OutgoingKind::External | OutgoingKind::SelfLink => None,
            };
            let tooltip = group
                .destination
                .clone()
                .unwrap_or_else(|| group.target.clone());
            let mut item = shell::item(theme, ("outgoing", row))
                .h(px(shell::TREE_ROW))
                .gap(px(6.0))
                .px(px(6.0))
                .child(theme.icon(icon).size(px(14.0)).text_color(
                    if group.kind == OutgoingKind::Unresolved {
                        theme.text_faint
                    } else {
                        theme.text_muted
                    },
                ))
                .child(shell::line(group.label.clone()));
            if let Some(detail) = detail {
                item = item.child(shell::text(TextStyle::Caption, theme.text_faint, detail));
            }
            if group.count > 1 {
                item = item.child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    format!("{}", group.count),
                ));
            }
            if group.kind == OutgoingKind::Unresolved {
                item = item.child(shell::text(TextStyle::Caption, theme.accent, "Create"));
            }
            column = column.child(
                item.tooltip(move |window, cx| Tooltip::text(tooltip.clone(), window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_outgoing(&group, window, cx)
                    })),
            );
        }

        // Unlinked mentions, grouped by the note holding them.
        column = column.child(header("Unlinked mentions", data.mentions_total));
        if data.mentions.is_empty() {
            column = column.child(shell::hint(theme, "No unlinked mentions of this note."));
        }
        let mut last_source: Option<usize> = None;
        for (row, mention_row) in data.mentions.iter().enumerate() {
            let source = mention_row.source;
            if last_source != Some(source) {
                last_source = Some(source);
                let count = data
                    .mentions
                    .iter()
                    .filter(|other| other.source == source)
                    .count();
                column = column.child(
                    shell::item(theme, ("mention-source", source))
                        .h(px(shell::TREE_ROW))
                        .gap(px(6.0))
                        .px(px(6.0))
                        .child(
                            theme
                                .icon(glyph::FileText)
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                        )
                        .child(shell::line(self.notes[source].title.clone()))
                        .child(shell::text(
                            TextStyle::Caption,
                            theme.text_faint,
                            format!("{count}"),
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| this.show(source, cx))),
                );
            }
            let mention = mention_row.mention.clone();
            let matched = mention.matched.clone();
            let start = mention.start;
            let source_title = self.notes[source].title.clone();
            column = column.child(
                stack::row()
                    .items_center()
                    .gap(px(4.0))
                    .pl(px(20.0))
                    .pr(px(2.0))
                    .child(
                        shell::item(theme, ("mention", row))
                            .flex_1()
                            .min_w_0()
                            .h(px(shell::TREE_ROW))
                            .px(px(6.0))
                            .child(shell::line(mention.context.clone()))
                            .tooltip(move |window, cx| {
                                Tooltip::text(
                                    format!("Line {} in {source_title}", mention.line),
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.show(source, cx))),
                    )
                    .child(
                        theme
                            .button("Link", ButtonStyle::Secondary, None)
                            .id(("mention-link", row))
                            .tooltip(|window, cx| {
                                Tooltip::text("Turn this mention into a link", window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.linkify_mention(note, source, start, matched.clone(), cx)
                            })),
                    ),
            );
        }
        if data.mentions_total > data.mentions.len() {
            column = column.child(shell::hint(
                theme,
                format!(
                    "Showing the first {} of {} mentions.",
                    data.mentions.len(),
                    data.mentions_total
                ),
            ));
        }
        column.into_any_element()
    }

    /// A click on an outgoing row: open the note (landing on its
    /// fragment), create the unresolved note, open the attachment or
    /// the web destination — the same paths a clicked wikilink takes.
    fn open_outgoing(
        &mut self,
        group: &crate::links_pane::OutgoingGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::links_pane::OutgoingKind;
        match group.kind {
            OutgoingKind::Note(index) => match &group.destination {
                Some(destination) => {
                    let target = markdown::Wikilink::new(destination.clone());
                    self.open_wikilink(&target, window, cx);
                }
                None => self.show(index, cx),
            },
            OutgoingKind::SelfLink => {
                if let Some(destination) = &group.destination {
                    let target = markdown::Wikilink::new(destination.clone());
                    self.open_wikilink(&target, window, cx);
                }
            }
            OutgoingKind::Unresolved => self.create_note_for_wikilink(&group.target, cx),
            OutgoingKind::Attachment => self.open_wikilink_attachment(&group.target, cx),
            OutgoingKind::External => {
                cx.open_url(group.destination.as_deref().unwrap_or(&group.target))
            }
        }
    }

    /// Turn one unlinked mention in `source_note` into a wikilink to
    /// `target_note`. The occurrence is re-found in the note's
    /// current text first — if it moved or changed since the list
    /// was built, nothing is edited and the list refreshes.
    ///
    /// The write follows the rename-rewrite policy: a dirty buffer
    /// is edited in place and left dirty (autosave/recovery armed,
    /// nothing silently saved); a clean note is rewritten atomically
    /// with its previous version snapshotted, frontmatter verbatim;
    /// an unopened note is read from disk, rewritten in its body
    /// only, and written back the same way. A clean buffer whose
    /// file changed on disk since load is refused, not overwritten.
    fn linkify_mention(
        &mut self,
        target_note: usize,
        source_note: usize,
        start: usize,
        matched: String,
        cx: &mut Context<Self>,
    ) {
        use crate::links_pane;

        if target_note == source_note
            || self.notes.get(target_note).is_none()
            || self.notes.get(source_note).is_none()
        {
            return;
        }
        let names = links_pane::mention_names(
            &self.notes[target_note].title.clone(),
            &self.note_aliases(target_note),
        );
        let candidates = self.wikilink_candidates();
        let target = crate::wikilinks::target_for(target_note, &candidates);
        let source_title = self.notes[source_note].title.clone();
        // Re-find and rewrite one occurrence in `body`.
        let rewrite = |body: &str| -> Option<String> {
            let mention = links_pane::find_mentions(body, &names)
                .into_iter()
                .find(|mention| mention.start == start && mention.matched == matched)?;
            links_pane::linkify(body, &mention, &target)
        };
        let stale = |this: &mut Self, cx: &mut Context<Self>| {
            *this.links_cache.borrow_mut() = None;
            this.show_notice(
                format!(
                    "That mention in {source_title} changed since the list was built; nothing was edited."
                ),
                cx,
            );
        };

        self.commit(source_note, cx);
        let dirty = self.dirty.contains(&source_note);
        let path = self.notes[source_note].path.clone();
        let loaded = self.open.contains_key(&source_note)
            || dirty
            || !self.notes[source_note].source.is_empty()
            || self.notes[source_note].frontmatter.is_some();

        if loaded {
            if !dirty
                && let Some(path) = &path
                && let Some(baseline) = self.disk_hashes.get(path).copied()
                && crate::watcher::disk_hash(path) != Some(baseline)
            {
                self.show_notice(
                    format!("{source_title} changed on disk; its mention was left alone."),
                    cx,
                );
                return;
            }
            let body = self.notes[source_note].source.clone();
            let Some(new_body) = rewrite(&body) else {
                stale(self, cx);
                return;
            };
            if dirty || path.is_none() {
                self.notes[source_note].source = new_body.clone();
                self.reload_open_document(source_note, &new_body, cx);
                // Marks dirty and arms autosave/recovery; a dirty
                // note stays dirty, a file-less one becomes so.
                self.on_note_edited(source_note, cx);
                self.show_notice(
                    if dirty {
                        format!("Linked mention in {source_title} (kept with its unsaved changes).")
                    } else {
                        format!("Linked mention in {source_title}.")
                    },
                    cx,
                );
            } else if let Some(path) = path {
                let full_source =
                    frontmatter::join(self.notes[source_note].frontmatter.as_deref(), &new_body);
                let previous = std::fs::read_to_string(&path).ok();
                match self.write_rewritten_file(&path, &full_source) {
                    Ok(()) => {
                        if let Some(previous) = previous.filter(|old| *old != full_source) {
                            self.snapshot_previous_version(&path, &previous);
                        }
                        self.notes[source_note].source = new_body.clone();
                        self.index_note_content(source_note);
                        self.reload_open_document(source_note, &new_body, cx);
                        self.refresh_git_status(cx);
                        self.show_notice(format!("Linked mention in {source_title}."), cx);
                    }
                    Err(error) => {
                        self.show_notice(
                            format!("Could not link the mention in {source_title}: {error}"),
                            cx,
                        );
                    }
                }
            }
        } else if let Some(path) = path {
            // Unopened: read the file as it stands, rewrite its body
            // only (frontmatter rejoined verbatim), write atomically.
            let raw = match std::fs::read_to_string(&path) {
                Ok(raw) => raw,
                Err(error) => {
                    self.show_notice(format!("Could not read {source_title}: {error}"), cx);
                    return;
                }
            };
            let (frontmatter, body) = frontmatter::split(&raw);
            let Some(new_body) = rewrite(&body) else {
                stale(self, cx);
                return;
            };
            let full_source = frontmatter::join(frontmatter.as_deref(), &new_body);
            match self.write_rewritten_file(&path, &full_source) {
                Ok(()) => {
                    if raw != full_source {
                        self.snapshot_previous_version(&path, &raw);
                    }
                    self.index_path_from_disk(&path);
                    self.refresh_git_status(cx);
                    self.show_notice(format!("Linked mention in {source_title}."), cx);
                }
                Err(error) => {
                    self.show_notice(
                        format!("Could not link the mention in {source_title}: {error}"),
                        cx,
                    );
                }
            }
        }
        *self.links_cache.borrow_mut() = None;
        cx.notify();
    }

    // ---- tags pane --------------------------------------------------------

    /// Tags per note (by note index): the vault index for saved notes,
    /// live extraction for dirty or file-less notes so the pane reflects
    /// unsaved edits the index has not seen yet.
    fn note_tags(&self) -> Vec<Vec<String>> {
        let indexed: HashMap<PathBuf, Vec<String>> = self.index.tag_entries().into_iter().collect();
        self.notes
            .iter()
            .enumerate()
            .map(|(index, note)| {
                let live = self.dirty.contains(&index) || note.path.is_none();
                if !live
                    && let Some(path) = &note.path
                    && let Some(tags) = indexed.get(path)
                {
                    return tags.clone();
                }
                let mut tags = note
                    .frontmatter
                    .as_deref()
                    .map(|raw| crate::vault_index::parse_frontmatter_fields(raw).0)
                    .unwrap_or_default();
                let lines: Vec<&str> = note.source.lines().collect();
                for tag in crate::vault_index::extract_tags(&lines) {
                    if !tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
                        tags.push(tag);
                    }
                }
                tags
            })
            .collect()
    }

    /// Tags pane data from the cache when nothing it depends on has
    /// moved. Rebuilding cloned every note's tag list out of the
    /// index and re-aggregated the tree on every frame the pane was
    /// open (including every keystroke elsewhere in the window).
    fn tags_data(
        &self,
    ) -> (
        std::rc::Rc<Vec<Vec<String>>>,
        std::rc::Rc<Vec<crate::tags::TagNode>>,
    ) {
        let mut fingerprint = 0xcbf2_9ce4_8422_2325u64;
        fingerprint = fingerprint_usize(fingerprint, self.notes.len());
        for note in &self.notes {
            fingerprint = fingerprint_bytes(fingerprint, note.title.as_bytes());
            if let Some(path) = &note.path {
                fingerprint = fingerprint_bytes(fingerprint, path.as_os_str().as_encoded_bytes());
            }
        }
        let live: Vec<(usize, u64, u64)> = self
            .notes
            .iter()
            .enumerate()
            .filter(|(index, note)| self.dirty.contains(index) || note.path.is_none())
            .map(|(index, note)| {
                (
                    index,
                    crate::watcher::content_hash(note.source.as_bytes()),
                    note.frontmatter
                        .as_deref()
                        .map_or(0, |raw| crate::watcher::content_hash(raw.as_bytes())),
                )
            })
            .collect();
        let key = TagsCacheKey {
            index_revision: self.index.revision(),
            fingerprint,
            live,
        };
        if let Some(cache) = self.tags_cache.borrow().as_ref()
            && cache.key == key
        {
            return (cache.per_note.clone(), cache.tree.clone());
        }
        let per_note = std::rc::Rc::new(self.note_tags());
        let tree = std::rc::Rc::new(crate::tags::aggregate(per_note.iter().map(Vec::as_slice)));
        *self.tags_cache.borrow_mut() = Some(TagsCache {
            key,
            per_note: per_note.clone(),
            tree: tree.clone(),
        });
        (per_note, tree)
    }

    fn tags_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.vault_path.is_none() {
            return stack::column()
                .flex_1()
                .min_h_0()
                .child(shell::hint(theme, "Open a vault to see its tags."))
                .into_any_element();
        }
        let (per_note, tree) = self.tags_data();

        // A selected tag lists its notes (descendants included).
        if let Some(selected) = self.selected_tag.clone() {
            let mut notes: Vec<usize> = per_note
                .iter()
                .enumerate()
                .filter(|(_, tags)| tags.iter().any(|tag| crate::tags::matches(tag, &selected)))
                .map(|(index, _)| index)
                .collect();
            notes.sort_by(|a, b| {
                self.notes[*a]
                    .title
                    .to_lowercase()
                    .cmp(&self.notes[*b].title.to_lowercase())
            });
            let header = stack::row()
                .flex_none()
                .items_center()
                .gap(px(4.0))
                .px(px(6.0))
                .py(px(6.0))
                .child(
                    shell::icon(theme, self.painter, "tags-back", glyph::ChevronLeft, false)
                        .id("tags-back")
                        .tooltip(|window, cx| Tooltip::text("All tags", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.selected_tag = None;
                            cx.notify();
                        })),
                )
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text,
                    format!("#{selected}"),
                ))
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    format!("{}", notes.len()),
                ));
            let total_tag_notes = notes.len();
            let body: AnyElement = if notes.is_empty() {
                shell::hint(theme, "No notes carry this tag anymore.").into_any_element()
            } else {
                stack::column()
                    .gap(px(1.0))
                    .children(notes.into_iter().take(500).map(|note| {
                        let active = self.tabs.active() == Some(&note);
                        shell::item(theme, ("tag-note", note))
                            .h(px(shell::TREE_ROW))
                            .gap(px(8.0))
                            .px(px(8.0))
                            .child(
                                theme
                                    .icon(glyph::FileText)
                                    .size(px(14.0))
                                    .text_color(if active { theme.text } else { theme.text_muted }),
                            )
                            .child(shell::line(self.notes[note].title.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| this.show(note, cx)))
                    }))
                    .when(total_tag_notes > 500, |col| {
                        col.child(shell::hint(
                            theme,
                            format!("Showing 500 of {total_tag_notes} notes."),
                        ))
                    })
                    .into_any_element()
            };
            return stack::column()
                .flex_1()
                .min_h_0()
                .child(header)
                .child(
                    scroll::pane("bezel-tag-notes", Axes::Vertical)
                        .flex_1()
                        .min_h_0()
                        .px(px(6.0))
                        .pb(px(6.0))
                        .child(body),
                )
                .into_any_element();
        }

        if tree.is_empty() {
            return stack::column()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .child(theme.empty_state(
                    glyph::Tag,
                    "No tags",
                    "Add #tags in a note, or a tags property.",
                ))
                .into_any_element();
        }
        let rows = crate::tags::flatten(&tree, &self.collapsed_tags);
        let total_tag_rows = rows.len();
        stack::column()
            .flex_1()
            .min_h_0()
            .child(
                scroll::pane("bezel-tags", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .p(px(6.0))
                    .child(
                        stack::column()
                            .gap(px(1.0))
                            .children(rows.into_iter().take(500).enumerate().map(|(row, tag)| {
                                let path = tag.path.clone();
                                let toggle_path = tag.path.to_lowercase();
                                let chevron: AnyElement = if tag.has_children {
                                    gpui::div()
                                        .id(("tag-chevron", row))
                                        .flex_none()
                                        .cursor_pointer()
                                        .child(
                                            theme
                                                .icon(if tag.collapsed {
                                                    glyph::ChevronRight
                                                } else {
                                                    glyph::ChevronDown
                                                })
                                                .size(px(14.0))
                                                .text_color(theme.text_faint),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.collapsed_tags.remove(&toggle_path) {
                                                this.collapsed_tags.insert(toggle_path.clone());
                                            }
                                            cx.notify();
                                        }))
                                        .into_any_element()
                                } else {
                                    gpui::div().w(px(14.0)).flex_none().into_any_element()
                                };
                                stack::row()
                                    .items_center()
                                    .gap(px(2.0))
                                    .pl(px(4.0 + tag.depth as f32 * 14.0))
                                    .child(chevron)
                                    .child(
                                        shell::item(theme, ("tag", row))
                                            .flex_1()
                                            .min_w_0()
                                            .h(px(shell::TREE_ROW))
                                            .gap(px(6.0))
                                            .px(px(6.0))
                                            .child(shell::line(format!("#{}", tag.label)))
                                            .child(shell::text(
                                                TextStyle::Caption,
                                                theme.text_faint,
                                                format!("{}", tag.count),
                                            ))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.selected_tag = Some(path.clone());
                                                cx.notify();
                                            })),
                                    )
                            }))
                            .when(total_tag_rows > 500, |col| {
                                col.child(shell::hint(
                                    theme,
                                    format!("Showing 500 of {total_tag_rows} tags."),
                                ))
                            }),
                    ),
            )
            .into_any_element()
    }

    // ---- properties pane --------------------------------------------------

    fn properties_panel(&self, note: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(current) = self.notes.get(note) else {
            return shell::hint(theme, "Open a note to see its properties.").into_any_element();
        };
        let props = crate::properties::parse(current.frontmatter.as_deref());
        let painter = self.painter;
        let mut column = stack::column().gap(px(2.0));

        if props.is_empty() && self.prop_add.as_ref().is_none_or(|add| add.note != note) {
            column = column.child(shell::hint(
                theme,
                "No properties. Add one to store metadata in this note's frontmatter.",
            ));
        }

        for (index, prop) in props.into_iter().enumerate() {
            let key = prop.key.clone();
            let editing = self
                .prop_edit
                .as_ref()
                .is_some_and(|edit| edit.note == note && edit.index == index);
            let value: AnyElement = if editing {
                let field = self
                    .prop_edit
                    .as_ref()
                    .map(|edit| edit.field.clone())
                    .unwrap_or_else(|| self.search.clone());
                stack::row()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(2.0))
                    .child(stack::column().flex_1().min_w_0().child(field))
                    .child(
                        shell::icon(
                            theme,
                            painter,
                            format!("prop-commit-{index}"),
                            glyph::Check,
                            false,
                        )
                        .id(("prop-commit", index))
                        .w(px(26.0))
                        .h(px(26.0))
                        .tooltip(|window, cx| Tooltip::text("Save property", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.commit_edit_property(cx);
                        })),
                    )
                    .child(
                        shell::icon(
                            theme,
                            painter,
                            format!("prop-cancel-{index}"),
                            glyph::X,
                            false,
                        )
                        .id(("prop-cancel", index))
                        .w(px(26.0))
                        .h(px(26.0))
                        .tooltip(|window, cx| Tooltip::text("Cancel", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prop_edit = None;
                            cx.notify();
                        })),
                    )
                    .into_any_element()
            } else {
                match &prop.value {
                    crate::properties::PropValue::Bool(checked) => {
                        let checked = *checked;
                        gpui::div()
                            .id(("prop-toggle", index))
                            .flex_1()
                            .cursor_pointer()
                            .child(theme.toggle(checked))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_property(
                                    note,
                                    index,
                                    &key,
                                    crate::properties::PropValue::Bool(!checked),
                                    cx,
                                );
                            }))
                            .into_any_element()
                    }
                    crate::properties::PropValue::Raw(raw) => {
                        let first = raw.lines().next().unwrap_or_default().to_string();
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .child(shell::line(first))
                            .child(shell::text(
                                TextStyle::Caption2,
                                theme.text_faint,
                                "Complex YAML — read-only here",
                            ))
                            .into_any_element()
                    }
                    value @ (crate::properties::PropValue::Text(_)
                    | crate::properties::PropValue::Number(_)
                    | crate::properties::PropValue::Date(_)
                    | crate::properties::PropValue::List(_)
                    | crate::properties::PropValue::Tags(_)
                    | crate::properties::PropValue::Empty) => {
                        let display = value.display();
                        let empty = display.is_empty();
                        shell::item(theme, ("prop-value", index))
                            .flex_1()
                            .min_w_0()
                            .px(px(6.0))
                            .py(px(4.0))
                            .child(shell::text(
                                TextStyle::Callout,
                                if empty { theme.text_faint } else { theme.text },
                                if empty { "Empty".to_string() } else { display },
                            ))
                            .tooltip(|window, cx| Tooltip::text("Edit value", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_edit_property(note, index, cx);
                            }))
                            .into_any_element()
                    }
                }
            };
            let remove_key = prop.key.clone();
            column = column.child(
                stack::row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(4.0))
                    .child(
                        gpui::div()
                            .w(px(104.0))
                            .flex_none()
                            .truncate()
                            .child(shell::text(TextStyle::Callout, theme.text_muted, prop.key)),
                    )
                    .child(value)
                    .child(
                        shell::icon(
                            theme,
                            painter,
                            format!("prop-remove-{index}"),
                            glyph::X,
                            false,
                        )
                        .id(("prop-remove", index))
                        .w(px(24.0))
                        .h(px(24.0))
                        .tooltip(|window, cx| Tooltip::text("Remove property", window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_property(note, index, &remove_key, cx);
                        })),
                    ),
            );
        }

        // Add-property form, or the button that opens it.
        if let Some(add) = self.prop_add.as_ref().filter(|add| add.note == note) {
            let kind = add.kind;
            let checked = add.checked;
            let value: AnyElement = if kind == crate::properties::PropKind::Checkbox {
                gpui::div()
                    .id("prop-add-toggle")
                    .cursor_pointer()
                    .child(theme.toggle(checked))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(add) = &mut this.prop_add {
                            add.checked = !add.checked;
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .child(add.value_field.clone())
                    .into_any_element()
            };
            column = column.child(
                stack::column()
                    .gap(px(6.0))
                    .px(px(4.0))
                    .py(px(6.0))
                    .child(add.key_field.clone())
                    .child(
                        stack::row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                theme
                                    .button(kind.label(), ButtonStyle::Secondary, None)
                                    .id("prop-add-kind")
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Property type", window, cx)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(add) = &mut this.prop_add {
                                            add.kind = add.kind.next();
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(value),
                    )
                    .child(
                        stack::row()
                            .gap(px(6.0))
                            .child(
                                theme
                                    .button("Add", ButtonStyle::Prominent, None)
                                    .id("prop-add-commit")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_add_property(cx);
                                    })),
                            )
                            .child(
                                theme
                                    .button("Cancel", ButtonStyle::Secondary, None)
                                    .id("prop-add-cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.prop_add = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        } else {
            column = column.child(
                shell::item(theme, "prop-add-open")
                    .gap(px(6.0))
                    .px(px(6.0))
                    .py(px(6.0))
                    .child(
                        theme
                            .icon(glyph::Plus)
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                    )
                    .child(shell::text(
                        TextStyle::Callout,
                        theme.text_muted,
                        "Add property",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.start_add_property(cx))),
            );
        }

        column.into_any_element()
    }

    fn start_edit_property(&mut self, note: usize, index: usize, cx: &mut Context<Self>) {
        self.ensure_loaded(note);
        let Some(prop) = self.notes.get(note).and_then(|current| {
            crate::properties::parse(current.frontmatter.as_deref())
                .into_iter()
                .nth(index)
        }) else {
            return;
        };
        let Some(kind) = prop.value.kind() else {
            return;
        };
        let text = prop.value.edit_text();
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx)
                .with_placeholder(kind.label())
                .with_key_context(PROPERTY_CONTEXT);
            if !text.is_empty() {
                field.set_content(text, cx);
            }
            field
        });
        self.prop_add = None;
        self.prop_edit = Some(PropEdit {
            note,
            index,
            key: prop.key,
            kind,
            field,
        });
        self.focus_prop_next = true;
        cx.notify();
    }

    /// Open the add-property form for the active note (properties pane
    /// button and the editor menu's "Add file property").
    fn start_add_property(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note before adding a property", cx);
            return;
        };
        self.ensure_loaded(note);
        let key_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Property name")
                .with_key_context(PROPERTY_CONTEXT)
        });
        let value_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Value")
                .with_key_context(PROPERTY_CONTEXT)
        });
        self.prop_edit = None;
        self.prop_add = Some(PropAdd {
            note,
            kind: crate::properties::PropKind::Text,
            checked: false,
            key_field,
            value_field,
        });
        self.right_open = true;
        self.right_tab = RightTab::Properties;
        self.focus_prop_next = true;
        self.persist_state(cx);
        cx.notify();
    }

    fn commit_property_action(
        &mut self,
        _: &CommitProperty,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.prop_add.is_some() {
            self.commit_add_property(cx);
        } else if self.prop_edit.is_some() {
            self.commit_edit_property(cx);
        }
    }

    fn cancel_property_action(
        &mut self,
        _: &CancelProperty,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.prop_add.is_some() || self.prop_edit.is_some() {
            self.prop_add = None;
            self.prop_edit = None;
            cx.notify();
        }
    }

    fn commit_edit_property(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.prop_edit.take() else {
            return;
        };
        let text = edit.field.read(cx).content().to_string();
        match crate::properties::PropValue::from_edit(edit.kind, &text) {
            Ok(value) => self.set_property(edit.note, edit.index, &edit.key, value, cx),
            Err(error) => {
                // Keep the field open so the typo can be fixed.
                self.prop_edit = Some(edit);
                self.show_notice(error, cx);
            }
        }
    }

    fn commit_add_property(&mut self, cx: &mut Context<Self>) {
        let Some(add) = self.prop_add.take() else {
            return;
        };
        let key = add.key_field.read(cx).content().to_string();
        let value = if add.kind == crate::properties::PropKind::Checkbox {
            Ok(crate::properties::PropValue::Bool(add.checked))
        } else {
            let text = add.value_field.read(cx).content().to_string();
            crate::properties::PropValue::from_edit(add.kind, &text)
        };
        let result = value.and_then(|value| {
            self.ensure_loaded(add.note);
            let block = self
                .notes
                .get(add.note)
                .and_then(|current| current.frontmatter.as_deref());
            crate::properties::add(block, &key, &value)
        });
        match result {
            Ok(block) => self.apply_property_block(add.note, block, cx),
            Err(error) => {
                self.prop_add = Some(add);
                self.show_notice(error, cx);
            }
        }
    }

    /// Write one property value, verifying the key at `index` is still
    /// the one the user clicked.
    fn set_property(
        &mut self,
        note: usize,
        index: usize,
        key: &str,
        value: crate::properties::PropValue,
        cx: &mut Context<Self>,
    ) {
        self.ensure_loaded(note);
        let block = self
            .notes
            .get(note)
            .and_then(|current| current.frontmatter.clone());
        let current_key = crate::properties::parse(block.as_deref())
            .into_iter()
            .nth(index)
            .map(|prop| prop.key);
        if current_key.as_deref() != Some(key) {
            self.show_notice("That property changed; reopen the properties pane", cx);
            return;
        }
        match crate::properties::set_at(block.as_deref(), index, &value) {
            Ok(block) => self.apply_property_block(note, block, cx),
            Err(error) => self.show_notice(error, cx),
        }
    }

    fn remove_property(&mut self, note: usize, index: usize, key: &str, cx: &mut Context<Self>) {
        self.ensure_loaded(note);
        let block = self
            .notes
            .get(note)
            .and_then(|current| current.frontmatter.clone());
        let current_key = crate::properties::parse(block.as_deref())
            .into_iter()
            .nth(index)
            .map(|prop| prop.key);
        if current_key.as_deref() != Some(key) {
            self.show_notice("That property changed; reopen the properties pane", cx);
            return;
        }
        if self
            .prop_edit
            .as_ref()
            .is_some_and(|edit| edit.note == note && edit.index == index)
        {
            self.prop_edit = None;
        }
        match crate::properties::remove_at(block.as_deref(), index) {
            Ok(block) => self.apply_property_block(note, block, cx),
            Err(error) => self.show_notice(error, cx),
        }
    }

    /// Land a rewritten frontmatter block on a note: re-index so tags
    /// reflect it immediately, then mark dirty so autosave (or the
    /// unsaved-changes guard) treats it like any other edit. The block
    /// rejoins the body on save via `Note::full_source`, as always.
    fn apply_property_block(&mut self, note: usize, block: Option<String>, cx: &mut Context<Self>) {
        let Some(current) = self.notes.get_mut(note) else {
            return;
        };
        current.frontmatter = block;
        self.index_note_content(note);
        self.on_note_edited(note, cx);
    }

    /// The help dialog: the app's actual keyboard shortcuts, nothing else.
    fn render_help(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let painter = self.painter;
        let mut rows = stack::column().gap(px(2.0));
        for (name, description, chord) in crate::commands::shortcuts(&self.hotkey_overrides) {
            rows = rows.child(
                stack::row()
                    .w_full()
                    .items_center()
                    .gap(px(16.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.border_faint)
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.0))
                            .child(
                                gpui::div()
                                    .text_size(px(13.0))
                                    .text_color(theme.text)
                                    .child(name),
                            )
                            .child(
                                gpui::div()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .child(description),
                            ),
                    )
                    .child(
                        gpui::div()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(theme.surface_raised)
                            .border_1()
                            .border_color(theme.border_faint)
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(chord),
                    ),
            );
        }
        let card = stack::column()
            .w(px(560.0))
            .max_w(px(560.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_overlay)
            .p(px(24.0))
            .gap(px(8.0))
            .child(
                stack::row()
                    .items_center()
                    .child(
                        gpui::div()
                            .flex_1()
                            .text_size(px(20.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child("Keyboard shortcuts"),
                    )
                    .child(
                        shell::icon(theme, painter, "help-close", glyph::X, false)
                            .id("help-close")
                            .tooltip(|window, cx| Tooltip::text("Close help", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| this.close_help(cx))),
                    ),
            )
            .child(
                scroll::pane("help-shortcuts", Axes::Vertical)
                    .max_h(px(560.0))
                    .child(rows),
            );
        gpui::div()
            .id("help-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_help(cx)),
            )
            .child(
                gpui::div()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(card),
            )
            .into_any_element()
    }

    fn status_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.active_open();
        // Word/char counts, cached by document revision: counting
        // used to clone the whole document source and scan it twice
        // on every frame. (During an IME composition the revision
        // does not move, so counts lag the composed text by design.)
        let (words, chars) = match (self.active_note(), open) {
            (Some(note), Some(open)) => {
                let revision = open.document.read(cx).revision();
                let cached = *self.status_counts.borrow();
                match cached {
                    Some((cached_note, cached_revision, words, chars))
                        if cached_note == note && cached_revision == revision =>
                    {
                        (words, chars)
                    }
                    _ => {
                        let source = open.document.read(cx).source();
                        let counts = (source.split_whitespace().count(), source.chars().count());
                        *self.status_counts.borrow_mut() =
                            Some((note, revision, counts.0, counts.1));
                        counts
                    }
                }
            }
            _ => (0, 0),
        };
        let backlinks = self.active_note().map_or(0, |note| {
            // Fingerprint the live buffers the in-memory fallback
            // scans (open/dirty notes only, normally a handful).
            let mut live: u64 = 0;
            for (index, entry) in self.notes.iter().enumerate() {
                if !entry.source.is_empty() {
                    live = live.wrapping_mul(0x0000_0100_0000_01b3)
                        ^ (index as u64).rotate_left(17)
                        ^ entry.source.len() as u64
                        ^ u64::from(self.dirty.contains(&index));
                }
            }
            let key = (note, self.index.revision(), self.notes.len(), live);
            if let Some((n, revision, len, fingerprint, count)) =
                *self.backlinks_count_cache.borrow()
                && (n, revision, len, fingerprint) == key
            {
                return count;
            }
            let count = self.backlinks(note).len();
            *self.backlinks_count_cache.borrow_mut() = Some((key.0, key.1, key.2, key.3, count));
            count
        });
        let source_mode = open
            .map(|open| open.editor.read(cx).mode() == Mode::Source)
            .unwrap_or(false);
        let painter = self.painter;

        theme
            .status_bar()
            .px(px(10.0))
            .child(
                shell::item(theme, "status-vault")
                    .tooltip(|window, cx| Tooltip::text("Vault", window, cx))
                    .gap(px(5.0))
                    .px(px(3.0))
                    .child(
                        theme
                            .icon(glyph::Vault)
                            .size(px(12.0))
                            .text_color(theme.text_faint),
                    )
                    .child(self.vault_name.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.left_open = !this.left_open;
                        this.persist_state(cx);
                        cx.notify();
                    })),
            )
            .when_some(self.active_workspace.clone(), |bar, workspace| {
                bar.child(
                    shell::item(theme, "status-workspace")
                        .tooltip(|window, cx| Tooltip::text("Workspace", window, cx))
                        .gap(px(5.0))
                        .px(px(3.0))
                        .child(
                            theme
                                .icon(glyph::LayoutGrid)
                                .size(px(12.0))
                                .text_color(theme.text_faint),
                        )
                        .child(workspace)
                        .on_click(cx.listener(|this, _, _, cx| this.open_workspace_switcher(cx))),
                )
            })
            .child(
                shell::icon(
                    theme,
                    painter,
                    "status-help",
                    glyph::CircleQuestionMark,
                    false,
                )
                .id("status-help")
                .tooltip(|window, cx| Tooltip::text("Help", window, cx))
                .h(px(22.0))
                .w(px(22.0))
                .on_click(cx.listener(|this, _, _, cx| this.open_help(cx))),
            )
            .when_some(self.notice.clone(), |bar, notice| {
                bar.child(
                    shell::item(theme, "status-notice")
                        .tooltip(|window, cx| Tooltip::text("Dismiss", window, cx))
                        .px(px(6.0))
                        .text_color(theme.accent)
                        .child(notice)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            cx.notify();
                        })),
                )
            })
            .when_some(self.save_error.clone(), |bar, error| {
                bar.child(
                    shell::item(theme, "status-save-error")
                        .tooltip(|window, cx| {
                            Tooltip::text(
                                "The last save failed; the note is still unsaved",
                                window,
                                cx,
                            )
                        })
                        .px(px(3.0))
                        .child(
                            shell::text(TextStyle::Caption, theme.danger, error)
                                .max_w(px(420.0))
                                .truncate(),
                        ),
                )
            })
            .when_some(self.save_status.clone(), |bar, status| {
                bar.child(shell::text(TextStyle::Caption, theme.danger, status))
            })
            .when_some(self.status_message.clone(), |bar, (message, is_error)| {
                bar.child(
                    shell::item(theme, "status-message")
                        .tooltip(|window, cx| Tooltip::text("Dismiss", window, cx))
                        .px(px(3.0))
                        .text_color(if is_error {
                            theme.danger_muted
                        } else {
                            theme.text_muted
                        })
                        .child(message)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.status_message = None;
                            cx.notify();
                        })),
                )
            })
            .when_some(self.watcher_status.clone(), |bar, message| {
                bar.child(shell::text(TextStyle::Caption, theme.warning, message))
            })
            .when_some(self.vault_truncation.clone(), |bar, message| {
                bar.child(
                    shell::item(theme, "status-vault-truncation")
                        .tooltip({
                            let message = message.clone();
                            move |window, cx| Tooltip::text(message.clone(), window, cx)
                        })
                        .px(px(3.0))
                        .child(
                            shell::text(
                                TextStyle::Caption,
                                theme.warning,
                                format!("Vault truncated: {message}"),
                            )
                            .max_w(px(420.0))
                            .truncate(),
                        ),
                )
            })
            .child(shell::spacer())
            .child(
                shell::item(theme, "status-backlinks")
                    .tooltip(|window, cx| Tooltip::text("Backlinks", window, cx))
                    .px(px(3.0))
                    .child(match backlinks {
                        0 => "No backlinks".to_string(),
                        1 => "1 backlink".to_string(),
                        n => format!("{n} backlinks"),
                    })
                    .on_click(
                        cx.listener(|this, _, _, cx| this.show_in_right(RightTab::Backlinks, cx)),
                    ),
            )
            .child(shell::text(
                TextStyle::Caption,
                theme.text_muted,
                format!("{words} words"),
            ))
            .child(shell::text(
                TextStyle::Caption,
                theme.text_muted,
                format!("{chars} characters"),
            ))
            .child(
                shell::item(theme, "status-mode")
                    .tooltip(shell::command_tip(
                        "Toggle source/reading view",
                        "toggle-source-mode",
                        &self.hotkey_overrides,
                    ))
                    .px(px(3.0))
                    .child(match source_mode {
                        true => "Source mode",
                        false => "Live preview",
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_source(cx))),
            )
            .into_any_element()
    }
}

impl Render for NotesApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.window_close_hook_installed {
            self.window_close_hook_installed = true;
            // OS-initiated close (compositor/window-manager close button,
            // Alt+F4): returning false vetoes it. The app-painted caption
            // button bypasses this hook, so it calls the same guard via
            // `request_window_close`.
            let handle = cx.entity().downgrade();
            window.on_window_should_close(cx, move |_window, cx| {
                handle
                    .update(cx, |this, cx| this.guard_window_close(cx))
                    .unwrap_or(true)
            });
        }
        if let Some(note) = self.pending_focus.take()
            && let Some(open) = self.open.get(&note)
        {
            let handle = open.editor.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        if std::mem::take(&mut self.focus_canvas_next)
            && let Some(pane) = &self.canvas_pane
        {
            let handle = pane.view.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        if std::mem::take(&mut self.focus_drawing_next)
            && let Some(pane) = &self.drawing_pane
        {
            let handle = pane.focus.clone();
            window.focus(&handle, cx);
        }
        self.open_pending_canvas_menu(window, cx);
        if std::mem::take(&mut self.focus_prop_next) {
            if let Some(add) = &self.prop_add {
                let handle = add.key_field.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            } else if let Some(edit) = &self.prop_edit {
                let handle = edit.field.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                let end = edit.field.read(cx).content().len();
                edit.field.update(cx, |field, cx| field.select(0..end, cx));
            }
        }
        if let Some(pending) = &mut self.template_prompt
            && std::mem::take(&mut pending.focus_next)
        {
            let handle = pending.field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            let end = pending.field.read(cx).content().len();
            pending
                .field
                .update(cx, |field, cx| field.select(0..end, cx));
        }
        if std::mem::take(&mut self.capture.focus_next) {
            let handle = self.capture.text.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        if let Some(focus) = self.find.focus_next.take() {
            let field = match focus {
                crate::find_replace::FindFocus::Query => self.find.query.clone(),
                crate::find_replace::FindFocus::Replacement => self.find.replacement.clone(),
            };
            let handle = field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            let end = field.read(cx).content().len();
            field.update(cx, |field, cx| field.select(0..end, cx));
        }
        if std::mem::take(&mut self.workspace_focus_next) {
            let handle = self.workspace_name_field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        if self.terminal.open {
            // Restored-open panel: spawn its first shell on the first
            // frame (restore itself must not spawn processes).
            self.ensure_terminal_tab(cx);
            self.drain_terminal();
            if std::mem::take(&mut self.terminal.focus_next) {
                let handle = self.terminal.focus_handle();
                window.focus(&handle, cx);
            }
        }
        if std::mem::take(&mut self.focus_search_next) {
            let handle = self.search.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            let end = self.search.read(cx).content().len();
            self.search.update(cx, |field, cx| field.select(0..end, cx));
        }
        let title = self.window_title_text();
        if self.window_title != title {
            window.set_window_title(&title);
            self.window_title = title;
        }
        let theme = Theme::of(cx).clone();

        let root = stack::column()
            .id("bezel-notes")
            .size_full()
            .gap(px(0.0))
            .bg(theme.window_bg())
            .on_action(cx.listener(Self::toggle_left))
            .on_action(cx.listener(Self::toggle_right))
            .on_action(cx.listener(Self::new_note))
            .on_action(cx.listener(Self::close_note))
            .on_action(cx.listener(Self::quick_switch))
            .on_action(cx.listener(Self::toggle_source_action))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::open_search_result))
            .on_action(cx.listener(Self::search_next_result))
            .on_action(cx.listener(Self::search_previous_result))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_close_settings))
            .on_action(cx.listener(Self::commit_property_action))
            .on_action(cx.listener(Self::cancel_property_action))
            .on_action(cx.listener(Self::on_submit_capture))
            .on_action(cx.listener(Self::on_submit_template_prompt))
            .on_action(cx.listener(Self::on_find_next))
            .on_action(cx.listener(Self::on_find_previous))
            .on_action(cx.listener(Self::on_close_find))
            .child(self.title_bar(&theme, window, cx))
            .child(
                stack::row()
                    .flex_1()
                    .min_h_0()
                    .gap(px(0.0))
                    .child(self.ribbon(&theme, cx))
                    .child(self.workspace(&theme, window, cx)),
            )
            .when(self.terminal.open, |column| {
                column.child(self.render_terminal(&theme, cx))
            })
            .child(self.status_bar(&theme, cx));
        let root = crate::commands::register_handlers(root, cx);

        let mut frame = gpui::div()
            .relative()
            .size_full()
            .child(ui::window::frame(root, window, cx));
        if self.settings.open {
            frame = frame.child(crate::settings::render(self, &theme, window, cx));
        }
        if self.pdf_export.open {
            frame = frame.child(crate::pdf_export::render(self, &theme, window, cx));
        }
        if self.mermaid_viewer.is_some() {
            frame = frame.child(self.render_mermaid_viewer(&theme, window, cx));
        }
        if self.help_open {
            frame = frame.child(self.render_help(&theme, cx));
        }
        if self.pending_delete.is_some() {
            frame = frame.child(self.render_delete_confirm(&theme, cx));
        }
        frame = frame.child(self.render_git_overlays(&theme, cx));
        if self.snapshot_browser.is_some() {
            frame = frame.child(self.render_snapshot_browser(&theme, cx));
        }
        if self.palette_open {
            frame = frame.child(crate::commands::render_palette(self, &theme, cx));
        }
        if self.template_picker_open {
            frame = frame.child(crate::templates::render_picker(self, &theme, cx));
        }
        if self.template_prompt.is_some() {
            frame = frame.child(crate::templater::render_prompt(self, &theme, cx));
        }
        if self.capture.open {
            frame = frame.child(crate::quick_capture::render(self, &theme, cx));
        }
        if self.task_dialog.is_some() {
            frame = frame.child(crate::tasks::render_dialog(self, &theme, cx));
        }
        if self.workspace_switcher_open {
            frame = frame.child(self.render_workspace_switcher(&theme, cx));
        }
        if self.icon_target.is_some() {
            frame = frame.child(crate::iconize::render_overlay(self, &theme, cx));
        }
        if self.settings.show_stats {
            frame = frame.child(self.perf.render(window));
        }
        frame
    }
}
// ---- the vault -----------------------------------------------------------

/// Scan counts + truncation notice, for the scale harness.
#[allow(dead_code)] // scale harness only
pub(crate) fn scan_vault_counts(root: &Path) -> Option<(usize, usize, usize, Option<String>)> {
    let (_, folders, notes, attachments, notice) = read_vault(root)?;
    Some((notes.len(), folders.len(), attachments.len(), notice))
}

/// What the vault scan had to leave out at its caps. Surfaced in
/// the status bar: a truncated vault must never look complete.
#[derive(Default)]
struct ScanSkipped {
    notes: usize,
    folders: usize,
    attachments: usize,
}

impl ScanSkipped {
    fn notice(&self, loaded_notes: usize) -> Option<String> {
        if self.notes == 0 && self.folders == 0 && self.attachments == 0 {
            return None;
        }
        let mut parts = Vec::new();
        if self.notes > 0 {
            parts.push(format!(
                "scan capped at {loaded_notes} notes: {} more not loaded",
                self.notes
            ));
        }
        if self.folders > 0 {
            parts.push(format!("{} folders not loaded", self.folders));
        }
        if self.attachments > 0 {
            parts.push(format!("{} attachments not loaded", self.attachments));
        }
        Some(parts.join("; "))
    }
}

fn read_vault(
    root: &Path,
) -> Option<(
    String,
    Vec<Folder>,
    Vec<Note>,
    Vec<AttachmentFile>,
    Option<String>,
)> {
    let name = root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("Vault")
        .to_string();

    let mut folders: Vec<Folder> = Vec::new();
    let mut notes: Vec<Note> = Vec::new();
    let mut attachments: Vec<AttachmentFile> = Vec::new();
    let mut skipped = ScanSkipped::default();
    load_dir(
        root,
        None,
        0,
        &mut folders,
        &mut notes,
        &mut attachments,
        &mut skipped,
    )?;

    // Stable ordering: folders by parent+name, notes by folder+title.
    // (tree_rows also sorts for display; this keeps indexes stable.)
    let notice = skipped.notice(notes.len());
    Some((name, folders, notes, attachments, notice))
}

fn should_skip_dir(name: &str) -> bool {
    if crate::vault_config::is_config_dir_name(name) {
        return true;
    }
    let n = name.to_ascii_lowercase();
    matches!(
        n.as_str(),
        "node_modules"
            | "target"
            | "dist"
            | "build"
            | "out"
            | ".git"
            | ".mindvault"
            | ".next"
            | ".nuxt"
            | ".turbo"
            | ".cache"
            | ".cargo"
            | ".gradle"
            | ".idea"
            | ".vscode"
            | "vendor"
            | "__pycache__"
            | ".venv"
            | "venv"
            | "coverage"
            | "tmp"
            | ".pnpm-store"
            | ".yarn"
    )
}

fn load_dir(
    dir: &Path,
    parent: Option<usize>,
    depth: usize,
    folders: &mut Vec<Folder>,
    notes: &mut Vec<Note>,
    attachments: &mut Vec<AttachmentFile>,
    skipped: &mut ScanSkipped,
) -> Option<()> {
    const MAX_NOTES: usize = 20_000;
    const MAX_FOLDERS: usize = 10_000;
    const MAX_ATTACHMENTS: usize = 20_000;
    // Recursion guard: symlinked dirs are never descended into, so a
    // symlink loop cannot recurse — but a genuinely deep tree would
    // overflow the stack. Cap depth; deeper notes stay on disk.
    // Scan caps are enforced in the loops below and counted in
    // `skipped` so truncation is surfaced, never silent.
    const MAX_DEPTH: usize = 128;
    if depth > MAX_DEPTH {
        return Some(());
    }
    let mut entries: Vec<(PathBuf, Option<std::fs::FileType>)> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| (e.path(), e.file_type().ok())))
        .collect();
    entries.sort_by_cached_key(|(path, _)| {
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_lowercase()
    });

    let mut child_dirs: Vec<PathBuf> = Vec::new();
    let mut md_files: Vec<PathBuf> = Vec::new();
    let mut other_files: Vec<PathBuf> = Vec::new();
    for (entry, file_type) in entries {
        let file_name = entry
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if file_name.starts_with('.') {
            continue;
        }
        let Some(file_type) = file_type else {
            continue;
        };
        if file_type.is_dir() {
            if should_skip_dir(file_name) {
                continue;
            }
            child_dirs.push(entry);
        } else if file_type.is_file()
            && entry
                .extension()
                .and_then(|x| x.to_str())
                .map(|x| x.eq_ignore_ascii_case("md"))
                .unwrap_or(false)
        {
            md_files.push(entry);
        } else if file_type.is_file() {
            // Attachments: every other regular file (hidden files and
            // symlinks are skipped above, as notes are).
            other_files.push(entry);
        }
    }

    for file in md_files {
        if notes.len() >= MAX_NOTES {
            skipped.notes += 1;
            continue;
        }
        if let Some(note) = read_note(&file, parent) {
            notes.push(note);
        }
    }

    for file in other_files {
        if attachments.len() >= MAX_ATTACHMENTS {
            skipped.attachments += 1;
            continue;
        }
        attachments.push(AttachmentFile {
            name: file
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("attachment")
                .to_string(),
            kind: crate::attachments::classify(&file),
            path: file,
            folder: parent,
        });
    }

    for dir in child_dirs {
        if folders.len() >= MAX_FOLDERS {
            // Count the whole subtree as skipped without loading it.
            skipped.folders += 1;
            count_skipped_dir(&dir, skipped);
            continue;
        }
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Folder")
            .to_string();
        let folder_index = folders.len();
        folders.push(Folder {
            name,
            path: Some(dir.clone()),
            parent,
        });
        // Recurse; keep folder even if empty of md (may contain nested
        // notes or attachments).
        load_dir(
            &dir,
            Some(folder_index),
            depth + 1,
            folders,
            notes,
            attachments,
            skipped,
        );
    }

    Some(())
}

/// Count eligible notes/folders/attachments under a folder the scan
/// cap left out (directory entries only, same skip rules).
fn count_skipped_dir(dir: &Path, skipped: &mut ScanSkipped) {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.filter_map(|e| e.ok()) {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if !should_skip_dir(name) {
                skipped.folders += 1;
                count_skipped_dir(&path, skipped);
            }
        } else if file_type.is_file() {
            if path
                .extension()
                .and_then(|x| x.to_str())
                .map(|x| x.eq_ignore_ascii_case("md"))
                .unwrap_or(false)
            {
                skipped.notes += 1;
            } else {
                skipped.attachments += 1;
            }
        }
    }
}

fn read_note(path: &Path, folder: Option<usize>) -> Option<Note> {
    let title = path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("Untitled")
        .to_string();
    Some(Note {
        title,
        source: String::new(),
        frontmatter: None,
        folder,
        path: Some(path.to_path_buf()),
    })
}

/// A snapshot's taken-at time for the restore list, local time.
fn snapshot_date_label(taken_at_ms: u64) -> String {
    let millis = i64::try_from(taken_at_ms).unwrap_or(i64::MAX);
    chrono::DateTime::from_timestamp_millis(millis)
        .map(|utc| {
            utc.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| format!("{taken_at_ms} ms"))
}

/// Map a `{{cursor}}` byte offset in a template's full expanded text
/// to an offset in its body (frontmatter is a byte-for-byte prefix,
/// see `frontmatter::split`). `None` when the marker sat inside the
/// frontmatter, where the editor cannot place a caret.
fn body_cursor_offset(full: &str, body: &str, offset: usize) -> Option<usize> {
    let prefix = full.len().checked_sub(body.len())?;
    offset
        .checked_sub(prefix)
        .filter(|offset| *offset <= body.len())
}

/// A note's frontmatter properties as `tp.frontmatter` values.
fn template_frontmatter(block: Option<&str>) -> Vec<(String, crate::templater::Value)> {
    use crate::properties::PropValue;
    use crate::templater::Value;
    crate::properties::parse(block)
        .into_iter()
        .map(|property| {
            let value = match property.value {
                PropValue::Text(text) | PropValue::Date(text) | PropValue::Raw(text) => {
                    Value::Str(text)
                }
                PropValue::Number(text) => text
                    .parse::<f64>()
                    .map(Value::Num)
                    .unwrap_or(Value::Str(text)),
                PropValue::Bool(value) => Value::Bool(value),
                PropValue::List(items) | PropValue::Tags(items) => {
                    Value::List(items.into_iter().map(Value::Str).collect())
                }
                PropValue::Empty => Value::Null,
            };
            (property.key, value)
        })
        .collect()
}

/// Expand core `{{title}}`/`{{date}}`/`{{time}}`/`{{cursor}}`
/// variables in text that already went through dynamic-template
/// expansion, so a template may mix both syntaxes. A core
/// `{{cursor}}` wins; otherwise the dynamic cursor offset is
/// shifted by however much the core expansion changed the text
/// before it.
fn expand_core_after(
    expanded: crate::templates::Expanded,
    title: &str,
    now: chrono::NaiveDateTime,
) -> crate::templates::Expanded {
    let core = crate::templates::expand(&expanded.text, title, now);
    let cursor = match core.cursor {
        Some(cursor) => Some(cursor),
        None => expanded.cursor.map(|offset| {
            let offset = offset.min(expanded.text.len());
            crate::templates::expand(&expanded.text[..offset], title, now)
                .text
                .len()
        }),
    };
    crate::templates::Expanded {
        text: core.text,
        cursor,
    }
}

/// The dialog field for a template question: prefilled with the
/// prompt's default, or an empty filter for a suggester. Enter
/// submits via the prompt key context.
fn make_template_prompt_field(
    question: &crate::templater::Question,
    cx: &mut Context<NotesApp>,
) -> Entity<TextField> {
    let (placeholder, initial) = match question {
        crate::templater::Question::Prompt { label, default } => {
            (label.clone(), default.clone().unwrap_or_default())
        }
        crate::templater::Question::Suggester { label, .. } => {
            (format!("Filter: {label}"), String::new())
        }
    };
    let field = cx.new(|cx| {
        TextField::new(cx)
            .with_placeholder(placeholder)
            .with_key_context(crate::templater::PROMPT_CONTEXT)
    });
    if !initial.is_empty() {
        field.update(cx, |field, cx| field.set_content(initial, cx));
    }
    field
}

/// The daily note's title (and file stem) for a date: `YYYY-MM-DD`.
pub(crate) fn daily_note_title(date: chrono::NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

/// Where a daily note lives: in the vault's `Daily/` folder when the vault
/// has one, otherwise at the vault root.
pub(crate) fn daily_note_path(vault: &Path, has_daily_folder: bool, title: &str) -> PathBuf {
    let dir = if has_daily_folder {
        vault.join("Daily")
    } else {
        vault.to_path_buf()
    };
    dir.join(format!("{title}.md"))
}

#[cfg(test)]
mod tests {
    use super::{daily_note_path, daily_note_title, inspector_icon_only};

    #[test]
    fn inspector_tabs_go_icon_only_when_narrow() {
        // The 250px default (and the 190px minimum) cannot fit four
        // labelled tabs + close; a widened pane gets labels back.
        assert!(inspector_icon_only(190.0));
        assert!(inspector_icon_only(250.0));
        assert!(!inspector_icon_only(340.0));
        assert!(!inspector_icon_only(460.0));
    }
    use std::path::{Path, PathBuf};

    fn title(year: i32, month: u32, day: u32) -> Option<String> {
        chrono::NaiveDate::from_ymd_opt(year, month, day).map(daily_note_title)
    }

    #[test]
    fn daily_note_title_is_iso_date() {
        assert_eq!(title(2026, 12, 21).as_deref(), Some("2026-12-21"));
        assert_eq!(title(2026, 1, 5).as_deref(), Some("2026-01-05"));
        assert_eq!(title(2024, 2, 29).as_deref(), Some("2024-02-29"));
    }

    #[test]
    fn daily_note_path_prefers_daily_folder() {
        let vault = Path::new("/vault");
        assert_eq!(
            daily_note_path(vault, true, "2026-12-21"),
            PathBuf::from("/vault/Daily/2026-12-21.md")
        );
        assert_eq!(
            daily_note_path(vault, false, "2026-12-21"),
            PathBuf::from("/vault/2026-12-21.md")
        );
    }
}
