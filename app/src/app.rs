//! The app shell, laid out the way Obsidian lays a vault out: a window
//! titlebar the app paints itself, the ribbon, the file explorer, the tab
//! strip and the document, and the outline/backlinks panel on the right.
//!
//! Everything here is the host's: the shell owns the vault, the tabs and the
//! panels, and hands the editor crate only the document it is editing.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use editor::{Document, DocumentEvent, Editor, EditorEvent, Mode};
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
use crate::note_id::NoteId;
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
        AiChatSend,
        SubmitTemplatePrompt,
        CommitBookmarkRename,
        CancelBookmarkRename,
        CommitFileRename,
        CancelFileRename,
        ConfirmSavePrompt,
        CancelSavePrompt,
        ModalFocusNext,
        ModalFocusPrev,
        SettingsSearchJump,
    ]
);

/// Modal key contexts (Wave 11 keyboard/focus): Tab/Shift+Tab cycle
/// the modal's own controls instead of walking focus out from under
/// the scrim. The settings card and the delete/help dialogs claim
/// these contexts; the handler on the root frame cycles the matching
/// control list.
pub(crate) const SETTINGS_CONTEXT: &str = "MindVaultSettings";
/// Settings search field context: Enter jumps to the first result row.
pub(crate) const SETTINGS_SEARCH_CONTEXT: &str = "MindVaultSettingsSearch";
pub(crate) const DIALOG_CONTEXT: &str = "MindVaultDialog";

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
/// Below this inspector width the five text tabs (Outline / Backlinks /
/// Links / Related / Properties + close) no longer fit — at the 250px
/// default they squeezed/overflowed — so the tab bar goes icon-only
/// with tooltips. Above it, labels return.
const INSPECTOR_LABEL_MIN_WIDTH: f32 = 430.0;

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
    /// Stable session identity (see `crate::note_id`): tabs, history
    /// and bookmarks name notes by this, never by Vec index.
    pub(crate) id: NoteId,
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
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    folder: Option<usize>,
    pub(crate) kind: crate::attachments::Kind,
}

/// One open tab's editing state. The document is shared with the editor and
/// keeps its own undo history, so switching tabs does not lose a stroke.
#[derive(Clone)]
pub(crate) struct OpenNote {
    pub(crate) document: Entity<Document>,
    pub(crate) editor: Entity<Editor>,
    scroll: ScrollHandle,
    /// Thumb-drag state for the editor scrollbar overlay (issue
    /// #9); one per tab, like the scroll handle it reports on.
    scroll_bar: scroll::ScrollbarState,
    /// The tab's face: block editor / live preview / source /
    /// reading, with the reading surface's selection and fold
    /// state (Wave 10).
    pub(crate) view: crate::reading::TabView,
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
    other: Strip<NoteId>,
    /// Pin/stack/group state for `other`, swapping with
    /// `NotesApp::tab_state` on focus like the strips do.
    other_state: crate::tab_state::PaneTabState,
    /// Back/forward history for `other`, swapping with
    /// `NotesApp::history` on focus like the strips do, so each
    /// pane navigates its own trail (Obsidian per-leaf history).
    other_history: Vec<NoteId>,
    other_history_at: usize,
}

/// What one tab context menu stands for: the visual pane it was
/// opened in and the tab it acts on (by id, so a reorder behind
/// the menu cannot redirect it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TabMenuKey {
    visual_second: bool,
    id: NoteId,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Outline,
    Backlinks,
    Links,
    /// Local-first AI related notes (see `local_ai.rs`).
    Related,
    Properties,
    /// Global tasks view: every vault task by due bucket (tasks.rs).
    Tasks,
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
    sort_mode: crate::explorer_ops::SortMode,
    /// Manual order + excluded patterns + unsupported visibility,
    /// hashed: everything else the rows depend on besides structure.
    explorer_settings: u64,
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
    Reports,
    Ai,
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

/// Actions appended after the classic explorer menu rows (Wave 9):
/// bulk multi-selection, folder notes, manual-order steps and
/// attachment move/delete. Appended, never inserted, so the classic
/// rows keep their indices; the handler maps `index - base` through
/// the same list the menu was built from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExplorerExtra {
    FolderNote,
    MoveEntryTo,
    DeleteEntry,
    BookmarkSelected,
    MoveSelectedTo,
    DeleteSelected,
    ManualUp,
    ManualDown,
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
    /// Multi-selection delete: the paths are in
    /// [`PendingDelete::bulk_paths`], resolved again at confirm time
    /// so index shifts cannot redirect the delete.
    Bulk,
}

#[derive(Clone, Debug)]
struct PendingDelete {
    kind: PendingDeleteKind,
    name: String,
    path: Option<PathBuf>,
    bulk_paths: Vec<PathBuf>,
    /// Attachments only the deleting note(s) reference, per the
    /// Delete attachments policy (Files & links).
    attachments: Vec<PathBuf>,
    /// Whether confirming also trashes `attachments` (the Ask
    /// policy's checkbox; Always sets it, Never empties the list).
    delete_attachments: bool,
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
    /// Date properties edit through the shared Bezel picker as well
    /// as the text field; picking a day commits immediately.
    date_picker: Option<Entity<ui::date::Calendar>>,
}

/// A property being renamed in the properties pane.
struct PropRename {
    note: usize,
    index: usize,
    key: String,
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
    /// Shown when `kind` is Date; picking a day fills `value_field`.
    date_picker: Entity<ui::date::Calendar>,
}

/// The tag rename/merge dialog (see `app/organise.rs`): the tag
/// being renamed, the new-name field, and candidate contents
/// snapshotted at open for the live preview. Confirming re-reads
/// every note fresh, so the snapshot can never overwrite an edit
/// made while the dialog was up.
struct TagRenameDialog {
    old: String,
    field: Entity<TextField>,
    candidates: Vec<(usize, String, String)>,
}

pub struct NotesApp {
    pub(crate) notes: Vec<Note>,
    folders: Vec<Folder>,
    /// Non-markdown vault files, for the explorer (see `attachments.rs`).
    pub(crate) attachments: Vec<AttachmentFile>,
    /// The image attachment being previewed in the editor area, if any.
    attachment_preview: Option<PathBuf>,
    /// In-app PDF viewer state when the previewed attachment is a
    /// PDF (see `pdf_viewer.rs`); `attachment_preview` stays the
    /// pane-open marker so rename/delete/close logic is shared.
    pdf_viewer: Option<crate::pdf_viewer::PdfViewerState>,
    /// Image viewer / media player state for `attachment_preview`
    /// (Wave 10; see `app/media_pane.rs`).
    media_pane: Option<media_pane::MediaPaneState>,
    /// ffplay-backed playback (Wave 10).
    player: crate::media::Player,
    /// Live audio recording, when the recorder is running (Wave 10).
    pub(crate) recorder: Option<crate::media::Recorder>,
    /// Generation guard for the playback/recording repaint tick.
    media_tick_gen: u64,
    /// Settings text field for the attachments folder.
    attachments_field: Entity<TextField>,
    /// Settings text field for the drawings folder.
    drawings_field: Entity<TextField>,
    /// Settings text fields for the writing aids (word goal and the
    /// insert date/time formats; see `writing.rs`).
    word_goal_field: Entity<TextField>,
    date_format_field: Entity<TextField>,
    time_format_field: Entity<TextField>,
    datetime_format_field: Entity<TextField>,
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
    tabs: Strip<NoteId>,
    /// Pin/stack/group state for the focused pane's strip (see
    /// `tab_state.rs`); the unfocused pane's lives in `SplitPane`.
    tab_state: crate::tab_state::PaneTabState,
    /// The unfocused second pane, when split (see [`SplitPane`]).
    split: Option<SplitPane>,
    /// Second editor for a note active in both panes at once: same
    /// document, own editor/scroll, so the two panes do not fight
    /// over one editor entity. `(note, open)`, created lazily by
    /// `ensure_split_editor`.
    pub(crate) split_editor: Option<(NoteId, OpenNote)>,
    /// Two-step discard guard for closing a pane with dirty notes
    /// that exist only in that pane (mirrors the tab close guard).
    pane_close_guard_armed: bool,
    /// Named workspaces for this vault + the one last saved/loaded.
    workspaces: Vec<crate::layout::Workspace>,
    active_workspace: Option<String>,
    workspace_switcher_open: bool,
    /// Vault-switcher dropdown (status-bar vault name / ribbon):
    /// anchored popover, not the Settings modal.
    vault_switcher_open: bool,
    vault_switcher_cursor: usize,
    vault_switcher_focus_next: bool,
    /// Settings content scroll + pending search-jump anchor.
    settings_scroll: ScrollHandle,
    settings_anchor_pending: std::cell::Cell<bool>,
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
    close_guard_armed: Option<NoteId>,
    /// Same two-step discard, for closing the whole window.
    window_close_guard_armed: bool,
    /// Set when the user confirmed discarding via a second window close,
    /// so the quit flush does not resurrect the discarded edits.
    discard_on_quit: bool,
    /// `on_window_should_close` is registered once, on first render
    /// (`new` has no window).
    window_close_hook_installed: bool,
    /// SHOT_MENU hook fired (first render; menus need a window).
    shot_menu_done: bool,
    bookmarked: HashSet<NoteId>,
    /// Bookmarks++ store (files/headings/blocks/searches/folders in
    /// groups; see `crate::bookmarks`). `bookmarked` above is its
    /// derived note-id cache for explorer/editor marks.
    bookmarks: crate::bookmarks::BookmarkStore,
    bookmarks_menu: ContextMenu<Self, bookmarks_pane::BookmarkMenuKey>,
    bookmark_rename: Option<bookmarks_pane::BookmarkRename>,
    bookmark_focus_next: bool,
    /// Inline file rename in progress (explorer row / inline
    /// title; see `file_ops`). `armed` once the field has held
    /// focus, so losing it (blur) commits.
    file_rename: Option<file_ops::FileRename>,
    file_rename_focus_next: bool,
    file_rename_armed: bool,
    /// In-app save prompt (export/save without the OS dialog).
    save_prompt: Option<file_ops::SavePrompt>,
    save_prompt_focus_next: bool,
    /// The notes visited, and where in them back/forward stands.
    history: Vec<NoteId>,
    history_at: usize,
    /// Cache for resolving a [`NoteId`] to its current index in
    /// `notes`. Entries are validated against the note at the cached
    /// index before use, so structural changes (delete, vault load)
    /// can never make it lie — a stale entry falls back to a scan
    /// and is corrected. Interior mutability because resolution
    /// happens from `&self` render paths.
    note_id_index: std::cell::RefCell<HashMap<NoteId, usize>>,
    pub(crate) left_open: bool,
    pub(crate) right_open: bool,
    pub(crate) left_view: LeftView,
    right_tab: RightTab,
    /// Outline pane (Wave 9): its search field, and the headings
    /// folded in the outline — by block index, for one note at a
    /// time (`outline_folded_note` says whose; another note's
    /// outline starts unfolded). View state, not persisted:
    /// Obsidian keeps outline folds in the pane, not the note.
    outline_filter: Entity<TextField>,
    outline_folded: HashSet<usize>,
    outline_folded_note: Option<usize>,
    /// Backlinks-in-document section collapse (Wave 9): the whole
    /// section and its linked/unlinked halves. View state.
    backlinks_doc_collapsed: bool,
    backlinks_doc_linked_collapsed: bool,
    backlinks_doc_unlinked_collapsed: bool,
    left_width: f32,
    right_width: f32,
    /// Sidebar slide animation (see `crate::sidebar_anim`): the
    /// painted width is the stored width times the eased fraction.
    /// Interior mutability because the sync runs from render paths
    /// that hold `&self` for the paint helpers.
    left_anim: std::cell::RefCell<crate::sidebar_anim::SidebarAnim>,
    right_anim: std::cell::RefCell<crate::sidebar_anim::SidebarAnim>,
    /// First render snaps the animations to the restored layout
    /// (and applies the SHOT_SIDEBAR_ANIM seed) instead of
    /// animating from the constructor defaults.
    sidebar_anim_ready: bool,
    search: Entity<TextField>,
    filter: String,
    /// Ranked-search engine (BM25 + Obsidian operators, `search.rs`).
    /// Interior mutability because the panel renders from `&self` yet
    /// a render may need to sync the index (watcher updates land via
    /// the vault index revision) and persist it.
    search_engine: std::cell::RefCell<crate::search::SearchEngine>,
    /// Keyboard cursor into the current search results (↑/↓ + Enter).
    search_cursor: usize,
    /// AI panel (Wave 13, see `app/ai_pane.rs`): semantic query, chat
    /// input, and the Settings → AI fields. The key field is secure
    /// and write-only; it is cleared on save and never repopulated.
    ai_panel: ai_pane::AiPanelState,
    semantic_query: Entity<TextField>,
    ai_chat_input: Entity<TextField>,
    ai_endpoint_field: Entity<TextField>,
    ai_model_field: Entity<TextField>,
    ai_key_field: Entity<TextField>,
    /// Explorer sort mode + manual order (per vault, write-through;
    /// see `explorer_ops`).
    explorer_sort: crate::explorer_ops::SortMode,
    explorer_manual_order: Vec<String>,
    /// Explorer presentation (tree / navigator), per vault,
    /// write-through like the sort mode.
    explorer_mode: crate::explorer_ops::ExplorerMode,
    /// Navigator mode's selected folder (`None` = vault root). View
    /// state only; the mode itself persists.
    navigator_folder: Option<usize>,
    /// Show unsupported files (archives/unknown) in the explorer.
    show_unsupported_files: bool,
    /// Reveal the active file in the explorer on navigation.
    auto_reveal_active_file: bool,
    /// Excluded-file patterns for this vault (explorer + index +
    /// search honour them; see `explorer_ops::is_excluded`).
    excluded_files: Vec<String>,
    /// Settings text field mirroring `excluded_files` (comma list).
    excluded_field: Entity<TextField>,
    /// Settings search box (nav) and hotkeys filter box; session
    /// state, the query lives in the field.
    settings_search_field: Entity<TextField>,
    hotkey_filter_field: Entity<TextField>,
    /// Files & links / Canvas folder fields (per vault,
    /// write-through like the attachments field).
    new_notes_folder_field: Entity<TextField>,
    canvas_folder_field: Entity<TextField>,
    /// Debounced rescan after excluded patterns change, so files
    /// that stop being excluded reappear without reopening the vault.
    excluded_rescan_task: Option<gpui::Task<()>>,
    /// Multi-selection in the explorer, by vault-relative key
    /// (`explorer_ops::rel_key`); pathless notes use `untitled:<id>`.
    /// Session state, like Obsidian's.
    explorer_selected: std::collections::BTreeSet<String>,
    explorer_anchor: Option<String>,
    drag: DragState,
    reorder: Reorder<NoteId>,
    /// Tab-drag reorder state for the second visual pane's strip.
    reorder_other: Reorder<NoteId>,
    /// Drag-a-tab-between-panes (Bezel `ui::docking`): the pane id
    /// is the visual side (`false` = first/left-or-top, `true` =
    /// second), the item is the dragged tab. Dropping on the other
    /// pane joins it; dropping on an edge splits (or re-axes).
    dock: ui::docking::Dock<bool, NoteId>,
    /// Tab titles for the docking ghost, refreshed each paint —
    /// the ghost closure cannot reach back into the app.
    tab_titles: std::rc::Rc<std::cell::RefCell<HashMap<NoteId, String>>>,
    /// Virtualised search results (variable-height rows: snippets).
    search_list: ui::list::VariableList<String>,
    /// Last (query, cursor) the search list was scrolled for, so
    /// paint only re-scrolls when one of them actually moves.
    search_list_scrolled: std::cell::RefCell<Option<(String, usize)>>,
    /// Virtualised tags / tag-notes lists.
    tags_scroll: gpui::UniformListScrollHandle,
    tag_notes_scroll: gpui::UniformListScrollHandle,
    /// The ribbon's scroll position when the window is too short
    /// for every item (the bottom cluster stays pinned).
    ribbon_scroll: ScrollHandle,
    /// Drag-to-reorder domains for the movable ribbon plugins:
    /// one for the ribbon itself, one for the Settings list
    /// (separate, so a drag cannot cross between surfaces).
    ribbon_plugin_drag: ui::drag::Domain<(), &'static str>,
    settings_plugin_drag: ui::drag::Domain<(), &'static str>,
    /// Right-click menu on a ribbon plugin icon, keyed by id.
    ribbon_menu: ContextMenu<Self, &'static str>,
    /// Where this view's hover fades are painted: the library's one handle for
    /// asking for another frame.
    painter: Painter,
    /// The explorer's keyboard, and where in the flattened rows it stands.
    tree_focus: FocusHandle,
    tree_cursor: usize,
    /// The tab to focus on the next frame. Focus needs a window, and `new`
    /// has none.
    pending_focus: Option<NoteId>,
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
    /// User theme files + CSS snippets found on disk (vault +
    /// global), the enabled file theme / snippets, and the folder
    /// watcher that live-reloads them (see `user_themes.rs`).
    style_catalog: crate::user_themes::Catalog,
    active_user_theme: Option<String>,
    enabled_snippets: Vec<String>,
    style_watcher: Option<crate::user_themes::StyleWatcher>,
    style_watcher_generation: u64,
    /// Editor/reading/monospace fonts + zoom (global state; see
    /// `fonts.rs`). Every change applies live and persists
    /// write-through, like the theme editor above.
    fonts: crate::fonts::FontSettings,
    /// Which font slot's picker list is open in Settings →
    /// Appearance, and its filter field.
    font_picker: Option<crate::fonts::FontSlot>,
    font_filter: Entity<TextField>,
    settings: crate::settings::SettingsState,
    /// Live MCP log modal state (None = closed; see mcp_log_pane.rs).
    mcp_log: Option<mcp_log_pane::McpLogPane>,
    mcp_log_generation: u64,
    /// Linter rules for this vault (see `linter.rs`), persisted in
    /// `.mindvault/state.json`; every Settings → Linter control
    /// writes through immediately.
    linter: crate::linter::LinterConfig,
    /// Loaded spellcheck dictionary, parsed lazily on first use
    /// and dropped when spellcheck is turned off or the dictionary
    /// changes (see `spellcheck.rs`).
    pub(crate) spellcheck: Option<crate::spellcheck::Checker>,
    /// Words ignored in this vault (per-vault state), sorted.
    pub(crate) spellcheck_ignored: Vec<String>,
    /// Ghost-text suggestion state shared with every editor's
    /// provider (see `suggest.rs`). Off = dropped index, no cost.
    pub(crate) suggest: std::rc::Rc<std::cell::RefCell<crate::suggest::SuggestState>>,
    /// Notes whose next document edit is the linter formatting on
    /// save (or a vault lint about to save): the edit syncs the
    /// buffer but must not re-mark the note dirty.
    lint_suppressed: HashSet<usize>,
    pdf_export: crate::pdf_export::PdfExportState,
    export_dialog: crate::export::ExportDialogState,
    publish_dialog: crate::publish::PublishDialogState,
    mermaid_viewer: Option<String>,
    mermaid_viewer_zoom: f32,
    /// Expanded viewer opens fitted to the window; zooming leaves fit.
    mermaid_viewer_fit: bool,
    /// Persisted background choice for the expanded viewer.
    mermaid_viewer_bg: markdown::fence::mermaid::DiagramBackground,
    /// Drawn diagram (markdown fence renderer) + its cache key
    /// (source/background/theme), and the last raster + its scale.
    /// Reused across frames; re-rasterized only when the quantized
    /// scale bucket changes.
    mermaid_viewer_prepared: Option<(u64, markdown::fence::mermaid::PreparedDiagram)>,
    mermaid_viewer_raster: Option<(u64, f32, std::sync::Arc<gpui::RenderImage>)>,
    mermaid_viewer_pan: gpui::Point<gpui::Pixels>,
    mermaid_viewer_drag: Option<(gpui::Point<gpui::Pixels>, gpui::Point<gpui::Pixels>)>,
    /// Import wizard overlay state (Wave 10; see `app/import_pane.rs`).
    import_wizard: Option<import_pane::ImportWizard>,
    /// Mermaid diagram editor overlay state (Wave 10).
    diagram_editor: Option<import_pane::DiagramEditor>,
    explorer_menu: ContextMenu<Self, ExplorerMenu>,
    editor_menu: ContextMenu<Self, ()>,
    /// Status-bar details overflow (characters / reading time /
    /// backlinks / word goal live here, not in the bar).
    status_menu: ContextMenu<Self, ()>,
    /// Breadcrumb segment / history dropdowns, keyed by a slug
    /// naming the segment (`folder:<rel>`, `history:back`, …).
    breadcrumb_menu: ContextMenu<Self, String>,
    tabs_menu: ContextMenu<Self, ()>,
    /// Right-click menu on one tab (pin/group/stacked/close…).
    tab_menu: ContextMenu<Self, TabMenuKey>,
    /// Tab-group editor overlay: the group being renamed/recoloured
    /// in the focused pane, its name field, and focus-on-open.
    tab_group_editing: Option<String>,
    tab_group_name_field: Entity<TextField>,
    tab_group_focus_next: bool,
    /// Horizontal scroll of the stacked-columns area, per visual
    /// pane, plus a reveal-the-active-column request (paint takes
    /// `&self`, hence the `Cell`).
    stacked_scroll: [ScrollHandle; 2],
    stacked_reveal: std::cell::Cell<bool>,
    file_list_scroll: gpui::UniformListScrollHandle,
    readable_line_length: bool,
    /// Toast/snackbar queue (replaces status-bar notice text).
    toasts: crate::toast::ToastQueue,
    /// Retry closures behind toast action buttons, by token.
    toast_actions: HashMap<u64, toast::ToastRetry>,
    next_toast_action: u64,
    /// Generation of the armed toast wake-up timer; each arm
    /// supersedes the previous one.
    toast_timer_gen: u64,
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
    /// Sync dialog state: git sync + WebDAV/S3 remote (see `sync_panel.rs`).
    pub(crate) sync_panel: crate::sync_panel::SyncPanelState,
    /// LAN sync controller for the open vault (Settings → Sync;
    /// see `lan_sync.rs` / `app/sync_pane.rs`).
    pub(crate) lan_sync: crate::lan_sync::LanSync,
    /// Bumped on every LAN-sync stop/restart so a stale drain
    /// loop exits (the watcher-generation pattern).
    lan_sync_generation: u64,
    /// Debounce generation for device-name edits (restarting the
    /// server per keystroke would drop live sessions).
    lan_name_debounce: u64,
    /// Settings → Sync device-name field (write-through).
    lan_device_name_field: Entity<TextField>,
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
    /// Synthetic strip identity of the vault-statistics center
    /// tab. Minted once per session like a note id, so the tab
    /// rides the ordinary strip (pin/group/split/drag) while
    /// `note_index` resolves it to no note; persistence uses
    /// `layout::STATS_TAB_PATH`. At most one such tab exists
    /// across both panes: opening focuses the existing one.
    stats_tab_id: NoteId,
    /// Optional study features (flashcards / study mode / task
    /// reminders; see app/study_features.rs).
    feat: study_features::FeatState,
    /// The delete awaiting confirmation, if the dialog is up.
    pending_delete: Option<PendingDelete>,
    /// Vault-wide index over every `.md` file (see `vault_index.rs`), so
    /// search and backlinks cover notes that were never opened. Built on
    /// a background thread per vault, then updated incrementally.
    pub(crate) index: crate::vault_index::VaultIndex,
    /// Bumped on every vault switch so a stale background build is dropped.
    index_generation: u64,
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
    /// Property selected in the all-properties section; the section
    /// then lists the notes carrying it.
    selected_property: Option<String>,
    /// Which vault-health report the Reports panel shows.
    report_kind: crate::organise::ReportKind,
    /// Which vault-statistics tab is showing.
    stats_tab: crate::organise::StatsTab,
    /// Tag rename/merge dialog, when open.
    tag_rename: Option<TagRenameDialog>,
    /// Reports + statistics as last computed, keyed by index
    /// revision (see `organise_data`).
    organise_cache: std::cell::RefCell<
        Option<(
            u64,
            std::rc::Rc<crate::organise::Reports>,
            std::rc::Rc<crate::organise::VaultStats>,
        )>,
    >,
    /// All-properties summaries as last computed, keyed by (index
    /// revision, dirty-frontmatter fingerprint).
    prop_cache: std::cell::RefCell<
        Option<(
            (u64, u64),
            std::rc::Rc<Vec<crate::organise::PropertySummary>>,
        )>,
    >,
    /// Property value being edited / add-property form, if open.
    prop_edit: Option<PropEdit>,
    prop_add: Option<PropAdd>,
    prop_rename: Option<PropRename>,
    /// Search box filtering the vault property library.
    prop_filter: Entity<TextField>,
    /// Focus the property field once the frame that shows it is laid out.
    focus_prop_next: bool,
    /// The graph pane, when open (see `graph_view.rs`). It replaces
    /// the editor area; navigating to a note closes it.
    graph: Option<crate::graph_view::GraphState>,
    /// Persisted per-vault graph settings; the open pane mirrors
    /// these and every control writes through (see `graph.rs`).
    graph_settings: crate::graph::GraphSettings,
    /// The slides presentation overlay, when presenting (see
    /// `slides.rs`). A child entity, not state rendered inline:
    /// slide markdown callbacks read this app, which panics while
    /// the app entity is leased for its own render. Covers the
    /// whole window; Esc closes it.
    slides: Option<Entity<crate::slides::SlidesView>>,
    /// The mind map pane, when open (see `mindmap_view.rs`).
    /// Replaces the editor area, like the graph.
    mindmap: Option<crate::mindmap_view::MindMapState>,
    /// Persisted per-vault visual-surface settings (mind-map
    /// wikilinks, slides speaker default); written through on change.
    visual_settings: crate::visual::VisualSettings,
    /// The canvas pane, when a `.canvas` file is open (see
    /// `canvas_pane.rs`). Replaces the editor area, like the graph.
    canvas_pane: Option<crate::canvas_pane::CanvasPane>,
    /// The reader-mode web viewer pane, when open (see `web.rs` /
    /// `app/web_pane.rs`). Replaces the editor area, like the graph.
    web_pane: Option<web_pane::WebPane>,
    /// Optional web features modal (clipper/citations/share).
    feat_web: Option<feat_web_pane::FeatWebModal>,
    /// Link preview metadata + fetch queue behind bookmark/hover
    /// cards; interior-mutable because previews are asked at paint.
    web_previews: std::cell::RefCell<web_pane::PreviewStore>,
    /// The armed debounced canvas save; replacing it cancels the old.
    canvas_autosave_task: Option<gpui::Task<()>>,
    /// Focus the board on the next frame (opening needs a window).
    focus_canvas_next: bool,
    /// Board context menu, opened on the render after the event.
    /// The base pane, when a `.base` file is open (see `bases.rs`).
    /// Replaces the editor area, like the canvas. View edits write
    /// through to the file at once, so it holds no dirty state.
    base_pane: Option<crate::bases::BasePane>,
    /// The todo board pane, when a `.todo` board is loaded (see
    /// `todo_board.rs`). Unlike the base it owns a synthetic tab
    /// (below); the pane is the loaded board's state, kept while
    /// other tabs are in front and rendered only when its tab is
    /// active in a strip. Edits write through at once.
    pub(crate) todo_pane: Option<crate::todo_board::TodoPane>,
    /// Synthetic tab id -> board path for every board tab opened
    /// this session (the Vault-statistics tab pattern, one per
    /// board). Session-only: layout persistence does not know
    /// these ids yet, so board tabs do not survive a restart.
    pub(crate) todo_tabs: Vec<(NoteId, PathBuf)>,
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
    /// Quick switcher overlay state (see `switcher.rs`): the query
    /// field, active row, and the entry snapshot taken on open.
    pub(crate) switcher_open: bool,
    pub(crate) switcher: crate::switcher::SwitcherState,
    /// Files opened through the quick switcher, most recent first
    /// (per-vault state; written through on every switcher open).
    pub(crate) recent_files: Vec<PathBuf>,
    /// True while the vault index build runs (switcher footer note).
    pub(crate) index_building: bool,
    /// Find/replace bar state (see `find_replace.rs`).
    pub(crate) find: crate::find_replace::FindState,
    /// Vault-wide search & replace dialog state (see
    /// `vault_replace.rs`).
    pub(crate) vault_replace: crate::vault_replace::VaultReplaceState,
    /// Persisted hotkey overrides + Commander pins/macros (global).
    hotkey_overrides: crate::commands::Overrides,
    /// Named hotkey profiles + the active one's name (global;
    /// Settings → Migration). The live overrides above mirror the
    /// active profile; switching saves them back first.
    hotkey_profiles: Vec<crate::obsidian_import::HotkeyProfile>,
    active_hotkey_profile: Option<String>,
    /// Obsidian config import state (Settings → Migration): the
    /// dry-run plan, its report, and the profile-name field.
    obsidian_import: obsidian_pane::ObsidianImportState,
    commander: crate::commands::Commander,
    /// Formatting toolbar above the editor (global, on by default).
    formatting_toolbar: bool,
    /// Macro being built in Settings → Hotkeys: name field + steps.
    macro_name_field: Entity<TextField>,
    macro_draft_steps: Vec<String>,
    /// Command whose chord is being captured in Settings → Hotkeys.
    capturing_command: Option<&'static str>,
    /// Feedback line in Settings → Hotkeys (conflicts, confirmations).
    hotkey_message: Option<String>,
    /// Settings → Hotkeys filter chip (session state, like Obsidian's).
    /// Keyboard focus handles for stateless controls (settings nav,
    /// hotkey rows, dialog buttons), keyed by a stable name so a
    /// control keeps its identity — and its focus — across frames.
    /// Interior mutability because painting takes `&self` (Wave 11
    /// keyboard/focus: `ui::focus::focusable` needs an app-owned
    /// handle per control).
    key_focus: std::cell::RefCell<std::collections::HashMap<String, FocusHandle>>,
    /// Which-key hint panel: shown while the primary modifier is held
    /// alone past a short delay; `whichkey_generation` invalidates the
    /// pending show timer when the modifier state changes first.
    whichkey: crate::commands::WhichKey,
    whichkey_generation: u64,
    /// Window-activation watcher: focus loss dismisses which-key
    /// (the modifier release may happen in another window).
    whichkey_activation: Option<gpui::Subscription>,
    /// Bezel `ui::pending` which-key overlay for multi-stroke
    /// sequences, created on first render (it needs the window).
    pending_keys: Option<Entity<ui::pending::PendingKeys>>,
    /// Focus the settings nav / delete dialog's Cancel on the next
    /// frame (opening has no window to focus with).
    focus_settings_next: bool,
    delete_focus_done: bool,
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
    /// The calendar pane's jump-to-date picker (Bezel
    /// `ui::date::Calendar`, shared with date properties).
    calendar_jump: Entity<ui::date::Calendar>,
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
    /// Global capture / voice / backup modal + fields (system_features.rs).
    pub(crate) system: crate::system_features::SystemFeatures,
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
    /// Local AI embedding index + related-rows cache (see
    /// `local_ai.rs` / `app/inspector.rs`). Interior mutability
    /// because painting takes `&self` yet a paint may sync the
    /// index (incrementally) and persist it.
    local_ai: std::cell::RefCell<crate::local_ai::LocalAiCache>,
    /// OCR search / link suggestions / duplicates state (feat_index.rs).
    feat_index: feat_index::FeatIndexState,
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
    /// Status-bar selection counts for `(note, revision, selection)`.
    status_selection_counts: std::cell::RefCell<Option<(usize, u64, Selection, usize, usize)>>,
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
    /// Plugin registry/browser (Wave 12): last fetched index,
    /// its status line, and the browser's fields. Session state;
    /// the registry URL itself persists per vault in
    /// `plugin_settings.registry_url` (write-through).
    plugin_registry_entries: Vec<crate::plugin_registry::RegistryEntry>,
    plugin_registry_status: String,
    plugin_registry_busy: bool,
    plugin_search_field: Entity<TextField>,
    plugin_registry_url_field: Entity<TextField>,
    plugin_install_url_field: Entity<TextField>,
    /// Plugin id whose Uninstall button is armed (second click
    /// confirms); cleared on any other plugin action.
    plugin_pending_uninstall: Option<String>,
    /// Recently closed tabs, most recent last: (path, title) so a
    /// reopen survives index shifts from deletes. Session state.
    closed_tabs: Vec<(Option<PathBuf>, String)>,
    /// Auto-update state (see `update.rs` / `app/update_pane.rs`):
    /// the banner, download progress and the dismissed version.
    updater: crate::update::Updater,
    /// Settings -> Updates custom feed URL field (write-through).
    update_custom_url_field: Entity<TextField>,
    /// This window's id in the multi-window registry (Wave 13;
    /// see `crate::multi_window`).
    pub(crate) window_id: crate::multi_window::AppWindowId,
    /// The shared vault hub for the open vault, if any: one
    /// watcher/index-snapshot/dirty-buffer set per vault, shared
    /// by every window on it.
    pub(crate) shared_vault: Option<std::sync::Arc<crate::multi_window::SharedVault>>,
    /// True while applying a sibling window's broadcast change:
    /// suppresses re-broadcast (echo) and the link rewriting the
    /// originating window already did.
    applying_shared_change: bool,
    /// Broadcasts queued by paths with no `cx` at hand (link
    /// rewrites write files from `&mut self` helpers); flushed
    /// on the next render / watcher drain.
    pending_shared_broadcasts: Vec<crate::watcher::VaultChange>,
}

use diff_view::{DiffDisplayRow, DiffNoticeTone, DiffRow, DiffViewMode};

/// Which face of a note's git history is showing: the per-commit
/// diff, the time-machine scrub (read-only preview of the note at
/// each commit), or blame (who last touched each line).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HistoryPane {
    #[default]
    Diff,
    /// Rendered markdown of the note at the selected commit.
    Preview,
    TimeMachine,
    Blame,
}

impl HistoryPane {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Diff => "Diff",
            Self::Preview => "Preview",
            Self::TimeMachine => "Time machine",
            Self::Blame => "Blame",
        }
    }
}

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
    pane: HistoryPane,
    /// Time-machine read-only preview of the note at the selected
    /// commit (display-capped; restore re-reads the full version).
    preview: Option<String>,
    /// Hash `preview` belongs to, so scrubbing back is instant and
    /// a stale background load cannot paint over a newer scrub.
    preview_for: Option<String>,
    preview_loading: bool,
    blame: Vec<crate::git::BlameLine>,
    blame_loading: bool,
    blame_error: Option<String>,
    blame_scroll: gpui::UniformListScrollHandle,
    /// Expand-context width (unchanged lines around hunks).
    context: u32,
    /// Search-in-diff field + stepper position within matches.
    search: Entity<TextField>,
    search_current: usize,
}

impl NotesApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let startup_started = std::time::Instant::now();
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
        let semantic_query =
            cx.new(|cx| TextField::new(cx).with_placeholder("Describe it in plain words…"));
        cx.subscribe(&semantic_query, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        let ai_chat_input = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Ask about your vault…")
                .with_key_context(ai_pane::AI_CHAT_CONTEXT)
        });
        let ai_endpoint_field =
            cx.new(|cx| TextField::new(cx).with_placeholder("https://api.openai.com/v1"));
        cx.subscribe(&ai_endpoint_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                if value != this.settings.ai.endpoint {
                    this.settings.ai.endpoint = value;
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();
        let ai_model_field = cx.new(|cx| TextField::new(cx).with_placeholder("gpt-4o-mini"));
        cx.subscribe(&ai_model_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                if value != this.settings.ai.model {
                    this.settings.ai.model = value;
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();
        let ai_key_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("sk-…")
                .with_secure(true)
        });
        let workspace_name_field =
            cx.new(|cx| TextField::new(cx).with_placeholder("Workspace name…"));
        let tab_group_name_field = cx.new(|cx| TextField::new(cx).with_placeholder("Group name…"));
        let prop_filter = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Search properties\u{2026}")
                .with_label("Search properties")
        });
        cx.subscribe(&prop_filter, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        let outline_filter = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Search outline…")
                .with_label("Search outline")
        });
        cx.subscribe(&outline_filter, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        let calendar_jump = crate::calendar_view::make_picker(None, "Pick a date…", cx);
        cx.subscribe(&calendar_jump, |this, _, event, cx| {
            if let ui::date::CalendarEvent::Selected(date) = event
                && let Some(date) = crate::calendar_view::naive_date(*date)
            {
                this.calendar = crate::calendar_view::CalendarState {
                    year: chrono::Datelike::year(&date),
                    month: chrono::Datelike::month(&date),
                };
                this.open_daily_for_date(date, cx);
            }
        })
        .detach();
        let graph_filter = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Filter notes…")
                .with_label("Filter graph notes")
        });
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
        let switcher = crate::switcher::SwitcherState::new(cx);
        cx.subscribe(&switcher.query, |this, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                this.switcher.active = 0;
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
        let vault_replace = crate::vault_replace::VaultReplaceState::new(cx);
        for field in [
            &vault_replace.query,
            &vault_replace.replacement,
            &vault_replace.filter,
        ] {
            cx.subscribe(field, |this, _, event, cx| {
                if let FieldEvent::Changed(_) = event {
                    this.vault_replace_fields_changed(cx);
                }
            })
            .detach();
        }
        let capture = crate::quick_capture::CaptureState::new(cx);
        let system = crate::system_features::SystemFeatures::new(cx);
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
            // A zoom chord immediately before quit may not have
            // rendered yet; persist it before the flush.
            this.sync_zoom_from_editor(cx);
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

        // LAN-sync device-name field, same write-through pattern
        // (restore sets the setting before the field, so an equal
        // value is the restore echo, not a user edit).
        let lan_device_name_field = cx.new(|cx| TextField::new(cx).with_placeholder("This device"));
        cx.subscribe(&lan_device_name_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                this.lan_device_name_changed(value, cx);
            }
        })
        .detach();

        // Excluded-files settings field, same write-through pattern:
        // restore sets the patterns before the field, so an equal
        // parsed value is the restore echo, not a user edit.
        let excluded_field =
            cx.new(|cx| TextField::new(cx).with_placeholder("archive, *.tmp, drafts/**"));
        cx.subscribe(&excluded_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let patterns = crate::explorer_ops::parse_patterns(field.read(cx).content());
                if patterns != this.excluded_files {
                    this.set_excluded_files(patterns, cx);
                }
            }
        })
        .detach();

        // Writing-aids settings fields, same write-through pattern:
        // restore sets the setting before the field, so an equal
        // value is the restore echoing back, not a user edit.
        let word_goal_field = cx.new(|cx| TextField::new(cx).with_placeholder("Off"));
        cx.subscribe(&word_goal_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                let goal = value.trim().parse::<u32>().unwrap_or(0);
                if goal != this.settings.word_goal {
                    this.settings.word_goal = goal;
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();
        let date_format_field =
            cx.new(|cx| TextField::new(cx).with_placeholder(crate::writing::DEFAULT_DATE_FORMAT));
        date_format_field.update(cx, |field, cx| {
            field.set_content(crate::writing::DEFAULT_DATE_FORMAT, cx)
        });
        cx.subscribe(&date_format_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                if value != this.settings.date_format {
                    this.settings.date_format = value;
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();
        let time_format_field =
            cx.new(|cx| TextField::new(cx).with_placeholder(crate::writing::DEFAULT_TIME_FORMAT));
        time_format_field.update(cx, |field, cx| {
            field.set_content(crate::writing::DEFAULT_TIME_FORMAT, cx)
        });
        cx.subscribe(&time_format_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                if value != this.settings.time_format {
                    this.settings.time_format = value;
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();
        let datetime_format_field = cx
            .new(|cx| TextField::new(cx).with_placeholder(crate::writing::DEFAULT_DATETIME_FORMAT));
        datetime_format_field.update(cx, |field, cx| {
            field.set_content(crate::writing::DEFAULT_DATETIME_FORMAT, cx)
        });
        cx.subscribe(&datetime_format_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                if value != this.settings.datetime_format {
                    this.settings.datetime_format = value;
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
        let macro_name_field = cx.new(|cx| TextField::new(cx).with_placeholder("Macro name…"));
        let obsidian_import = obsidian_pane::ObsidianImportState::new(cx);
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
        let font_filter = cx.new(|cx| TextField::new(cx).with_placeholder("Filter fonts…"));
        cx.subscribe(&font_filter, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        let settings_search_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Search settings\u{2026}")
                .with_key_context(SETTINGS_SEARCH_CONTEXT)
        });
        cx.subscribe(&settings_search_field, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        // Plugin browser fields (Wave 12): registry URL writes
        // through to per-vault plugin settings on every edit (the
        // restore/sync echo compares equal and is a no-op); search
        // and install-URL are session-only.
        let plugin_search_field =
            cx.new(|cx| TextField::new(cx).with_placeholder("Search plugins\u{2026}"));
        cx.subscribe(&plugin_search_field, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        let plugin_registry_url_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Registry index URL (https://\u{2026}/plugins.json)")
        });
        cx.subscribe(&plugin_registry_url_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().trim().to_string();
                if value != this.plugin_settings.registry_url {
                    this.plugin_settings.registry_url = value;
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();
        let plugin_install_url_field = cx.new(|cx| {
            TextField::new(cx).with_placeholder("Plugin .zip URL (https://\u{2026}/plugin.zip)")
        });
        let update_custom_url_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("https://example.com/mindvault/releases/latest.json")
                .with_label("Custom update URL")
        });
        cx.subscribe(&update_custom_url_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                if value != this.settings.update_custom_url {
                    this.settings.update_custom_url = value;
                    this.settings.update_etag.clear();
                    this.settings.update_cached_feed.clear();
                    this.updater.feed_test_result = None;
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();
        let hotkey_filter_field =
            cx.new(|cx| TextField::new(cx).with_placeholder("Filter hotkeys\u{2026}"));
        cx.subscribe(&hotkey_filter_field, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        let new_notes_folder_field =
            cx.new(|cx| TextField::new(cx).with_placeholder("(vault root)"));
        cx.subscribe(&new_notes_folder_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                if value != this.settings.new_notes_folder {
                    this.settings.new_notes_folder = value;
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();
        let canvas_folder_field = cx.new(|cx| TextField::new(cx).with_placeholder("(vault root)"));
        cx.subscribe(&canvas_folder_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                if value != this.settings.canvas_folder {
                    this.settings.canvas_folder = value;
                    this.persist_state(cx);
                    cx.notify();
                }
            }
        })
        .detach();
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

        // Drag-a-tab-between-panes: the ghost names the tab being
        // carried, from the title map paint keeps fresh.
        let tab_titles: std::rc::Rc<std::cell::RefCell<HashMap<NoteId, String>>> =
            std::rc::Rc::default();
        let dock = {
            let titles = tab_titles.clone();
            ui::docking::Dock::new(Painter::of(cx), move |id, _window, _cx| {
                let title = titles
                    .borrow()
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| "Note".to_string());
                ui::drag::ghost_label("tab-drag-ghost", title).into_any_element()
            })
        };
        let mut this = Self {
            notes: Vec::new(),
            folders: Vec::new(),
            attachments: Vec::new(),
            attachment_preview: None,
            pdf_viewer: None,
            media_pane: None,
            player: crate::media::Player::new(),
            recorder: None,
            media_tick_gen: 0,
            attachments_field,
            drawings_field,
            word_goal_field,
            date_format_field,
            time_format_field,
            datetime_format_field,
            vault_path: None,
            vault_name: "No vault opened".into(),
            recent_vaults: Vec::new(),
            attachments_folder: None,
            expanded: HashSet::new(),
            open: HashMap::new(),
            tabs: Strip::new(),
            tab_state: crate::tab_state::PaneTabState::default(),
            split: None,
            split_editor: None,
            pane_close_guard_armed: false,
            workspaces: Vec::new(),
            active_workspace: None,
            workspace_switcher_open: false,
            vault_switcher_open: false,
            vault_switcher_cursor: 0,
            vault_switcher_focus_next: false,
            settings_scroll: ScrollHandle::new(),
            settings_anchor_pending: std::cell::Cell::new(false),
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
            shot_menu_done: false,
            bookmarked: HashSet::new(),
            bookmarks: crate::bookmarks::BookmarkStore::default(),
            bookmarks_menu: ContextMenu::default(),
            bookmark_rename: None,
            bookmark_focus_next: false,
            file_rename: None,
            file_rename_focus_next: false,
            file_rename_armed: false,
            save_prompt: None,
            save_prompt_focus_next: false,
            history: Vec::new(),
            history_at: 0,
            note_id_index: std::cell::RefCell::new(HashMap::new()),
            left_open: true,
            right_open: true,
            left_view: LeftView::Files,
            right_tab: RightTab::Outline,
            outline_filter,
            outline_folded: HashSet::new(),
            outline_folded_note: None,
            backlinks_doc_collapsed: false,
            backlinks_doc_linked_collapsed: false,
            backlinks_doc_unlinked_collapsed: false,
            left_width: 342.0,
            right_width: 250.0,
            left_anim: std::cell::RefCell::new(crate::sidebar_anim::SidebarAnim::new(true)),
            right_anim: std::cell::RefCell::new(crate::sidebar_anim::SidebarAnim::new(true)),
            sidebar_anim_ready: false,
            search,
            filter: String::new(),
            search_engine: std::cell::RefCell::new(crate::search::SearchEngine::default()),
            search_cursor: 0,
            ai_panel: ai_pane::AiPanelState::default(),
            semantic_query,
            ai_chat_input,
            ai_endpoint_field,
            ai_model_field,
            ai_key_field,
            explorer_sort: crate::explorer_ops::SortMode::default(),
            explorer_manual_order: Vec::new(),
            explorer_mode: crate::explorer_ops::ExplorerMode::default(),
            navigator_folder: None,
            show_unsupported_files: true,
            auto_reveal_active_file: false,
            excluded_files: Vec::new(),
            excluded_field,
            settings_search_field,
            hotkey_filter_field,
            new_notes_folder_field,
            canvas_folder_field,
            excluded_rescan_task: None,
            explorer_selected: std::collections::BTreeSet::new(),
            explorer_anchor: None,
            drag: DragState::default(),
            reorder: Reorder::new(),
            reorder_other: Reorder::new(),
            dock,
            tab_titles,
            // Top-anchored: a fresh query opens at the first hit,
            // not tail-following to the last one.
            search_list: ui::list::VariableList::top_anchored(),
            search_list_scrolled: std::cell::RefCell::new(None),
            tags_scroll: gpui::UniformListScrollHandle::default(),
            tag_notes_scroll: gpui::UniformListScrollHandle::default(),
            ribbon_scroll: ScrollHandle::new(),
            ribbon_plugin_drag: ui::drag::Domain::new(),
            settings_plugin_drag: ui::drag::Domain::new(),
            ribbon_menu: ContextMenu::default(),
            painter: Painter::of(cx),
            tree_focus: cx.focus_handle(),
            tree_cursor: 0,
            pending_focus: None,
            focus_search_next: false,
            window_title: "MindVault".into(),
            // Placeholder until the persisted theme installs below;
            // a SHOT_THEME/SHOT_APPEARANCE override replaces it after
            // restore (see the screenshot hooks).
            theme_name: "MindVault Default Dark",
            custom_theme: initial_custom,
            saved_themes: initial_saved,
            active_custom_theme: initial_global.active_custom_theme.clone(),
            theme_pickers,
            theme_name_field,
            theme_open_slot: None,
            theme_message: None,
            style_catalog: crate::user_themes::Catalog::default(),
            active_user_theme: initial_global.active_user_theme.clone(),
            enabled_snippets: initial_global.enabled_snippets.clone(),
            style_watcher: None,
            style_watcher_generation: 0,
            fonts: Self::fonts_from_global(&initial_global),
            font_picker: None,
            font_filter,
            settings: crate::settings::SettingsState::default(),
            mcp_log: None,
            mcp_log_generation: 0,
            pdf_export: crate::pdf_export::PdfExportState::new(cx),
            export_dialog: crate::export::ExportDialogState::default(),
            publish_dialog: crate::publish::PublishDialogState::default(),
            mermaid_viewer: None,
            mermaid_viewer_zoom: 1.0,
            mermaid_viewer_fit: true,
            mermaid_viewer_bg: markdown::fence::mermaid::DiagramBackground::Theme,
            mermaid_viewer_prepared: None,
            mermaid_viewer_raster: None,
            mermaid_viewer_pan: gpui::Point::default(),
            mermaid_viewer_drag: None,
            import_wizard: None,
            diagram_editor: None,
            explorer_menu: ContextMenu::default(),
            editor_menu: ContextMenu::default(),
            status_menu: ContextMenu::default(),
            breadcrumb_menu: ContextMenu::default(),
            tabs_menu: ContextMenu::default(),
            tab_menu: ContextMenu::default(),
            tab_group_editing: None,
            tab_group_name_field,
            tab_group_focus_next: false,
            stacked_scroll: [ScrollHandle::new(), ScrollHandle::new()],
            stacked_reveal: std::cell::Cell::new(false),
            file_list_scroll: gpui::UniformListScrollHandle::default(),
            readable_line_length: false,
            toasts: crate::toast::ToastQueue::default(),
            toast_actions: HashMap::new(),
            next_toast_action: 0,
            toast_timer_gen: 0,
            help_open: false,
            git_status: crate::git::GitStatusMap::default(),
            git_status_generation: 0,
            git_status_loading: false,
            git_status_pending: false,
            git_panel: crate::git_panel::GitPanelState::new(cx),
            sync_panel: crate::sync_panel::SyncPanelState::new(cx),
            lan_sync: crate::lan_sync::LanSync::new(),
            lan_sync_generation: 0,
            lan_name_debounce: 0,
            lan_device_name_field,
            watcher: None,
            watcher_generation: 0,
            own_writes: crate::watcher::OwnWrites::default(),
            disk_hashes: HashMap::new(),
            conflicts: HashSet::new(),
            missing: HashSet::new(),
            watcher_status: None,
            version_history: None,
            history_tab_active: false,
            stats_tab_id: NoteId::next(),
            feat: study_features::FeatState::new(cx),
            pending_delete: None,
            index: crate::vault_index::VaultIndex::default(),
            index_generation: 0,
            index_building: false,
            index_pending: HashSet::new(),
            vault_truncation: None,
            watcher_queue: std::collections::VecDeque::new(),
            backlinks_count_cache: std::cell::RefCell::new(None),
            snapshot_browser: None,
            recovery_last_sync: None,
            recovery_task: None,
            selected_tag: None,
            collapsed_tags: HashSet::new(),
            selected_property: None,
            report_kind: crate::organise::ReportKind::Orphans,
            stats_tab: crate::organise::StatsTab::Overview,
            tag_rename: None,
            organise_cache: std::cell::RefCell::new(None),
            prop_cache: std::cell::RefCell::new(None),
            prop_edit: None,
            prop_add: None,
            prop_rename: None,
            prop_filter,
            focus_prop_next: false,
            graph: None,
            graph_settings: crate::graph::GraphSettings::default(),
            slides: None,
            mindmap: None,
            visual_settings: crate::visual::VisualSettings::default(),
            linter: crate::linter::LinterConfig::default(),
            spellcheck: None,
            spellcheck_ignored: Vec::new(),
            suggest: std::rc::Rc::new(std::cell::RefCell::new(
                crate::suggest::SuggestState::default(),
            )),
            lint_suppressed: HashSet::new(),
            base_pane: None,
            todo_pane: None,
            todo_tabs: Vec::new(),
            canvas_pane: None,
            web_pane: None,
            feat_web: None,
            web_previews: std::cell::RefCell::new(web_pane::PreviewStore::default()),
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
            switcher_open: false,
            switcher,
            recent_files: Vec::new(),
            find,
            vault_replace,
            hotkey_overrides: crate::commands::Overrides::new(),
            hotkey_profiles: Vec::new(),
            active_hotkey_profile: None,
            obsidian_import,
            commander: crate::commands::Commander::default(),
            formatting_toolbar: true,
            macro_name_field,
            macro_draft_steps: Vec::new(),
            capturing_command: None,
            hotkey_message: None,
            key_focus: std::cell::RefCell::new(std::collections::HashMap::new()),
            whichkey: crate::commands::WhichKey::default(),
            whichkey_generation: 0,
            whichkey_activation: None,
            pending_keys: None,
            focus_settings_next: false,
            delete_focus_done: false,
            templates_folder: crate::templates::DEFAULT_FOLDER.to_string(),
            templates_field,
            periodic: crate::periodic::PeriodicConfig::default(),
            periodic_fields,
            periodic_template_boxes,
            calendar: crate::calendar_view::CalendarState::default(),
            calendar_jump,
            template_picker_open: false,
            templater_allow_execution: false,
            template_prompt: None,
            last_period: None,
            capture,
            system,
            persist_ready: false,
            restoring_state: false,
            task_dialog: None,
            links_cache: std::cell::RefCell::new(None),
            local_ai: std::cell::RefCell::new(crate::local_ai::LocalAiCache::default()),
            feat_index: feat_index::FeatIndexState::default(),
            perf: crate::perf::PerfOverlay::new(cx),
            tree_cache: std::cell::RefCell::new(None),
            tags_cache: std::cell::RefCell::new(None),
            status_counts: std::cell::RefCell::new(None),
            status_selection_counts: std::cell::RefCell::new(None),
            file_icons: crate::iconize::IconMap::new(),
            note_folds: crate::folding::FoldMap::new(),
            icon_picker,
            icon_target: None,
            icon_cache: std::cell::RefCell::new(std::collections::HashMap::new()),
            terminal,
            plugins: crate::plugins::PluginHost::default(),
            plugin_settings: crate::plugins::PluginVaultSettings::default(),
            plugin_setting_fields: HashMap::new(),
            plugin_registry_entries: Vec::new(),
            plugin_registry_status: String::new(),
            plugin_registry_busy: false,
            plugin_search_field,
            plugin_registry_url_field,
            plugin_install_url_field,
            plugin_pending_uninstall: None,
            closed_tabs: Vec::new(),
            updater: crate::update::Updater::default(),
            update_custom_url_field,
            // Placeholder, replaced by registration below before
            // `new` returns; the registry is the only minter.
            window_id: crate::multi_window::AppWindowId(0),
            shared_vault: None,
            applying_shared_change: false,
            pending_shared_broadcasts: Vec::new(),
        };
        this.window_id = crate::multi_window::register_window(cx.entity().downgrade());
        // Release = window gone (close guard already ran, or the
        // entity was dropped headless): unregister + promote a
        // sibling to watcher owner. Idempotent with the guard.
        cx.on_release(|this, cx| this.unregister_from_registry(cx))
            .detach();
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
        // Process-global host slots (wikilinks, tasks fence,
        // mermaid viewer, writing, spellcheck): single slots, so
        // the active window owns them and re-claims on activation
        // (see `install_global_hosts` / `multi_window`).
        crate::multi_window::claim_global_host(this.window_id);
        this.install_global_hosts(cx);
        // While Settings → Hotkeys is capturing a chord, keystrokes are
        // intercepted before any binding can fire them (rebinding Ctrl+S
        // must not save). Inert the rest of the time.
        let capture_handle = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event, window, cx| {
            if let Some(app) = capture_handle.upgrade() {
                // This interceptor is registered before any editor's,
                // so it runs first: while a host dialog (or hotkey
                // capture) owns the keyboard, vim stands down and Esc
                // reaches the dialog instead of the mode machine.
                let (consumed, modal) = app.update(cx, |this, cx| {
                    // Hotkey capture first; then Obsidian's
                    // reading toggle, which must win over the
                    // editor's own Ctrl/Cmd+E (inline code) only
                    // while the document itself holds focus.
                    let consumed = this.capture_keystroke(&event.keystroke, cx)
                        || this.mermaid_viewer_keystroke(&event.keystroke, cx)
                        || this.reading_keystroke(&event.keystroke, window, cx);
                    (consumed, this.vim_modal_open())
                });
                editor::set_vim_suspended(modal, cx);
                if consumed {
                    cx.stop_propagation();
                }
            }
        })
        .detach();
        this.settings.glass_opacity = initial_global.glass_opacity.min(100);
        let name = initial_global
            .theme_name
            .as_deref()
            .filter(|name| crate::themes::find_def(name).is_some())
            .unwrap_or("MindVault Default Dark")
            .to_string();
        // No persist here: restore below re-reads the global
        // file, and writing defaults over it first would lose
        // the very settings being restored. A screenshot theme
        // override installs after restore, over this.
        // Startup breakdown marks (Wave 14): fields/entities so
        // far, then theme, then vault restore, then the rest.
        let startup_fields_ms =
            u64::try_from(startup_started.elapsed().as_millis()).unwrap_or(u64::MAX);
        this.install_theme_inner(&name, cx, false);
        let startup_theme_ms = u64::try_from(startup_started.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .saturating_sub(startup_fields_ms);
        let global = crate::vault_config::load_global();
        this.recent_vaults = crate::vault_config::recent_vault_paths(&global);
        // `$MINDVAULT_VAULT` wins (same override the CLI honours; CI
        // smoke launches seed a vault this way), then the testing
        // default `tenp_vault` beside this crate, then last opened.
        let env_vault = std::env::var_os("MINDVAULT_VAULT")
            .map(PathBuf::from)
            .filter(|p| p.is_dir());
        let default_vault = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tenp_vault");
        let vault_path = env_vault
            .or_else(|| default_vault.is_dir().then_some(default_vault))
            .or_else(|| {
                global
                    .vault_path
                    .as_ref()
                    .map(PathBuf::from)
                    .filter(|p| p.is_dir())
            });
        if let Some(path) = &vault_path {
            crate::diagnostics::breadcrumb(&format!("vault opened: {}", path.display()));
        }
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
        let startup_restore_ms = u64::try_from(startup_started.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .saturating_sub(startup_fields_ms + startup_theme_ms);
        this.settings.startup_breakdown = vec![
            ("fields & entities".to_string(), startup_fields_ms),
            ("theme install".to_string(), startup_theme_ms),
            ("vault restore".to_string(), startup_restore_ms),
        ];
        // SHOT_THEME=<name> / SHOT_APPEARANCE=dark|light /
        // SHOT_GLASS_OPACITY=<0-100>: photograph that theme, winning
        // over the persisted one restore just installed (the old
        // behaviour let restore clobber SHOT_APPEARANCE, so light
        // shots rendered the saved dark theme). In-memory only:
        // persist_state stands down while an override is in force.
        // Seed hooks below (SHOT_THEMES etc.) still win if combined.
        if let Some(shot) = crate::themes::shot_override() {
            if let Some(opacity) = shot.glass_opacity {
                this.settings.glass_opacity = opacity;
            }
            this.install_theme_inner(shot.name, cx, false);
            this.sync_theme_pickers(cx);
        }
        // SHOT_ZOOM=<percent>: document zoom seeded in memory
        // (25..500), for zoom-range screenshots. Never persisted:
        // persist_state stands down under shot overrides, and the
        // seed runs after restore.
        if let Ok(raw) = std::env::var("SHOT_ZOOM")
            && let Ok(percent) = raw.parse::<f32>()
        {
            this.fonts.set_zoom_factor(percent / 100.0);
            this.apply_fonts(cx);
        }
        // SHOT_MERMAID_VIEWER=<percent>: expanded diagram viewer
        // open at that zoom on a seeded flowchart.
        if let Ok(raw) = std::env::var("SHOT_MERMAID_VIEWER")
            && let Ok(percent) = raw.parse::<f32>()
        {
            this.mermaid_viewer = Some(
                "flowchart TD\n    A[Start] --> B{Zoomed?}\n    B -->|yes| C[Crisp at 500%]\n    B -->|no| D[Zoom in]".to_string(),
            );
            this.mermaid_viewer_zoom = (percent / 100.0).clamp(0.25, 6.0);
        }
        // Screenshot hooks for the headless shot example (cf. SHOT_APPEARANCE):
        // SHOT_PALETTE=1 opens the command palette, SHOT_HOTKEYS=1 opens
        // Settings on the Hotkeys tab.
        // SHOT_SEARCH=<query> opens the search panel seeded with the
        // query, for the shot example (ranked results + snippets).
        // SHOT_OUTLINE_JUMP=<block>: outline open + animated jump
        // to that block (pair with SHOT_SETTLE_MS to catch the
        // glide / highlight flash mid-flight).
        if let Ok(block) = std::env::var("SHOT_OUTLINE_JUMP") {
            if let Ok(block) = block.parse::<usize>() {
                this.right_open = true;
                this.right_tab = RightTab::Outline;
                if let Some(open) = this.active_open().cloned() {
                    open.editor.update(cx, |editor, cx| {
                        editor.select_to_top_animated(
                            Selection::at(Cursor::new(block, Part::Body, 0)),
                            true,
                            cx,
                        );
                    });
                }
            }
        }
        if let Ok(query) = std::env::var("SHOT_SEARCH") {
            this.left_open = true;
            this.left_view = LeftView::Search;
            this.filter = query.clone();
            this.search
                .update(cx, |field, cx| field.set_content(query, cx));
        }
        // SHOT_SEMANTIC=<query>: AI panel on the Semantic tab seeded
        // with the query (Wave 13). SHOT_AI=semantic|chat|tags picks
        // the tab; =chat also seeds a ready status + a mock exchange
        // in memory (no keychain, no network, nothing persists).
        if let Ok(query) = std::env::var("SHOT_SEMANTIC") {
            this.left_open = true;
            this.left_view = LeftView::Ai;
            this.ai_panel.tab = ai_pane::AiTab::Semantic;
            this.semantic_query
                .update(cx, |field, cx| field.set_content(query, cx));
        }
        if let Ok(tab) = std::env::var("SHOT_AI") {
            this.left_open = true;
            this.left_view = LeftView::Ai;
            this.ai_panel.tab = match tab.as_str() {
                "chat" => ai_pane::AiTab::Chat,
                "tags" => ai_pane::AiTab::Tags,
                _ => ai_pane::AiTab::Semantic,
            };
            if tab == "chat" {
                this.settings.ai.enabled = true;
                *this.ai_panel.key_state.borrow_mut() = Some(Ok(true));
                this.ai_panel.context_titles = vec!["Watering plants while travelling".to_string()];
                this.ai_panel.messages = vec![
                    crate::ai::ChatMessage::new(
                        "user",
                        "How do I keep my plants alive on a long trip?",
                    ),
                    crate::ai::ChatMessage::new(
                        "assistant",
                        "From “Watering plants while travelling”: self-watering pots keep houseplants alive on a long trip, and a neighbour can top up the reservoir every week.",
                    ),
                ];
            }
        }
        if std::env::var_os("SHOT_PALETTE").is_some() {
            this.palette_open = true;
        }
        // SHOT_FEAT_WEB=clip|citation|share: the optional web
        // features modal, seeded (no network, nothing persists).
        if let Ok(kind) = std::env::var("SHOT_FEAT_WEB") {
            let seed = match kind.as_str() {
                "citation" => "10.1038/s41586-020-2649-2",
                "share" => "",
                _ => "https://example.com/article",
            };
            this.shot_open_feat_web(&kind, seed, cx);
        }
        // SHOT_EXPORT=1: the print & export dialog (Wave 10), with
        // live pandoc/lp detection rows.
        if std::env::var_os("SHOT_EXPORT").is_some() {
            this.export_dialog.refresh_detection();
            this.export_dialog.open = true;
        }
        // SHOT_PUBLISH=1: the Publish dialog (Wave 12), seeded with
        // the active note selected. SHOT_URI=<mindvault://…> routes
        // a URI once the first frame has a window.
        if std::env::var_os("SHOT_PUBLISH").is_some() {
            this.open_publish_dialog(cx);
        }
        if let Ok(raw) = std::env::var("SHOT_URI") {
            crate::uri::set_pending_uri(raw);
        }
        // SHOT_SWITCHER=<query> opens the quick switcher seeded with
        // the query (empty value: the recent-files list), for the
        // shot example. The snapshot refreshes itself once the vault
        // index build lands, so SHOT_SETTLE_MS shows aliases/headings.
        if let Ok(query) = std::env::var("SHOT_SWITCHER") {
            this.switcher_open = true;
            this.switcher
                .query
                .update(cx, |field, cx| field.set_content(query, cx));
        }
        // SHOT_ICON_SCALE=<percent> / SHOT_ZOOM=<points>: icon-size
        // setting / document zoom seeded in memory (never
        // persisted), for icon-scaling shots. Applies through the
        // same funnel as Ctrl +/- and the Settings stepper.
        if let Ok(raw) = std::env::var("SHOT_ICON_SCALE") {
            if let Ok(percent) = raw.parse::<f32>() {
                this.fonts.icon_scale = percent / 100.0;
                this.fonts.sanitize();
            }
        }
        if let Ok(raw) = std::env::var("SHOT_ZOOM") {
            if let Ok(points) = raw.parse::<f32>() {
                this.fonts.zoom = points;
                this.fonts.sanitize();
            }
        }
        if std::env::var_os("SHOT_ICON_SCALE").is_some() || std::env::var_os("SHOT_ZOOM").is_some()
        {
            this.apply_fonts(cx);
        }
        // SHOT_LINE_HEIGHT=<factor>: line-height setting seeded in
        // memory (never persisted), for line-height shots.
        if let Ok(raw) = std::env::var("SHOT_LINE_HEIGHT")
            && let Ok(factor) = raw.parse::<f32>()
        {
            this.fonts.line_height = factor;
            this.fonts.sanitize();
            this.apply_fonts(cx);
        }
        // SHOT_SETTINGS=<tab>: Settings open on the named tab
        // (general/editor/appearance/templates/linter/plugins/
        // hotkeys/about, plus any tab added later by name), for
        // settings-completeness before/after shots on one seed.
        if let Ok(tab) = std::env::var("SHOT_SETTINGS") {
            if let Some(tab) = crate::settings::SettingsTab::from_id(&tab) {
                this.settings.open = true;
                this.settings.tab = tab;
                // SHOT_SETTINGS=sync: seed a paired, connected
                // phone + pairing code so the page photographs
                // populated. In-memory only, no listener started.
                if tab == crate::settings::SettingsTab::Sync {
                    this.seed_lan_sync_shot(cx);
                }
            }
        }
        // SHOT_PLUGIN_PAGE=<plugin id>: Settings → Core plugins
        // open on that plugin's page. SHOT_PLUGINS_OFF=<id,id>:
        // those built-in plugins seeded off (ribbon shot). Neither
        // persists.
        if let Ok(id) = std::env::var("SHOT_PLUGIN_PAGE") {
            if let Some(plugin) = crate::builtin_plugins::by_id(&id) {
                this.settings.open = true;
                this.settings.tab = crate::settings::SettingsTab::CorePlugins;
                this.settings.core_plugin_page = Some(plugin.id);
            }
        }
        if let Ok(ids) = std::env::var("SHOT_PLUGINS_OFF") {
            this.settings.core_disabled = crate::builtin_plugins::sanitize_disabled(
                ids.split(',').map(|id| id.trim().to_string()),
            );
        }
        // SHOT_PLUGIN_ORDER=<id,id,...>: movable ribbon order
        // seeded (sanitised) for reorder screenshots.
        if let Ok(ids) = std::env::var("SHOT_PLUGIN_ORDER") {
            this.settings.plugin_order = crate::builtin_plugins::sanitize_order(
                &ids.split(',')
                    .map(|id| id.trim().to_string())
                    .collect::<Vec<_>>(),
            );
        }
        // SHOT_SETTINGS_WINDOW=<tab>: Settings in its own window
        // (Wave 15), seeded through the standing preference so
        // the render interception opens the real window; shot.rs
        // captures it beside the main frame. Never persisted.
        if let Ok(tab) = std::env::var("SHOT_SETTINGS_WINDOW") {
            if let Some(tab) = crate::settings::SettingsTab::from_id(&tab) {
                this.settings.settings_in_window = true;
                this.settings.open = true;
                this.settings.tab = tab;
            }
        }
        // SHOT_LOCALE=<system|en|bn|es|de>: interface language
        // seeded in memory (Wave 14 i18n), e.g. with
        // SHOT_SETTINGS=about. SHOT_CHANGELOG=1 expands the
        // About changelog. Neither persists.
        if let Ok(locale) = std::env::var("SHOT_LOCALE") {
            this.settings.locale = crate::i18n::Locale::from_id(&locale);
        }
        if std::env::var_os("SHOT_CHANGELOG").is_some() {
            this.settings.show_changelog = true;
        }
        // SHOT_VAULT_SWITCHER=1: vault dropdown open.
        // SHOT_SETTINGS_JUMP=<tab>:<title>: search-jump landed row.
        if std::env::var_os("SHOT_VAULT_SWITCHER").is_some() {
            this.vault_switcher_open = true;
        }
        // SHOT_TOAST=export|error|stack|gaps: seeded toast cards
        // (gaps = progress + error/Retry + success stack).
        if let Ok(mode) = std::env::var("SHOT_TOAST") {
            match mode.as_str() {
                "error" => this.show_error(
                    "Export failed",
                    &"Permission denied writing to Downloads (os error 13)",
                    cx,
                ),
                "gaps" => this.seed_toast_shot(cx),
                "stack" => {
                    this.show_notice("Vault synced", cx);
                    this.show_notice(
                        "Exported DBMS Final Exam Summer 2026 - Solutions to /home/jaber/Downloads/DBMS-Final.html",
                        cx,
                    );
                }
                _ => this.show_notice(
                    "Exported DBMS Final Exam Summer 2026 - Solutions to /home/jaber/Downloads/DBMS-Final.html",
                    cx,
                ),
            }
        }
        // SHOT_SYSTEM=<capture|voice|backup>: system-features modal open.
        if let Ok(kind) = std::env::var("SHOT_SYSTEM") {
            let modal = match kind.as_str() {
                "voice" => crate::system_features::SysModal::Voice,
                "backup" => crate::system_features::SysModal::Backup,
                _ => crate::system_features::SysModal::Capture,
            };
            this.open_system_modal(modal, cx);
        }
        // SHOT_STATS=<overview|writing|links|tags|health>:
        // statistics tab open on that analytics tab.
        if let Ok(tab) = std::env::var("SHOT_STATS")
            && let Some(tab) = crate::organise::StatsTab::from_id(&tab)
        {
            this.stats_tab = tab;
            this.open_stats_tab(cx);
        }
        // SHOT_FEAT=flashcards|study: study-feature tabs seeded
        // in memory (never persisted) for their screenshots.
        if let Ok(mode) = std::env::var("SHOT_FEAT") {
            let kind = match mode.as_str() {
                "study" => Some(study_features::FeatTab::Study),
                "flashcards" => Some(study_features::FeatTab::Flashcards),
                _ => None,
            };
            if let Some(kind) = kind {
                this.seed_feat_shot(kind, cx);
            }
        }
        // Task-reminder background check (only while its plugin
        // is on; the loop stops itself when turned off).
        this.arm_feat_timers(cx);
        if let Ok(raw) = std::env::var("SHOT_SETTINGS_JUMP")
            && let Some((tab, title)) = raw.split_once(':')
            && let Some(tab) = crate::settings::SettingsTab::from_id(tab)
        {
            this.settings.open = true;
            this.jump_to_setting_row(tab, title, cx);
        }
        // SHOT_SETTINGS_QUERY=<text>: settings search seeded, for
        // the search-results shot. SHOT_HOTKEY_FILTER=<chip id>
        // seeds the hotkeys filter chip.
        if let Ok(query) = std::env::var("SHOT_SETTINGS_QUERY") {
            this.settings.open = true;
            this.settings_search_field
                .update(cx, |field, cx| field.set_content(query, cx));
        }
        if let Ok(chip) = std::env::var("SHOT_HOTKEY_FILTER") {
            this.settings.open = true;
            this.settings.tab = crate::settings::SettingsTab::Hotkeys;
            this.settings.hotkey_filter = crate::commands::HotkeyFilter::from_id(&chip);
        }
        if std::env::var_os("SHOT_HOTKEYS").is_some() {
            this.settings.open = true;
            this.settings.tab = crate::settings::SettingsTab::Hotkeys;
            this.focus_settings_next = true;
        }
        // SHOT_WHICHKEY=1: the hold-the-modifier which-key hint panel.
        if std::env::var_os("SHOT_WHICHKEY").is_some() {
            this.whichkey = crate::commands::WhichKey::Visible;
        }
        // SHOT_CMD=main|palette|hotkeys: Wave 11 command surfaces
        // seeded in memory (pins on every surface, one macro,
        // formatting toolbar on) for the shot example.
        if let Ok(mode) = std::env::var("SHOT_CMD") {
            this.commander.ribbon = vec!["daily-note".into(), "graph-global".into()];
            this.commander.titlebar = vec!["quick-switcher".into(), "new-note".into()];
            this.commander.statusbar = vec!["toggle-terminal".into(), "show-word-count".into()];
            this.commander.palette = vec!["daily-note".into(), "toggle-bold".into()];
            this.commander.macros = vec![crate::commands::Macro {
                name: "Save + daily".into(),
                steps: vec!["save-all-notes".into(), "daily-note".into()],
            }];
            this.formatting_toolbar = true;
            match mode.as_str() {
                "palette" => this.palette_open = true,
                "hotkeys" => {
                    this.settings.open = true;
                    this.settings.tab = crate::settings::SettingsTab::Hotkeys;
                }
                _ => {}
            }
        }
        // SHOT_MCP=1: Settings → General with the MCP toggles seeded
        // on, so the capability switches photograph without a
        // compositor. Seeded in memory after restore; run the shot
        // against a seeded/temp vault (a later write-through would
        // otherwise persist the seeded toggles).
        // SHOT_SYNC=1: the Sync dialog seeded in memory (git sync on,
        // WebDAV target, one conflict, dry-run plan) for the Wave 12
        // screenshot. Nothing persists, no network/keychain.
        if std::env::var_os("SHOT_SYNC").is_some() {
            this.seed_sync_shot(cx);
        }
        // SHOT_GIT=panel|commit|time-machine|blame: Wave 13 git-native
        // surfaces against a seeded git vault (real snapshot/history/
        // blame from the vault on disk; nothing is committed/stashed).
        if let Ok(mode) = std::env::var("SHOT_GIT") {
            match mode.as_str() {
                "panel" => this.show_git_panel(cx),
                "commit" => this.open_git_commit_dialog(cx),
                "time-machine" | "blame" => {
                    if let Some(note) = this
                        .active_note()
                        .or_else(|| (0..this.notes.len()).find(|&n| this.note_path(n).is_some()))
                    {
                        let pane = if mode == "blame" {
                            HistoryPane::Blame
                        } else {
                            HistoryPane::TimeMachine
                        };
                        this.open_history_pane_for_note(note, pane, cx);
                    }
                }
                _ => {}
            }
        }
        if std::env::var_os("SHOT_MCP").is_some() {
            this.settings.open = true;
            this.settings.tab = crate::settings::SettingsTab::General;
            this.settings.mcp_enabled = true;
            this.settings.mcp_allow_write = true;
            this.settings.mcp_allow_destructive = true;
            this.settings.mcp_allow_admin = true;
        }
        // SHOT_MCP_LOG=1: the live MCP log modal with seeded entries
        // (in memory only; the vault's real log file is untouched).
        if std::env::var_os("SHOT_MCP_LOG").is_some() {
            this.settings.mcp_enabled = true;
            this.open_mcp_log(cx);
            this.seed_mcp_log_shot();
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
        // SHOT_INDENT=1: Settings -> Editor with the indent /
        // auto-pair / strict-line-breaks rows seeded (spaces,
        // width 2, pairing on, strict on) for the Wave 8 shot.
        // In-memory only: nothing persists.
        if std::env::var_os("SHOT_INDENT").is_some() {
            this.settings.open = true;
            this.settings.tab = crate::settings::SettingsTab::Editor;
            this.settings.indent_use_tabs = false;
            this.settings.indent_tab_width = 2;
            this.settings.auto_pair = true;
            this.settings.strict_line_breaks = true;
        }
        // SHOT_PLUGINS=1: Settings -> Plugins, for the plugin-host
        // screenshot (seeded vault with the example plugin enabled).
        if std::env::var_os("SHOT_PLUGINS").is_some() {
            this.settings.open = true;
            this.settings.tab = crate::settings::SettingsTab::Plugins;
            this.seed_plugin_registry_shot(cx);
        }
        // SHOT_PALETTE_QUERY=<text>: command palette open with the
        // query seeded (plugin-command palette shot).
        // SHOT_PLUGIN_CMD=<plugin-id>:<command-id>: run that plugin
        // command once after restore, so its effect (notice, editor
        // edit) photographs. Run against a seeded/temp vault: the
        // command is real, only the trigger is seeded.
        if let Ok(query) = std::env::var("SHOT_PALETTE_QUERY") {
            this.palette_open = true;
            this.palette
                .query
                .update(cx, |field, cx| field.set_content(query, cx));
        }
        if let Ok(spec) = std::env::var("SHOT_PLUGIN_CMD")
            && let Some((plugin_id, command_id)) = spec.split_once(':')
        {
            let (plugin_id, command_id) = (plugin_id.to_string(), command_id.to_string());
            this.run_plugin_command(&plugin_id, &command_id, cx);
        }
        // SHOT_THEMES=1: Settings → Appearance with a seeded custom
        // theme (violet accent, slate tint, rounder corners) so the
        // theme editor photographs without a compositor. In-memory
        // only: nothing here persists.
        if std::env::var_os("SHOT_THEMES").is_some() {
            this.seed_theme_editor_shot(cx);
        }
        // SHOT_USER_THEMES=1: Settings -> Appearance with a seeded
        // user-theme browser + snippet list (in-memory catalog).
        if std::env::var_os("SHOT_USER_THEMES").is_some() {
            this.seed_user_themes_shot(cx);
        }
        // SHOT_FONTS=1: Settings → Appearance → Fonts seeded with
        // large sizes + zoom, for the font-settings screenshot.
        // In-memory only: nothing here persists.
        if std::env::var_os("SHOT_FONTS").is_some() {
            this.seed_fonts_shot(cx);
        }
        // SHOT_EDITOR_ALIGN=left|centered: editor column alignment
        // for the left-default screenshot pair (MD 2026-12-23).
        // In-memory only; line numbers stay at their default (off).
        if let Ok(align) = std::env::var("SHOT_EDITOR_ALIGN") {
            this.readable_line_length = true;
            this.settings.editor_alignment = match align.as_str() {
                "centered" => crate::settings::EditorAlignment::Centered,
                _ => crate::settings::EditorAlignment::Left,
            };
            this.settings.line_numbers = false;
        }
        // SHOT_STATS=1 shows the developer overlay (collapsed) for its
        // screenshot without flipping the persisted toggle;
        // SHOT_STATS=expanded seeds demo history + the expanded card.
        if let Ok(spec) = std::env::var("SHOT_STATS") {
            this.settings.show_stats = true;
            this.perf.seed_demo(spec == "expanded", cx);
        }
        // SHOT_IMPORT=1 opens the import wizard; SHOT_IMPORT=<path>
        // also seeds that source and runs the dry-run preview, so
        // the shot photographs a real plan. Preview only: the shot
        // never confirms, nothing is written.
        // SHOT_OBSIDIAN=<path>: Settings → Migration with the
        // dry-run report for that vault/.obsidian seeded (preview
        // only; the shot never applies). SHOT_OBSIDIAN=1 just opens
        // the tab.
        if let Ok(spec) = std::env::var("SHOT_OBSIDIAN") {
            this.settings.open = true;
            this.settings.tab = crate::settings::SettingsTab::Migration;
            if spec != "1" {
                this.seed_obsidian_import(&spec, cx);
            }
        }
        // SHOT_FILE_OPS=rename|title|save: inline rename field in
        // the explorer, inline-title editing, or the in-app save
        // prompt (MD 2026-12-23 file-ops fixes). In-memory only.
        if let Ok(mode) = std::env::var("SHOT_FILE_OPS") {
            match mode.as_str() {
                "rename" => {
                    if let Some(note) = this.active_note() {
                        this.start_rename_note(note, cx);
                    }
                }
                "title" => {
                    if let Some(note) = this.active_note() {
                        this.start_rename_title(note, cx);
                    }
                }
                "new" => {
                    // New note inside the first folder, title focused.
                    if !this.folders.is_empty() {
                        this.add_note_in(Some(0), cx);
                    }
                }
                "save" => {
                    let dir = this
                        .vault_path
                        .clone()
                        .unwrap_or_else(|| PathBuf::from("."));
                    this.open_save_prompt(
                        "Export note",
                        dir,
                        "note.html".to_string(),
                        "html",
                        file_ops::SaveAction::Bytes {
                            contents: Vec::new(),
                        },
                        cx,
                    );
                }
                _ => {}
            }
        }
        if let Ok(spec) = std::env::var("SHOT_IMPORT") {
            this.open_import_wizard(cx);
            if spec != "1" {
                this.seed_import_source(&spec, cx);
            }
        }
        // SHOT_MERMAID_EDITOR=1 opens the diagram editor on the
        // flowchart template with the gallery open.
        if std::env::var_os("SHOT_MERMAID_EDITOR").is_some() {
            this.open_diagram_editor(crate::mermaid_editor::TEMPLATES[0].source, cx);
            this.seed_diagram_gallery(cx);
        }
        // SHOT_MERMAID_VIEWER=theme|white|dark|transparent[:zoom]: expanded
        // viewer on a sequence diagram, for background/crispness shots.
        if let Ok(spec) = std::env::var("SHOT_MERMAID_VIEWER") {
            let (mode, zoom) = match spec.split_once(':') {
                Some((mode, zoom)) => (mode, zoom.parse::<f32>().ok()),
                None => (spec.as_str(), None),
            };
            this.mermaid_viewer_bg = markdown::fence::mermaid::DiagramBackground::from_str(mode);
            this.mermaid_viewer = Some(
                "sequenceDiagram\n    actor User\n    participant Auth\n    participant DB\n    User->>Auth: Login(user, pass)\n    alt Valid credentials\n        Auth->>DB: Fetch profile\n        DB-->>Auth: Profile data\n        Auth-->>User: 200 OK (JWT)\n    else Invalid credentials\n        Auth-->>User: 401 Unauthorized\n    end\n    loop Every 5m\n        User->>Auth: Refresh token\n    end\n    opt MFA enabled\n        Auth-->>User: Send OTP\n    end\n    par Audit\n        Auth->>DB: Log event\n    and Metrics\n        Auth->>DB: Increment counter\n    end"
                    .to_string(),
            );
            this.mermaid_viewer_fit = zoom.is_none();
            if let Some(zoom) = zoom {
                this.mermaid_viewer_zoom = zoom;
            }
        }
        // SHOT_PROPERTIES=1 / SHOT_REPORTS=1 / SHOT_VAULT_STATS=1:
        // the Wave 9 organisation panes (properties view, reports,
        // vault statistics) for their screenshots.
        if let Ok(mode) = std::env::var("SHOT_PROPERTIES") {
            this.right_open = true;
            this.right_tab = RightTab::Properties;
            this.settings.properties_in_document = crate::settings::PropertiesDisplay::Visible;
            // empty|filled|picker: seed in memory only, for the
            // properties redesign screenshots.
            if matches!(mode.as_str(), "empty" | "filled" | "picker")
                && let Some(note) = this.active_note()
            {
                let library = "---\ncourse: CSE 301\nsemester: 5th\nexam_date: 2026-12-25\ntotal_marks: 100\ntags: [exam]\n---\n";
                for (index, other) in this.notes.iter_mut().enumerate() {
                    if index != note && index < 4 {
                        other.frontmatter = Some(library.to_string());
                    }
                }
                for index in 0..this.notes.len().min(4) {
                    if index != note {
                        this.dirty.insert(index);
                    }
                }
                if let Some(current) = this.notes.get_mut(note) {
                    current.frontmatter = match mode.as_str() {
                        "filled" => Some(
                            "---\ncourse: CSE 301\nexam_date: 2026-12-25\ndone: true\ntags: [exam, chapter-3]\naliases: [OS notes]\n---\n"
                                .to_string(),
                        ),
                        _ => None,
                    };
                }
                this.dirty.insert(note);
                if mode == "picker" {
                    this.start_add_property(cx);
                }
            }
        }
        // SHOT_NAV=navigator|calendar|prop-date: Wave 11 navigation
        // surfaces (navigator explorer, calendar pane with the
        // jump-to-date picker, a date property being edited).
        // In-memory only; nothing persists.
        if let Ok(mode) = std::env::var("SHOT_NAV") {
            match mode.as_str() {
                "navigator" => {
                    this.left_open = true;
                    this.left_view = LeftView::Files;
                    this.explorer_mode = crate::explorer_ops::ExplorerMode::Navigator;
                    // Select the first folder with notes so the
                    // preview list is populated in the shot.
                    this.navigator_folder = this
                        .folders
                        .iter()
                        .position(|folder| folder.parent.is_none())
                        .filter(|folder| this.notes.iter().any(|note| note.folder == Some(*folder)))
                        .or_else(|| this.notes.iter().find_map(|note| note.folder));
                }
                "calendar" => {
                    this.left_open = true;
                    this.left_view = LeftView::Calendar;
                    this.right_open = true;
                    this.right_tab = RightTab::Properties;
                }
                "prop-date" => {
                    this.right_open = true;
                    this.right_tab = RightTab::Properties;
                    if let Some(note) = this.active_note() {
                        let date_index = this.notes.get(note).and_then(|current| {
                            crate::properties::parse(current.frontmatter.as_deref())
                                .iter()
                                .position(|prop| {
                                    matches!(prop.value, crate::properties::PropValue::Date(_))
                                })
                        });
                        if let Some(index) = date_index {
                            this.start_edit_property(note, index, cx);
                        }
                    }
                }
                _ => {}
            }
        }
        if std::env::var_os("SHOT_REPORTS").is_some() {
            this.left_open = true;
            this.left_view = LeftView::Reports;
        }
        if std::env::var_os("SHOT_VAULT_STATS").is_some() {
            this.open_stats_tab(cx);
        }
        // SHOT_TODO=board|modal|empty|light|narrow|custom: a rich
        // seeded `.todo` board (temp file, real parse/open path).
        // `light` pairs with SHOT_APPEARANCE=light, `narrow` with
        // SHOT_WIDTH — same board, photographed under those.
        if let Ok(mode) = std::env::var("SHOT_TODO") {
            this.seed_todo_shot(&mode, cx);
        }
        // SHOT_WEB_VIEWER=1 / SHOT_LINK_CARD=1: Wave 10 reader pane
        // and enriched bookmark card, seeded from fixture HTML
        // through the real extractor/preview (no network).
        if std::env::var_os("SHOT_WEB_VIEWER").is_some() {
            this.seed_web_viewer_shot(cx);
        }
        if std::env::var_os("SHOT_LINK_CARD").is_some() {
            this.seed_link_card_shot(cx);
        }
        // SHOT_VIM=1 enables vim mode in memory (normal mode, status
        // indicator + block caret) for its screenshot; SHOT_VIM=visual
        // also enters visual mode with a selection swept out.
        // In-memory only: nothing persists.
        if let Ok(mode) = std::env::var("SHOT_VIM") {
            this.settings.vim_enabled = true;
            this.apply_vim_to_editors(cx);
            if mode == "visual"
                && let Some(open) = this.active_open().map(|open| open.editor.clone())
            {
                open.update(cx, |editor, cx| {
                    editor.set_vim_mode(editor::VimMode::Visual, cx);
                    let head = editor.selection().head;
                    editor.select(
                        Selection::new(
                            head,
                            markdown::Cursor::new(head.block, head.part, head.offset + 24),
                        ),
                        cx,
                    );
                });
            }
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
        // SHOT_VAULT_REPLACE=<find>|<replace>[|<filter>] opens the
        // vault search & replace dialog seeded and previewed, for
        // the shot example. Preview only: nothing is written.
        if let Ok(spec) = std::env::var("SHOT_VAULT_REPLACE") {
            let mut parts = spec.splitn(3, '|');
            let find = parts.next().unwrap_or_default().to_string();
            let replace = parts.next().unwrap_or_default().to_string();
            let filter = parts.next().unwrap_or_default().to_string();
            this.vault_replace
                .query
                .update(cx, |field, cx| field.set_content(find, cx));
            this.vault_replace
                .replacement
                .update(cx, |field, cx| field.set_content(replace, cx));
            if !filter.is_empty() {
                this.vault_replace
                    .filter
                    .update(cx, |field, cx| field.set_content(filter, cx));
            }
            this.open_vault_replace(cx);
            this.refresh_vault_replace_preview(cx);
            // One match unchecked, so the per-match confirm state
            // photographs too (in-memory only).
            this.toggle_vault_replace_match(0, 0, cx);
        }
        // SHOT_BLOCKS=1: seed secondary carets down the active note
        // (multi-cursor) and focus its editor, so the gutter handle
        // and the extra caret bars photograph. In-memory only.
        if std::env::var_os("SHOT_BLOCKS").is_some()
            && let Some(open) = this.active_open().map(|open| open.editor.clone())
        {
            if let Some(note) = this.active_note() {
                this.pending_focus = this.note_id(note);
            }
            open.update(cx, |editor, cx| {
                for block in 1..=3 {
                    editor.add_caret(markdown::Cursor::new(block, Part::Body, 4), cx);
                }
            });
        }
        // SHOT_MULTI_OCCURRENCE=1: Ctrl/Cmd+D twice over the active
        // note — word at the caret selected, next occurrence added —
        // so multi-selection washes photograph. In-memory only.
        if std::env::var_os("SHOT_MULTI_OCCURRENCE").is_some()
            && let Some(open) = this.active_open().map(|open| open.editor.clone())
        {
            if let Some(note) = this.active_note() {
                this.pending_focus = this.note_id(note);
            }
            open.update(cx, |editor, cx| {
                editor.select_next_occurrence(cx);
                editor.select_next_occurrence(cx);
                editor.select_next_occurrence(cx);
            });
        }
        // SHOT_PDF_ANNOTATE=<path>: open that PDF in the viewer with
        // Annotate mode on and one in-memory highlight seeded, so the
        // overlay + annotations rail photograph. Nothing is written
        // to the sidecar.
        if let Ok(path) = std::env::var("SHOT_PDF_ANNOTATE") {
            this.open_pdf_viewer(std::path::PathBuf::from(path), 0, cx);
            if let Some(state) = &mut this.pdf_viewer {
                state.annotate_mode = true;
                state.annotations.push(crate::pdf_viewer::PdfAnnotation {
                    page: 0,
                    rect: [0.12, 0.18, 0.55, 0.06],
                    comment: "Seeded highlight for the screenshot".to_string(),
                    created: "2026-12-26 18:00".to_string(),
                });
            }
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
                        id: NoteId::next(),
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
                this.tabs =
                    Strip::from_iter((first..first + count).filter_map(|i| this.note_id(i)));
                let active = first + active_at.unwrap_or(count - 1).min(count - 1);
                this.pending_focus = this.note_id(active);
                if let Some(id) = this.pending_focus {
                    this.tabs.activate(&id);
                }
                this.ensure_open(active, cx);
            }
        }
        // SHOT_TAB_FEATURES=1 seeds 32 in-memory tabs exercising
        // Wave 9 tab state: two pinned, a teal Research group, a
        // collapsed purple Writing group, stacked columns on, the
        // active tab mid-strip (overflow + reveal). In-memory
        // only, like SHOT_TABS.
        if std::env::var_os("SHOT_TAB_FEATURES").is_some() {
            let first = this.notes.len();
            let mut titles: Vec<String> = vec!["Atlas overview".into(), "Roadmap".into()];
            for name in [
                "Research — sources",
                "Research — interviews",
                "Research — synthesis",
                "Research — open questions",
                "Research — references",
                "Research — archive",
            ] {
                titles.push(name.into());
            }
            for name in [
                "Writing — draft",
                "Writing — outline",
                "Writing — edits",
                "Writing — appendix",
                "Writing — changelog",
            ] {
                titles.push(name.into());
            }
            for i in titles.len()..32 {
                titles.push(format!("Field note {:02} — observations", i + 1));
            }
            for (i, title) in titles.iter().enumerate() {
                this.notes.push(Note {
                    id: NoteId::next(),
                    source: format!(
                        "# {title}\n\nSeed note {} of 32 for the pinned / grouped / stacked tab shot.\n\n- Pinned tabs keep their pin and lose their close button.\n- Group chips carry name, colour and count.\n- Stacked columns slide sideways; the active column is revealed.\n",
                        i + 1
                    ),
                    title: title.clone(),
                    frontmatter: None,
                    folder: None,
                    path: None,
                });
            }
            this.tabs = Strip::from_iter((first..first + 32).filter_map(|i| this.note_id(i)));
            this.tab_state = crate::tab_state::PaneTabState::default();
            for at in [0, 1] {
                if let Some(id) = this.note_id(first + at) {
                    this.tab_state.set_pinned(id, true);
                }
            }
            if let Some(research) = this.tab_state.create_group() {
                this.tab_state.rename_group(&research, "Research");
                this.tab_state
                    .set_group_color(&research, crate::tab_state::GroupColor::Teal);
                for at in 2..8 {
                    if let Some(id) = this.note_id(first + at) {
                        this.tab_state.assign(id, Some(&research));
                    }
                }
            }
            if let Some(writing) = this.tab_state.create_group() {
                this.tab_state.rename_group(&writing, "Writing");
                this.tab_state
                    .set_group_color(&writing, crate::tab_state::GroupColor::Purple);
                for at in 8..13 {
                    if let Some(id) = this.note_id(first + at) {
                        this.tab_state.assign(id, Some(&writing));
                    }
                }
                this.tab_state.toggle_collapsed(&writing);
            }
            this.tab_state.stacked = true;
            let active = first + 4;
            this.pending_focus = this.note_id(active);
            if let Some(id) = this.pending_focus {
                this.tabs.activate(&id);
            }
            this.ensure_stacked_open(cx);
            this.stacked_reveal.set(true);
            this.right_open = false;
        }
        // SHOT_STACKED_ONE=1 seeds a single in-memory note with
        // stacked tabs on and readable line length on: the column
        // must fill the pane and the capped text column must sit
        // centred in it (MD's 2026-12-22 narrow-column screenshot).
        if std::env::var_os("SHOT_STACKED_ONE").is_some() {
            let mut source = String::from("# Stacked, single tab\n");
            for i in 1..=10 {
                source.push_str(&format!(
                    "\nParagraph {i}. One stacked column in a wide pane: it fills the pane, and readable line length centres this text instead of hugging the left edge.\n"
                ));
            }
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                source,
                title: "Stacked, single tab".to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            this.tabs = Strip::from_iter(this.note_id(note));
            if let Some(id) = this.note_id(note) {
                this.tabs.activate(&id);
            }
            this.tab_state.stacked = true;
            this.readable_line_length = true;
            this.settings.editor_alignment = crate::settings::EditorAlignment::Centered;
            this.right_open = false;
            this.ensure_stacked_open(cx);
            this.pending_focus = this.note_id(note);
        }
        // SHOT_SPACING=<zoom points> seeds an nmos-fabrication-shaped
        // note (headings, bullets, long lines, mermaid flow, math) at
        // that zoom with readable length on, for spacing shots
        // against Obsidian (MD 2026-12-23).
        if let Ok(zoom) = std::env::var("SHOT_SPACING") {
            this.fonts.zoom = zoom.parse().unwrap_or(0.0);
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                source: concat!(
                    "of cream or chocolate you have silicon, oxide, and aluminum, and instead of knives you use masks, and acid.\n\n",
                    "```mermaid\nflowchart LR\n A[1. Base / P-type Si] --> B[2. Mask-1: Cut Window] --> C[3. Gate Oxide + Poly] --> D[4. Mask-2: Shape Gate]\n```\n\n",
                    "## 1. Substrate Preparation\n\n",
                    "- Pure single-crystal Si \u{2192} A clean silicon block.\n",
                    "- P-type impurity lightly doped \u{2192} A lightly doped base that the rest of the structure is built on.\n\n",
                    "## 2. Cut the \"Window\" with Mask-1 (Active Area)\n\n",
                    "- Thick $SiO_2$ ($1\\,\\mu m$) \u{2192} A thick protective blanket over the block.\n",
                    "- Photoresist \u{2192} A light-sensitive coating.\n",
                    "- UV light through Mask-1 \u{2192} Shines through mask openings to define where work happens.\n",
                    "- Developer + HF acid \u{2192} Washes/etches away unwanted areas to open the $SiO_2$ window.\n",
                ).to_string(),
                title: "nmos fabrication".to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            this.tabs = Strip::from_iter(this.note_id(note));
            if let Some(id) = this.note_id(note) {
                this.tabs.activate(&id);
            }
            this.readable_line_length = true;
            this.right_open = false;
            this.ensure_open(note, cx);
            this.pending_focus = this.note_id(note);
            this.apply_zoom(cx);
        }
        // SHOT_CALLOUTS=1 seeds one in-memory note exercising callouts,
        // comments, highlight and raw HTML (Wave 7), so the shot example
        // can photograph them. In-memory only, like SHOT_TABS.
        if std::env::var_os("SHOT_CALLOUTS").is_some() {
            let title = "Callouts, comments and HTML".to_string();
            this.notes.push(Note {
                id: NoteId::next(),
                source: concat!(
                    "# Callouts, comments and HTML\n\n",
                    "Text with ==highlighted words==, <u>underlined</u>, ",
                    "H<sub>2</sub>O, x<sup>2</sup> and <kbd>Ctrl</kbd>+<kbd>K</kbd>. ",
                    "%% this comment is hidden %%Visible again.\n\n",
                    "> [!note] A titled note\n",
                    "> Callout body with **bold** and ==highlight==.\n\n",
                    "> [!faq]- Folded question\n",
                    "> The answer stays folded until the chevron is pressed.\n\n",
                    "> [!warning]+ Expanded warning\n",
                    "> Foldable, but starts open.\n\n",
                    "> [!recipe] Custom type\n",
                    "> Unknown types keep their label and paint as callouts.\n\n",
                    "<details open><summary>Details summary</summary>\n\n",
                    "Inside **details**, markdown still renders.\n\n",
                    "</details>\n\n",
                    "<script>alert('never runs')</script>\n",
                )
                .to_string(),
                title,
                frontmatter: None,
                folder: None,
                path: None,
            });
            let ix = this.notes.len() - 1;
            this.tabs = Strip::from_iter(this.note_id(ix));
            if let Some(id) = this.note_id(ix) {
                this.tabs.activate(&id);
            }
            this.ensure_open(ix, cx);
            this.pending_focus = this.note_id(ix);
            this.left_open = false;
            this.right_open = false;
        }
        // SHOT_MATH=1 seeds an in-memory note exercising the math
        // renderer — inline, display, matrix, cases, and one broken
        // formula — with the caret parked in the last paragraph so
        // every formula paints typeset (or honestly broken), not
        // revealed. In-memory only: nothing persists (run against a
        // temp HOME/vault regardless).
        if std::env::var_os("SHOT_MATH").is_some() {
            let source = concat!(
                "# Math\n\n",
                "Euler: $e^{i\\pi} + 1 = 0$, and half of it is $\\frac{1}{2}$ ",
                "while $\\sqrt{x^2 + y^2}$ is a hypotenuse. Costs $5 and $10 stay prose.\n\n",
                "$$\\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}$$\n\n",
                "$$\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}, \\qquad ",
                "\\int_0^\\infty e^{-x^2} \\, dx = \\frac{\\sqrt{\\pi}}{2}$$\n\n",
                "$$\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix} ",
                "\\begin{cases} x & \\text{if } x \\geq 0 \\\\ -x & \\text{otherwise} \\end{cases}$$\n\n",
                "$$\\frac{1}{\\unknowncmd}$$\n\n",
                "Click a formula to edit its TeX.\n",
            )
            .to_string();
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                title: "Math".to_string(),
                source: source.clone(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            this.tabs = Strip::from_iter(this.note_id(note));
            if let Some(id) = this.note_id(note) {
                this.tabs.activate(&id);
            }
            this.left_open = false;
            this.right_open = false;
            this.ensure_open(note, cx);
            this.place_caret(note, &source, source.len(), cx);
            this.pending_focus = this.note_id(note);
        }
        // SHOT_FOLDING=1 seeds an in-memory note with a folded heading
        // section and a folded list, indent guides on, caret on the
        // first heading so its chevron shows. In-memory only: the note
        // has no path, so its folds persist nowhere.
        if std::env::var_os("SHOT_FOLDING").is_some() {
            let source = "# Project Atlas\n\nAn overview paragraph that stays visible.\n\n## Research\n\nHidden research notes under a folded heading.\n\n### Sources\n\nHidden sources too.\n\n## Plan\n\n- Kickoff\n  - Book the venue\n    - Compare three halls\n    - Check capacity\n  - Send invitations\n- Build\n  - Prototype\n    - Wireframe the editor\n    - Fold the long sections\n  - Review\n- Ship\n\n## Notes\n\nVisible closing notes.\n";
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                source: source.to_string(),
                title: "Project Atlas".to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            this.tabs = Strip::from_iter(this.note_id(note));
            if let Some(id) = this.note_id(note) {
                this.tabs.activate(&id);
            }
            this.ensure_open(note, cx);
            this.pending_focus = this.note_id(note);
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
                                .is_some_and(|text| text.text == "Research" || text.text == "Build")
                        })
                        .map(|(ix, _)| ix)
                        .collect();
                    editor.set_folded_blocks(roots, cx);
                    editor.select(
                        markdown::Selection::at(markdown::Cursor::new(0, markdown::Part::Body, 0)),
                        cx,
                    );
                });
            }
        }
        // SHOT_LINKINTEL=hover|backlinks|outline seeds a small
        // linked vault in memory for the Wave 9 shots: page preview
        // (with SHOT_HOVER over the wikilink), backlinks in
        // document, and the outline's fold/filter/current states.
        // In-memory only: nothing persists (temp HOME regardless).
        if let Ok(mode) = std::env::var("SHOT_LINKINTEL") {
            let atlas = concat!(
                "# Atlas\n\n",
                "The project atlas: one note that maps the whole effort, ",
                "tagged #project/alpha for the Tags pane.\n\n",
                "## Research\n\n",
                "Interviews with twelve archivists say the same thing: ",
                "finding a note again matters more than filing it perfectly. ",
                "Search beats hierarchy, and links beat folders.\n\n",
                "### Sources\n\n",
                "- Interview transcripts, March\n",
                "- The 2024 vault survey\n",
                "- Support tickets tagged #research\n\n",
                "### Methods\n\n",
                "Coded transcripts, then a second pass for contradictions.\n\n",
                "## Plan\n\n",
                "Ship the outline, the preview and the backlinks section ",
                "as one wave, then measure.\n\n",
                "### Milestones\n\n",
                "- Wave 9: link intelligence\n",
                "- Wave 10: viewers and import\n\n",
                "## Appendix\n\n",
                "Loose ends live here until they earn a section.\n",
            )
            .to_string();
            let seeds: [(&str, String); 4] = [
                ("Atlas", atlas.clone()),
                (
                    "Field notes",
                    concat!(
                        "# Field notes\n\n",
                        "Today I re-read [[Atlas#Research]] and the archivists ",
                        "are right: nobody files anything twice. The plan in ",
                        "[[Atlas]] holds up. #fieldwork\n\n",
                        "Tomorrow: check the [[Roadmap]] against reality.\n",
                    )
                    .to_string(),
                ),
                (
                    "Journal",
                    concat!(
                        "# Journal\n\n",
                        "Atlas came up in standup again. Someone should link ",
                        "this properly instead of just naming it.\n",
                    )
                    .to_string(),
                ),
                (
                    "Roadmap",
                    "# Roadmap\n\nThe quarter at a glance. Details live in [[Atlas|the atlas]].\n"
                        .to_string(),
                ),
            ];
            let first = this.notes.len();
            for (title, source) in seeds {
                this.notes.push(Note {
                    id: NoteId::next(),
                    source,
                    title: title.to_string(),
                    frontmatter: None,
                    folder: None,
                    path: None,
                });
            }
            let (atlas_ix, field_ix) = (first, first + 1);
            let active = if mode == "hover" { field_ix } else { atlas_ix };
            this.tabs = Strip::from_iter(this.note_id(active));
            if let Some(id) = this.note_id(active) {
                this.tabs.activate(&id);
            }
            this.left_open = false;
            this.ensure_open(active, cx);
            this.pending_focus = this.note_id(active);
            match mode.as_str() {
                "backlinks" => {
                    this.right_open = false;
                    this.settings.backlinks_in_document = true;
                }
                "outline" => {
                    this.right_open = true;
                    this.right_tab = RightTab::Outline;
                    this.right_width = 300.0;
                    // Fold Research in the outline; park the caret
                    // under Plan so its row wears the current mark.
                    if let Some(open) = this.open.get(&atlas_ix) {
                        let editor = open.editor.clone();
                        let research = editor.read(cx).doc().blocks.iter().position(|block| {
                            block
                                .text_at(markdown::Part::Body)
                                .is_some_and(|text| text.text == "Research")
                        });
                        if let Some(block) = research {
                            this.outline_folded.insert(block);
                            this.outline_folded_note = Some(atlas_ix);
                        }
                    }
                    if let Some(offset) = atlas.find("Ship the outline") {
                        this.place_caret(atlas_ix, &atlas, offset, cx);
                    }
                }
                _ => {
                    this.right_open = false;
                }
            }
        }
        // SHOT_RELATED=1 seeds a small in-memory vault with two
        // vocabulary clusters and opens the Related (local AI)
        // tab, for its screenshot. In-memory only.
        if std::env::var_os("SHOT_RELATED").is_some() {
            let seeds: [(&str, &str); 6] = [
                (
                    "Growing tomatoes",
                    "# Growing tomatoes\n\nTomatoes need full sun, deep watering and rich soil. Prune the suckers, stake the vines, and feed with compost. Blight spreads in wet weather, so water at the base and mulch the soil. See Compost basics for feeding the beds.\n",
                ),
                (
                    "Pepper care",
                    "# Pepper care\n\nPeppers love sun and warm soil like tomatoes. Water deeply, mulch the soil with compost, and stake tall plants. Wet leaves invite blight and mildew in humid weather.\n",
                ),
                (
                    "Compost basics",
                    "# Compost basics\n\nGood compost feeds garden soil: greens, browns, water and air. Turn the pile, keep it moist, and mulch beds with the finished compost before planting tomatoes and peppers.\n",
                ),
                (
                    "Rust borrow checker",
                    "# Rust borrow checker\n\nThe borrow checker enforces ownership and lifetimes at compile time. References must not outlive the data they point to, and mutable borrows are exclusive.\n",
                ),
                (
                    "Cargo workspaces",
                    "# Cargo workspaces\n\nCargo builds Rust crates; a workspace shares one lockfile and target directory. Ownership and lifetimes still apply to every crate in the workspace.\n",
                ),
                (
                    "Sourdough starter",
                    "# Sourdough starter\n\nFeed the starter flour and water daily. A ripe starter doubles in hours and smells fruity; bake when it peaks for the best loaf.\n",
                ),
            ];
            let first = this.notes.len();
            for (title, source) in seeds {
                this.notes.push(Note {
                    id: NoteId::next(),
                    source: source.to_string(),
                    title: title.to_string(),
                    frontmatter: None,
                    folder: None,
                    path: None,
                });
            }
            this.tabs = Strip::from_iter(this.note_id(first));
            if let Some(id) = this.note_id(first) {
                this.tabs.activate(&id);
            }
            this.settings.local_ai_enabled = true;
            this.right_open = true;
            this.right_tab = RightTab::Related;
            this.right_width = 340.0;
            this.ensure_open(first, cx);
            this.pending_focus = this.note_id(first);
        }
        // SHOT_DUPLICATES=1 seeds a near-duplicate pair in memory
        // and opens the duplicates overlay. In-memory only.
        if std::env::var_os("SHOT_DUPLICATES").is_some() {
            for (title, source) in [
                (
                    "Release plan",
                    "# Release plan\n\nShip the release on Friday after testing the build carefully.\nWrite the changelog and tag the version.\nAnnounce in the community channel.\n",
                ),
                (
                    "Release plan copy",
                    "# Release plan\n\nShip the release on Friday after testing the build thoroughly.\nWrite the changelog and tag the version.\nBook the venue for the launch party.\n",
                ),
                (
                    "Garden notes",
                    "# Garden notes\n\nTomatoes need sunlight, water and rich soil in summer.\n",
                ),
            ] {
                this.notes.push(Note {
                    id: NoteId::next(),
                    source: source.to_string(),
                    title: title.to_string(),
                    frontmatter: None,
                    folder: None,
                    path: None,
                });
            }
            this.open_duplicates(cx);
        }
        // SHOT_FOCUS=1 seeds an in-memory note of many paragraphs
        // with typewriter/focus mode on (caret mid-document, centred,
        // the rest dimmed) and readable line length on, for its
        // screenshot. SHOT_FOCUS=source shows the same note in source
        // mode with focus still on. SHOT_SOURCE=1 is the clean
        // source-mode shot: same seed, focus OFF, caret at line 1,
        // so the document starts at the top like a code editor
        // (MD 2026-12-23 — the focus seed's top gap confused).
        // In-memory only: nothing here persists.
        let shot_focus = std::env::var("SHOT_FOCUS").ok();
        let shot_source = std::env::var_os("SHOT_SOURCE").is_some();
        if shot_focus.is_some() || shot_source {
            let focus = shot_focus.is_some();
            let mut source = String::from(if focus {
                "# Writing in focus mode\n"
            } else {
                "# Source mode\n"
            });
            if std::env::var_os("SHOT_SOURCE_GUTTER").is_some() {
                // 740 lines so the gutter shows three-digit numbers
                // (716-740) at uniform mono size, caret mid-document.
                for i in 1..=740 {
                    if i % 100 == 0 {
                        source.push_str(&format!("## Section {i}\n"));
                    } else {
                        source.push_str(&format!("Line {i} of the source gutter seed.\n"));
                    }
                }
            }
            for i in 1..=14 {
                source.push_str(&format!(
                    "\nParagraph {i} of the seeded note. It sits above or below the caret, so focus mode dims it while the paragraph being written stays at full strength in the middle of the pane.\n"
                ));
            }
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                source,
                title: if focus {
                    "Writing in focus mode".to_string()
                } else {
                    "Source mode".to_string()
                },
                frontmatter: None,
                folder: None,
                path: None,
            });
            this.tabs = Strip::from_iter(this.note_id(note));
            if let Some(id) = this.note_id(note) {
                this.tabs.activate(&id);
            }
            this.left_open = false;
            this.right_open = false;
            this.readable_line_length = focus;
            this.settings.focus_mode = focus;
            this.settings.line_numbers = true;
            this.ensure_open(note, cx);
            this.apply_editor_view_settings(cx);
            this.pending_focus = this.note_id(note);
            if shot_source || shot_focus.as_deref() == Some("source") {
                // Through the view mode, not just the editor, so
                // the tab is really in source mode (no inline
                // header, left-edge code-editor layout) in the shot.
                this.set_view_mode_for(note, crate::reading::ViewMode::Source, cx);
            }
            if focus && let Some(open) = this.open.get(&note) {
                let editor = open.editor.clone();
                editor.update(cx, |editor, cx| {
                    // Caret in a middle paragraph (heading is block 0).
                    editor.select(
                        markdown::Selection::at(markdown::Cursor::new(8, markdown::Part::Body, 12)),
                        cx,
                    );
                });
            }
        }

        // SHOT_READING=1 seeds two in-memory notes and opens the
        // main one in reading view (Wave 10): wikilink + embed,
        // callout, table, task list, inline/block math and a
        // mermaid fence, all rendered read-only with no caret.
        // In-memory only: nothing here persists.
        if std::env::var_os("SHOT_READING").is_some() {
            let target = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                source: "The embedded note body, transcluded into reading view.\n".to_string(),
                title: "Reading target".to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                source: concat!(
                    "# Reading view\n\n",
                    "Rendered and read-only: no caret, no gutter handle. ",
                    "Links stay live — [[Reading target]] and ",
                    "[the web](https://example.com) — and text can be selected and copied.\n\n",
                    "> [!note] Callouts render\n",
                    "> Foldable callouts keep their chevron in reading view.\n\n",
                    "| Face | Editable | Caret |\n",
                    "| --- | --- | --- |\n",
                    "| Reading | no | no |\n",
                    "| Block editor | yes | yes |\n",
                    "| Live preview | yes | yes |\n",
                    "| Source | yes | yes |\n\n",
                    "- [x] Tables, tasks and callouts paint\n",
                    "- [ ] Checkboxes are marks here, not controls\n\n",
                    "Inline math $e^{i\\pi} + 1 = 0$ and a block:\n\n",
                    "$$\n\\int_0^1 x^2 \\, dx = \\frac{1}{3}\n$$\n\n",
                    "```mermaid\n",
                    "graph LR\n",
                    "  Reading --> LivePreview\n",
                    "  LivePreview --> Source\n",
                    "```\n\n",
                    "![[Reading target]]\n",
                )
                .to_string(),
                title: "Reading view".to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            let _ = target;
            this.tabs = Strip::from_iter(this.note_id(note));
            if let Some(id) = this.note_id(note) {
                this.tabs.activate(&id);
            }
            this.readable_line_length = true;
            this.ensure_open(note, cx);
            this.set_view_mode_for(note, crate::reading::ViewMode::Reading, cx);
            this.pending_focus = this.note_id(note);
        }
        // SHOT_LPW=1 seeds live preview's widgets: a mermaid fence, a
        // picture alone on its line, an embed and a chart fence, with
        // the caret in the heading so every widget stands. The picture
        // is the app icon off disk (absolute, so the in-memory note's
        // missing folder does not matter). In-memory only.
        if std::env::var_os("SHOT_LPW").is_some() {
            let target = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                source: "The embedded note body, transcluded into live preview.\n".to_string(),
                title: "Widget target".to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            let _ = target;
            let icon = std::env::current_dir()
                .map(|dir| dir.join("assets/icon/png/mindvault-256.png"))
                .unwrap_or_default();
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                source: format!(
                    concat!(
                        "# Live preview widgets\n\n",
                        "A diagram fence paints the diagram:\n\n",
                        "```mermaid\n",
                        "graph LR\n",
                        "  Source --> LivePreview\n",
                        "  LivePreview --> Diagram\n",
                        "  LivePreview --> Picture\n",
                        "```\n\n",
                        "A picture alone on its line:\n\n",
                        "![the app icon|180]({})\n\n",
                        "An embed transcludes:\n\n",
                        "![[Widget target]]\n\n",
                        "A chart fence paints the chart:\n\n",
                        "```chart\n",
                        "type: bar\n",
                        "title: Widgets\n",
                        "labels: [Diagram, Picture, Embed, Chart]\n",
                        "series:\n",
                        "  - title: Painted\n",
                        "    data: [3, 5, 4, 6]\n",
                        "```\n\n",
                        "Tasks and dataview fences paint theirs:\n\n",
                        "```tasks\n",
                        "not done\n",
                        "limit 3\n",
                        "```\n\n",
                        "```dataview\n",
                        "LIST\n",
                        "LIMIT 3\n",
                        "```\n",
                    ),
                    icon.display()
                ),
                title: "Live preview widgets".to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            this.tabs = Strip::from_iter(this.note_id(note));
            if let Some(id) = this.note_id(note) {
                this.tabs.activate(&id);
            }
            this.readable_line_length = true;
            this.ensure_open(note, cx);
            this.set_view_mode_for(note, crate::reading::ViewMode::LivePreview, cx);
            this.pending_focus = this.note_id(note);
        }
        // SHOT_MODE=blocks|live|source|reading seeds one
        // in-memory note exercising the rendered faces (heading,
        // marks, wikilink, table, tasks, callout, math, fence)
        // and opens it in that face, for the four mode
        // screenshots. `live-preview` is accepted as a spelling
        // of live here (a shot request, not a stored file, so no
        // legacy ambiguity). In-memory only: nothing persists.
        if let Ok(spec) = std::env::var("SHOT_MODE") {
            let mode = match spec.as_str() {
                "blocks" => Some(crate::reading::ViewMode::Blocks),
                "live" | "live-preview" => Some(crate::reading::ViewMode::LivePreview),
                "source" => Some(crate::reading::ViewMode::Source),
                "reading" => Some(crate::reading::ViewMode::Reading),
                _ => None,
            };
            if let Some(mode) = mode {
                let note = this.notes.len();
                this.notes.push(Note {
                    id: NoteId::next(),
                    source: concat!(
                        "# View modes\n\n",
                        "One note, four faces: **block editor**, *live preview*, ",
                        "`source mode` and reading view. A [[wikilink]] and ",
                        "[a web link](https://example.com) sit in the prose.\n\n",
                        "## Checklist\n\n",
                        "- [x] Blocks render as blocks\n",
                        "- [ ] Live preview reveals syntax at the caret\n",
                        "- [ ] Source shows the markdown itself\n\n",
                        "> [!note] Callouts paint in the rendered faces\n",
                        "> And fold from their chevron.\n\n",
                        "| Face | Editable |\n",
                        "| --- | --- |\n",
                        "| Block editor | yes |\n",
                        "| Live preview | yes |\n",
                        "| Source | yes |\n",
                        "| Reading | no |\n\n",
                        "Inline math $e^{i\\pi} + 1 = 0$ in prose.\n\n",
                        "```rust\n",
                        "fn face(mode: ViewMode) -> &'static str { mode.label() }\n",
                        "```\n",
                    )
                    .to_string(),
                    title: "View modes".to_string(),
                    frontmatter: None,
                    folder: None,
                    path: None,
                });
                this.tabs = Strip::from_iter(this.note_id(note));
                if let Some(id) = this.note_id(note) {
                    this.tabs.activate(&id);
                }
                this.readable_line_length = true;
                this.ensure_open(note, cx);
                this.set_view_mode_for(note, mode, cx);
                this.pending_focus = this.note_id(note);
            }
        }

        // SHOT_SVG=reading|live: one note painting the same labelled
        // SVG diagram three ways (file embed, svg fence, inline),
        // for the SVG-rendering screenshots. The diagram file sits
        // beside the note in the temp dir so the relative embed
        // resolves through the real path.
        if let Ok(spec) = std::env::var("SHOT_SVG") {
            let mode = match spec.as_str() {
                "live" | "live-preview" => Some(crate::reading::ViewMode::LivePreview),
                "reading" => Some(crate::reading::ViewMode::Reading),
                "blocks" => Some(crate::reading::ViewMode::Blocks),
                "stick" => Some(crate::reading::ViewMode::Reading),
                "stick-live" => Some(crate::reading::ViewMode::LivePreview),
                "stick-blocks" => Some(crate::reading::ViewMode::Blocks),
                _ => None,
            };
            if let Some(mode) = mode {
                let dir = std::env::temp_dir();
                let diagram = if spec.starts_with("stick") {
                    crate::todo_board::SHOT_STICK_SVG
                } else {
                    crate::todo_board::SHOT_DIAGRAM_SVG
                };
                let _ = std::fs::write(dir.join("mindvault-shot-diagram.svg"), diagram);
                let note = this.notes.len();
                this.notes.push(Note {
                    id: NoteId::next(),
                    source: format!(
                        "# SVG diagram test\n\n## 1. File embed\n\n![SVG diagram](mindvault-shot-diagram.svg)\n\n## 2. SVG fence\n\n```svg\n{diagram}\n```\n\n## 3. Inline SVG\n\n{diagram}\n"
                    ),
                    title: "SVG diagram test".to_string(),
                    frontmatter: None,
                    folder: None,
                    path: Some(dir.join("svg-diagram-test.md")),
                });
                this.tabs = Strip::from_iter(this.note_id(note));
                if let Some(id) = this.note_id(note) {
                    this.tabs.activate(&id);
                }
                this.left_open = false;
                this.right_open = false;
                this.readable_line_length = false;
                this.ensure_open(note, cx);
                this.set_view_mode_for(note, mode, cx);
                this.pending_focus = this.note_id(note);
            }
        }
        // SHOT_LINE_HEIGHT=blocks|live|source|reading seeds the
        // same wrapped-prose note in that face at Obsidian's
        // default type (16pt, 1.5 line height, zoom 100%),
        // whatever the host config carries, for the four-face
        // line-height shots (MD 2026-12-24). In-memory only.
        if let Ok(spec) = std::env::var("SHOT_LINE_HEIGHT") {
            let mode = match spec.as_str() {
                "blocks" => Some(crate::reading::ViewMode::Blocks),
                "live" | "live-preview" => Some(crate::reading::ViewMode::LivePreview),
                "source" => Some(crate::reading::ViewMode::Source),
                "reading" => Some(crate::reading::ViewMode::Reading),
                _ => None,
            };
            if let Some(mode) = mode {
                this.fonts = crate::fonts::FontSettings::default();
                let note = this.notes.len();
                this.notes.push(Note {
                    id: NoteId::next(),
                    source: concat!(
                        "# Line height\n\n",
                        "A first paragraph set at the Obsidian default body size, ",
                        "wrapping over several lines so the leading between ",
                        "consecutive rows can be judged in every face: block ",
                        "editor, live preview, source and reading should all ",
                        "paint sixteen point type on twenty-four point lines.\n\n",
                        "A second paragraph after a blank line, also wrapping ",
                        "far enough to show its own row rhythm and the gap ",
                        "that separates it from the paragraph above it in ",
                        "the rendered faces and the blank row in source.\n\n",
                        "- A list item that wraps over the column width so ",
                        "its continuation line shows the same leading\n",
                        "- A second item\n\n",
                        "Closing paragraph.\n",
                    )
                    .to_string(),
                    title: "Line height".to_string(),
                    frontmatter: None,
                    folder: None,
                    path: None,
                });
                this.tabs = Strip::from_iter(this.note_id(note));
                if let Some(id) = this.note_id(note) {
                    this.tabs.activate(&id);
                }
                this.left_open = false;
                this.right_open = false;
                // MD's actual default: left-aligned, full width
                // (readable column is opt-in).
                this.readable_line_length = false;
                this.settings.line_numbers = false;
                this.ensure_open(note, cx);
                this.set_view_mode_for(note, mode, cx);
                this.apply_fonts(cx);
                this.pending_focus = this.note_id(note);
            }
        }
        // SHOT_LP_TABLES=1 seeds one in-memory note in live preview
        // with an aligned table (inline marks in cells, zebra rows),
        // misspellings for the squiggles, line numbers on, the caret
        // in a table row so its raw source reveals inside the grid,
        // and a mermaid fence below painting as a widget beside the
        // grid. In-memory only: nothing here persists.
        if std::env::var_os("SHOT_LP_TABLES").is_some() {
            let source = concat!(
                "# Live preview tables\n\n",
                "Please recieve teh adress before Friday. **Bold** prose ",
                "and a [link label](https://example.com) sit beside the grid.\n\n",
                "| Name | Role | Score |\n",
                "| :--- | :--: | ----: |\n",
                "| Alice | **Maintainer** | 100 |\n",
                "| Bob | Contributor | 42 |\n",
                "| Alexander | `reviewer` | 7 |\n",
                "| Teh cell | seperate | 3 |\n\n",
                "- [ ] Tab steps cell to cell\n",
                "- [x] The caret row reveals raw\n\n",
                "```mermaid\n",
                "graph LR\n",
                "  Table --> Widget\n",
                "```\n",
            )
            .to_string();
            let caret = source.find("Bob").unwrap_or(0) + 1;
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                source,
                title: "Live preview tables".to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            this.tabs = Strip::from_iter(this.note_id(note));
            if let Some(id) = this.note_id(note) {
                this.tabs.activate(&id);
            }
            this.left_open = false;
            this.right_open = false;
            this.readable_line_length = true;
            this.settings.line_numbers = true;
            this.settings.spellcheck_enabled = true;
            this.ensure_open(note, cx);
            this.set_view_mode_for(note, crate::reading::ViewMode::LivePreview, cx);
            this.apply_editor_view_settings(cx);
            this.refresh_spellcheck(note, cx);
            this.pending_focus = this.note_id(note);
            if let Some(open) = this.open.get(&note) {
                let editor = open.editor.clone();
                editor.update(cx, |editor, cx| {
                    editor.select(
                        markdown::Selection::at(markdown::Cursor::new(
                            0,
                            markdown::Part::Code,
                            caret,
                        )),
                        cx,
                    );
                });
            }
        }
        // SHOT_LP_SPACING=<zoom points> seeds live preview's spacing
        // rhythm: headings, paragraphs, lists, a quote, a table, a
        // mermaid and a chart widget and a code fence, caret at the
        // end so every widget stands, at that zoom (0 = 100%; the
        // effective size clamps, so large values shot the 300% end
        // until zoom-to-500 lands). In-memory only.
        if let Ok(zoom) = std::env::var("SHOT_LP_SPACING") {
            // Deterministic type for the shot, whatever the host
            // config carries: Obsidian's 16px body, default faces.
            this.fonts.zoom = zoom.parse().unwrap_or(0.0);
            this.fonts.reading_size = 16.0;
            this.fonts.editor_size = 16.0;
            this.fonts.mono_size = 14.0;
            this.fonts.reading_family = None;
            this.fonts.editor_family = None;
            this.fonts.mono_family = None;
            let source = concat!(
                "# Spacing rhythm\n\n",
                "A first paragraph, set at the body size with Obsidian's ",
                "line height, wrapping over the readable column so the ",
                "leading can be judged against the reference.\n\n",
                "A second paragraph after a blank line: the blank row ",
                "keeps its height and the block gap rides above it.\n\n",
                "## A section heading\n\n",
                "The paragraph under a heading, then a list:\n\n",
                "- First item\n",
                "- Second item, a little longer so it wraps over the ",
                "column and its continuation leading shows\n",
                "  - A nested item\n",
                "- [ ] A task item\n",
                "- [x] A done task\n\n",
                "> A quote stands as one block,\n",
                "> over two lines.\n\n",
                "| Block | Gap |\n",
                "| --- | --- |\n",
                "| Heading | heading_top |\n",
                "| Paragraph | block_gap |\n\n",
                "```mermaid\n",
                "graph LR\n",
                "  Source --> LivePreview\n",
                "  LivePreview --> Diagram\n",
                "  LivePreview --> Picture\n",
                "```\n\n",
                "```chart\n",
                "type: bar\n",
                "title: Spacing\n",
                "labels: [Heading, Para, List, Widget]\n",
                "series:\n",
                "  - title: Gap\n",
                "    data: [3, 5, 4, 6]\n",
                "```\n\n",
                "### Third level\n\n",
                "#### Fourth level\n\n",
                "##### Fifth level\n\n",
                "###### Sixth level\n\n",
                "Closing paragraph.\n",
            )
            .to_string();
            // Caret in the first paragraph: the shot opens at the
            // top, widgets below still stand.
            let caret = source.find("reference.").unwrap_or(0);
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                source,
                title: "Live preview spacing".to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            this.tabs = Strip::from_iter(this.note_id(note));
            if let Some(id) = this.note_id(note) {
                this.tabs.activate(&id);
            }
            this.left_open = false;
            this.right_open = false;
            this.readable_line_length = true;
            this.settings.line_numbers = true;
            this.ensure_open(note, cx);
            this.set_view_mode_for(note, crate::reading::ViewMode::LivePreview, cx);
            this.apply_editor_view_settings(cx);
            this.pending_focus = this.note_id(note);
            this.apply_fonts(cx);
            if let Some(open) = this.open.get(&note) {
                let editor = open.editor.clone();
                editor.update(cx, |editor, cx| {
                    editor.select(
                        markdown::Selection::at(markdown::Cursor::new(
                            0,
                            markdown::Part::Code,
                            caret,
                        )),
                        cx,
                    );
                });
            }
        }
        // SHOT_RTL=1 seeds one in-memory note exercising RTL and
        // complex scripts (Wave 8): Arabic and Hebrew paragraphs
        // with numbers and embedded Latin, a mixed LTR paragraph,
        // Bengali and Devanagari conjuncts, RTL list/quote/table
        // cells. The caret selects part of the Arabic paragraph so
        // the selection paint is in the frame. In-memory only.
        if std::env::var_os("SHOT_RTL").is_some() {
            let source = concat!(
                "# مرحبا بالعالم — RTL and complex scripts\n\n",
                "هذا نص عربي فيه رقم 123 وكلمة MindVault في الوسط، ثم يستمر النص بعدها إلى نهاية الفقرة.\n\n",
                "זהו טקסט בעברית עם מספר 42 ומילה English באמצע המשפט.\n\n",
                "Mixed direction: the Arabic word مرحبا and the Hebrew word שלום sit inside an English sentence with 7 items.\n\n",
                "বাংলা ভাষা: ক্ষত্রিয়, স্ত্রী, যুক্তাক্ষর, কৃষ্ণ — আমি বাংলায় গান গাই।\n\n",
                "हिन्दी: क्षत्रिय, नमस्ते, संयुक्ताक्षर।\n\n",
                "- عنصر أول في القائمة\n",
                "- פריט שני ברשימה\n",
                "- বাংলা তালিকার আইটেম\n\n",
                "> اقتباس بالعربية يظهر في مكانه الصحيح\n\n",
                "| Language | النص |\n",
                "| --- | --- |\n",
                "| Arabic | مرحبا بالعالم |\n",
                "| Bengali | বাংলা ভাষা |\n",
            )
            .to_string();
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                title: "RTL and complex scripts".to_string(),
                source,
                frontmatter: None,
                folder: None,
                path: None,
            });
            this.tabs = Strip::from_iter(this.note_id(note));
            if let Some(id) = this.note_id(note) {
                this.tabs.activate(&id);
            }
            this.left_open = false;
            this.right_open = false;
            this.ensure_open(note, cx);
            this.pending_focus = this.note_id(note);
            if let Some(open) = this.open.get(&note) {
                let editor = open.editor.clone();
                editor.update(cx, |editor, cx| {
                    // Select "نص عربي فيه رقم 123" in the Arabic
                    // paragraph (block 1): the rect has to cover
                    // the number and the words around it, in
                    // visual order.
                    let text = "هذا نص عربي فيه رقم 123";
                    editor.select(
                        markdown::Selection::new(
                            markdown::Cursor::new(1, markdown::Part::Body, "هذا ".len()),
                            markdown::Cursor::new(1, markdown::Part::Body, text.len()),
                        ),
                        cx,
                    );
                });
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
        // SHOT_BREADCRUMB=deep|split|history: seed MD's example
        // deep path (Academic/7th semister/operating system/final/
        // available codes) with a back/forward trail, in-memory.
        if let Ok(mode) = std::env::var("SHOT_BREADCRUMB") {
            this.vault_path = Some(PathBuf::from("/vault"));
            this.vault_name = "Obsidian_repo".into();
            let chain = ["Academic", "7th semister", "operating system", "final"];
            let mut parent = None;
            let mut acc = PathBuf::from("/vault");
            for name in chain {
                acc.push(name);
                this.folders.push(Folder {
                    name: name.into(),
                    path: Some(acc.clone()),
                    parent,
                });
                parent = Some(this.folders.len() - 1);
            }
            let mk = |this: &mut NotesApp, title: &str, rel: &str, folder: Option<usize>| {
                this.notes.push(Note {
                    id: NoteId::next(),
                    title: title.into(),
                    source: format!("# {title}\n\nSeeded for the breadcrumb screenshot.\n"),
                    frontmatter: None,
                    folder,
                    path: Some(PathBuf::from("/vault").join(rel)),
                });
                this.notes.len() - 1
            };
            let first = mk(&mut this, "lecture 23", "Academic/lecture 23.md", Some(0));
            let deep = mk(
                &mut this,
                "available codes",
                "Academic/7th semister/operating system/final/available codes.md",
                parent,
            );
            let last = mk(&mut this, "syllabus", "syllabus.md", None);
            this.show(first, cx);
            this.show(deep, cx);
            this.show(last, cx);
            this.back(cx);
            if mode == "root" {
                this.forward(cx);
            }
            if mode == "split" {
                this.split_pane(crate::layout::SplitAxis::Right, cx);
            }
            if mode == "history" {
                // Menu needs a window; SHOT_MENU-style first-render
                // handling is overkill — the dropdown is covered by
                // unit tests, the shot shows the trail state.
                this.show_notice("History: back to lecture 23, forward to syllabus", cx);
            }
        }
        // SHOT_GRAPH=global|local opens the graph pane (controls panel
        // shown, tag + attachment nodes on, labels forced visible) so
        // the shot example can photograph labels/groups/legend.
        // In-memory only: nothing here persists.
        // SHOT_GRAPH=global|local|controls opens the graph pane with
        // shipped defaults (orphans on, no group colours, label fade
        // on) so screenshots show what users see; =controls also
        // opens the settings panel. SHOT_GRAPH_ZOOM=<factor> zooms
        // after fit. In-memory only: nothing here persists.
        if let Ok(mode) = std::env::var("SHOT_GRAPH") {
            let controls = mode == "controls";
            let mode = if mode == "local" {
                crate::graph_view::GraphMode::Local
            } else {
                crate::graph_view::GraphMode::Global
            };
            this.open_graph(mode, cx);
            if let Some(state) = &mut this.graph {
                state.show_controls = controls;
                if let Ok(zoom) = std::env::var("SHOT_GRAPH_ZOOM")
                    && let Ok(zoom) = zoom.parse::<f32>()
                {
                    state.zoom = zoom.clamp(0.15, 5.0);
                    state.fit_pending = false;
                }
                // SHOT_GRAPH_HOVER=1: park hover on the biggest hub
                // so hover-dim/neighbour highlight photographs.
                if std::env::var_os("SHOT_GRAPH_HOVER").is_some() {
                    state.shot_hover_hub = true;
                    state.hovered = state
                        .graph
                        .nodes
                        .iter()
                        .enumerate()
                        .max_by_key(|(_, node)| node.degree)
                        .map(|(index, _)| index);
                }
            }
        }
        // SHOT_TASKS=1: open the global tasks panel (right sidebar).
        if std::env::var_os("SHOT_TASKS").is_some() {
            this.right_open = true;
            this.right_tab = RightTab::Tasks;
        }
        // SHOT_SLIDES=1 / SHOT_MINDMAP=1 / SHOT_CHART=1: seed one
        // in-memory note exercising the Wave 10 visual surfaces and
        // open the surface, for their screenshots. SHOT_SLIDES=speaker
        // opens the speaker view. In-memory only: nothing persists.
        if let Ok(mode) = std::env::var("SHOT_SLIDES") {
            this.seed_visual_shot_note(cx);
            this.slides_start(cx);
            if mode == "speaker"
                && let Some(view) = &this.slides
            {
                view.update(cx, |view, _| {
                    view.state.speaker = true;
                    view.state.current = 1.min(view.state.deck.slides.len().saturating_sub(1));
                });
            }
            if mode == "overview"
                && let Some(view) = &this.slides
            {
                view.update(cx, |view, _| view.state.overview = true);
            }
        }
        if std::env::var_os("SHOT_MINDMAP").is_some() {
            this.seed_visual_shot_note(cx);
            this.mindmap_toggle(cx);
        }
        if std::env::var_os("SHOT_CHART").is_some() {
            this.seed_chart_shot_note(cx);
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
        // MINDVAULT_OPEN_PDF=/path/to/file.pdf[#page=N] opens the PDF
        // viewer at startup (shot hook + deep-link shape).
        // SHOT_PDF_SEARCH=<query> additionally runs an in-PDF search.
        if let Ok(spec) = std::env::var("MINDVAULT_OPEN_PDF") {
            let (path, page) = match spec.split_once('#') {
                Some((path, fragment)) => (
                    PathBuf::from(path),
                    crate::pdf_viewer::page_from_fragment(Some(fragment)).unwrap_or(0),
                ),
                None => (PathBuf::from(spec), 0),
            };
            this.open_pdf_viewer(path, page, cx);
            if let Ok(query) = std::env::var("SHOT_PDF_SEARCH") {
                if let Some(state) = &mut this.pdf_viewer {
                    state
                        .search_field
                        .update(cx, |field, cx| field.set_content(query.clone(), cx));
                    state.run_search(query);
                }
            }
        }
        // SHOT_PDF_EXPORT=1 opens Export PDF on the Style tab.
        if std::env::var_os("SHOT_PDF_EXPORT").is_some() {
            this.open_pdf_export(cx);
        }
        // SHOT_PDF_BATCH=1 opens Export PDF on the Batch / Book tab
        // with the Book preset applied, for the shot example.
        // SHOT_PDF_FLORILEGIUM=1 opens Export PDF on the
        // Florilegium tab with the garden enabled, for screenshots.
        if let Some(raw) = std::env::var_os("SHOT_PDF_FLORILEGIUM") {
            // Value may be a pipe-encoded settings string (proof shots
            // of each preset/state); "1" just enables the defaults;
            // "off" photographs the fresh-config default state.
            if raw.to_str() == Some("off") {
                this.pdf_export.turn_off_decorations();
                this.pdf_export.tab = crate::pdf_export::PdfTab::Florilegium;
                this.open_pdf_export(cx);
            } else {
                if let Some(fl) = raw
                    .to_str()
                    .and_then(crate::pdf_florilegium::FlorilegiumSettings::decode)
                {
                    this.pdf_export.florilegium = fl;
                }
                this.pdf_export.florilegium.enabled = true;
                this.pdf_export.tab = crate::pdf_export::PdfTab::Florilegium;
                this.open_pdf_export(cx);
            }
        }
        // SHOT_PDF_WATERMARK=<preset-id|1> opens Export PDF on the
        // Watermark & Pages tab seeded for screenshots.
        if let Some(raw) = std::env::var_os("SHOT_PDF_WATERMARK") {
            if raw.to_str() == Some("off") {
                this.pdf_export.turn_off_decorations();
                this.pdf_export.page_numbers.enabled = false;
                this.pdf_export.tab = crate::pdf_export::PdfTab::Watermark;
                this.open_pdf_export(cx);
            } else {
                this.pdf_export.watermark.enabled = true;
                this.pdf_export.page_numbers.enabled = true;
                this.pdf_export.page_numbers.format =
                    crate::pdf_watermark::PageNumFormat::NumberOfTotal;
                if let Some(preset) = raw.to_str().and_then(|s| {
                    crate::pdf_watermark::BackgroundPreset::ALL
                        .into_iter()
                        .find(|p| p.id() == s)
                }) {
                    this.pdf_export.background.preset = preset;
                } else {
                    this.pdf_export.background.preset =
                        crate::pdf_watermark::BackgroundPreset::Lined;
                }
                this.pdf_export.tab = crate::pdf_export::PdfTab::Watermark;
                this.open_pdf_export(cx);
            }
        }
        // SHOT_PDF_SECURITY=1 opens Export PDF on the Security tab
        // with the lock on and a seeded password, for screenshots.
        if std::env::var_os("SHOT_PDF_SECURITY").is_some() {
            this.pdf_export.security.enabled = true;
            this.pdf_export.security.allow_copy = false;
            this.pdf_export.security_user.clone().update(cx, |f, cx| {
                f.set_content("correct-horse-42".to_string(), cx)
            });
            this.pdf_export
                .security_confirm
                .clone()
                .update(cx, |f, cx| {
                    f.set_content("correct-horse-42".to_string(), cx)
                });
            this.pdf_export.tab = crate::pdf_export::PdfTab::Security;
            this.open_pdf_export(cx);
        }
        if std::env::var_os("SHOT_PDF_BATCH").is_some() {
            crate::pdf_batch::apply_preset(
                &mut this.pdf_export,
                crate::pdf_batch::Preset::Book,
                cx,
            );
            this.pdf_export.batch.scope = crate::pdf_batch::BatchScope::Vault;
            this.pdf_export.batch.mode = crate::pdf_batch::BatchMode::Book;
            this.open_pdf_export_batch(cx);
        }
        // Headless screenshot hooks (Wave 10): MINDVAULT_OPEN_IMAGE=
        // /path/to/pic.jpg opens the image viewer (zoom toolbar +
        // EXIF/info panel); MINDVAULT_OPEN_MEDIA=/path/to/song.mp3
        // opens the audio/video player.
        if let Some(path) = std::env::var_os("MINDVAULT_OPEN_IMAGE")
            .or_else(|| std::env::var_os("MINDVAULT_OPEN_MEDIA"))
        {
            this.left_open = false;
            this.right_open = false;
            this.open_media_preview(PathBuf::from(path), cx);
        }
        // SHOT_EXPLORER=1 seeds an in-memory explorer (Wave 9):
        // folders with a folder note, a multi-selection, manual sort
        // and an unsupported file, for the explorer screenshot.
        // In-memory only: nothing persists.
        if std::env::var_os("SHOT_EXPLORER").is_some() {
            this.left_open = true;
            this.left_view = LeftView::Files;
            this.right_open = false;
            this.explorer_sort = crate::explorer_ops::SortMode::Manual;
            this.show_unsupported_files = true;
            let base = this
                .vault_path
                .clone()
                .unwrap_or_else(|| PathBuf::from("/vault"));
            if this.vault_path.is_none() {
                this.vault_path = Some(base.clone());
                this.vault_name = "Explorer Demo".into();
            }
            let projects = this.folders.len();
            this.folders.push(Folder {
                name: "Projects".into(),
                path: Some(base.join("Projects")),
                parent: None,
            });
            let archive = this.folders.len();
            this.folders.push(Folder {
                name: "Archive".into(),
                path: Some(base.join("Archive")),
                parent: None,
            });
            this.expanded.insert(projects);
            this.expanded.insert(archive);
            let seed_note = |this: &mut Self, title: &str, folder: Option<usize>, body: &str| {
                let index = this.notes.len();
                this.notes.push(Note {
                    id: NoteId::next(),
                    title: title.into(),
                    source: body.into(),
                    frontmatter: None,
                    folder,
                    path: Some(
                        base.join(match folder {
                            Some(f) if f == projects => "Projects",
                            Some(_) => "Archive",
                            None => "",
                        })
                        .join(format!("{title}.md")),
                    ),
                });
                index
            };
            let folder_note = seed_note(
                &mut this,
                "Projects",
                Some(projects),
                "# Projects\n\nThe folder note for Projects \u{2014} clicking the folder opens this.\n",
            );
            seed_note(&mut this, "Roadmap", Some(projects), "# Roadmap\n");
            seed_note(
                &mut this,
                "Launch checklist",
                Some(projects),
                "# Launch checklist\n",
            );
            seed_note(&mut this, "Old plan", Some(archive), "# Old plan\n");
            seed_note(
                &mut this,
                "Welcome",
                None,
                "# Welcome\n\nDrag files onto a folder to move them. Ctrl/Cmd+click and Shift+click select several at once.\n",
            );
            this.attachments.push(AttachmentFile {
                name: "backup.zip".into(),
                path: base.join("backup.zip"),
                folder: None,
                kind: crate::attachments::Kind::Archive,
            });
            this.attachments.push(AttachmentFile {
                name: "diagram.png".into(),
                path: base.join("diagram.png"),
                folder: None,
                kind: crate::attachments::Kind::Image,
            });
            // Multi-select the three Projects notes.
            this.explorer_selected = [
                "Projects/Projects.md",
                "Projects/Roadmap.md",
                "Projects/Launch checklist.md",
            ]
            .iter()
            .map(|key| key.to_string())
            .collect();
            this.explorer_anchor = Some("Projects/Projects.md".into());
            if let Some(id) = this.note_id(folder_note) {
                this.tabs.open(id);
            }
            this.ensure_open(folder_note, cx);
            this.pending_focus = this.note_id(folder_note);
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
            // SHOT_HISTORY=preview opens the rendered preview face.
            if std::env::var("SHOT_HISTORY").as_deref() == Ok("preview") {
                this.open_history_pane_for_note(note, HistoryPane::Preview, cx);
            } else {
                this.open_version_history_for_note(note, cx);
            }
        }
        if std::env::var_os("SHOT_TAGS").is_some() {
            // Direct assignment, like the other SHOT_* hooks:
            // show_in_left would persist the seeded view.
            this.left_open = true;
            this.left_view = LeftView::Tags;
        }
        // SHOT_BOOKMARKS=1 seeds the Bookmarks++ panel in memory only
        // (group, heading/block/search/folder rows, one broken target)
        // against whatever vault is loaded, for its screenshot.
        if std::env::var_os("SHOT_BOOKMARKS").is_some() {
            use crate::bookmarks::BookmarkTarget;
            let mut store = crate::bookmarks::BookmarkStore::default();
            if let Some(path) = this.notes.first().and_then(|n| n.path.clone()) {
                let rel = this.bookmark_rel_path(&path);
                store.add(BookmarkTarget::File { path: rel.clone() });
                store.add(BookmarkTarget::Heading {
                    path: rel.clone(),
                    heading: "Getting started".to_string(),
                });
                store.add(BookmarkTarget::Block {
                    path: rel,
                    block_id: "welcome".to_string(),
                });
            }
            if let Some(path) = this.notes.get(1).and_then(|n| n.path.clone()) {
                let rel = this.bookmark_rel_path(&path);
                store.add(BookmarkTarget::File { path: rel });
            }
            store.add(BookmarkTarget::Search {
                query: "tag:#todo path:notes".to_string(),
            });
            if let Some(path) = this.folders.first().and_then(|f| f.path.clone()) {
                let rel = this.bookmark_rel_path(&path);
                store.add(BookmarkTarget::Folder { path: rel });
            }
            store.add(BookmarkTarget::File {
                path: "Archive/Removed note.md".to_string(),
            });
            let group = store.create_group(Some("Reading list"));
            let grouped: Vec<String> = store
                .iter()
                .filter(|b| {
                    matches!(
                        b.target,
                        BookmarkTarget::Search { .. } | BookmarkTarget::Folder { .. }
                    )
                })
                .map(|b| b.id)
                .collect();
            for id in grouped {
                store.move_to_group(&id, Some(&group));
            }
            // Group first, like a curated list.
            store.move_step(&group, true);
            store.move_step(&group, true);
            store.move_step(&group, true);
            store.move_step(&group, true);
            store.move_step(&group, true);
            store.move_step(&group, true);
            this.bookmarks = store;
            this.sync_bookmarked_set();
            this.left_open = true;
            this.left_view = LeftView::Bookmarks;
        }
        if std::env::var_os("SHOT_SETTINGS").is_some() {
            this.settings.open = true;
        }
        // SHOT_SPELLCHECK=1 seeds an in-memory note whose prose
        // misspellings underline while its code, URL and wikilink
        // do not, for the spellcheck screenshot. In-memory only:
        // spellcheck is forced on with en_US and one ignored word,
        // none of it persisted.
        if std::env::var_os("SHOT_SPELLCHECK").is_some() {
            this.settings.spellcheck_enabled = true;
            this.settings.spellcheck_dictionary = crate::spellcheck::DictionaryKind::EnUs;
            this.spellcheck = None;
            this.spellcheck_ignored = vec!["MindVault".to_string()];
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                title: "Spellcheck".to_string(),
                source: "# Spellcheck\n\n\
                    Please recieve teh adress before tommorow. The colour \
                    of the seperate folders is definately wrong, and this \
                    sentance has a mispelling or two.\n\n\
                    MindVault is ignored in this vault, so it stays clean. \
                    Inline `teh` code, https://example.com/teh and \
                    [[Teh Note]] are never checked.\n\n\
                    ```rust\nlet teh = recieve();\n```\n\n\
                    - [ ] Fix teh adress list\n\
                    - Correct words stay unmarked\n"
                    .to_string(),
                frontmatter: Some("---\ntitle: teh frontmatter\n---\n".to_string()),
                folder: None,
                path: None,
            });
            if let Some(id) = this.note_id(note) {
                this.tabs.open(id);
            }
            this.ensure_open(note, cx);
            this.pending_focus = this.note_id(note);
        }
        // SHOT_GHOST=complete|spell|next seeds ghost-text
        // suggestions: a vault note teaching the index, then an
        // active note whose caret sits after a partial word
        // (complete), a misspelling (spell) or a space the
        // n-gram model can continue (next). In-memory only.
        if let Ok(mode) = std::env::var("SHOT_GHOST") {
            this.settings.core_disabled.remove("suggestions");
            this.notes.push(Note {
                id: NoteId::next(),
                title: "Project Alpha".to_string(),
                source: "# Project Alpha\n\nThe mindvault editor renders markdown \
                         beautifully. The mindvault editor is fast and quiet.\n"
                    .to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            let body = match mode.as_str() {
                "spell" => {
                    "# Ghost suggestions\n\nTab accepts the faint completion. \
                            Keep the two folders seperate"
                }
                "next" => {
                    "# Ghost suggestions\n\nTab accepts the faint completion. \
                           The mindvault "
                }
                _ => {
                    "# Ghost suggestions\n\nTab accepts the faint completion after \
                      the caret. I write every day in mindv"
                }
            };
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                title: "Ghost suggestions".to_string(),
                source: body.to_string(),
                frontmatter: None,
                folder: None,
                path: None,
            });
            if let Some(id) = this.note_id(note) {
                this.tabs.open(id);
            }
            this.left_open = false;
            this.right_open = false;
            this.suggest_vault_loaded();
            this.ensure_open(note, cx);
            this.pending_focus = this.note_id(note);
            if let Some(open) = this.open.get(&note) {
                let editor = open.editor.clone();
                editor.update(cx, |editor, cx| {
                    let end = editor.doc().blocks.len().saturating_sub(1);
                    editor.select(Selection::at(Cursor::new(end, Part::Body, usize::MAX)), cx);
                });
            }
        }
        // SHOT_WRITING=stats|emoji|slash seeds the writing aids
        // (Wave 8): stats = a note with a word-goal frontmatter, a
        // live selection, reading time and goal progress in the
        // status bar; emoji = the `:` shortcode picker open on
        // `:roc`; slash = the slash menu with its Insert section.
        // In-memory only: nothing persists.
        if let Ok(mode) = std::env::var("SHOT_WRITING") {
            let body = match mode.as_str() {
                "emoji" => "# Ship it\n\nThe release is ready — ",
                "slash" => "",
                _ => concat!(
                    "# The long draft\n\n",
                    "This chapter is the one the whole book turns on, and it has to ",
                    "earn its length. Every scene here was rewritten at least twice, ",
                    "and the middle still sags where the argument repeats itself.\n\n",
                    "The goal in the frontmatter keeps the session honest: write ",
                    "toward the number, then stop and read it back cold tomorrow.\n",
                ),
            };
            let note = this.notes.len();
            this.notes.push(Note {
                id: NoteId::next(),
                title: "Writing".to_string(),
                source: body.to_string(),
                frontmatter: Some("---\nword-goal: 120\n---\n".to_string()),
                folder: None,
                path: None,
            });
            if let Some(id) = this.note_id(note) {
                this.tabs.open(id);
            }
            this.ensure_open(note, cx);
            this.pending_focus = this.note_id(note);
            this.left_open = false;
            this.right_open = false;
            if let Some(open) = this.open.get(&note) {
                let editor = open.editor.clone();
                editor.update(cx, |editor, cx| {
                    let end = editor.doc().blocks.len().saturating_sub(1);
                    editor.select(Selection::at(Cursor::new(end, Part::Body, usize::MAX)), cx);
                    match mode.as_str() {
                        // Typed, not spliced, so the menus open the
                        // way a keystroke opens them.
                        "emoji" => {
                            editor.insert_text(":", cx);
                            editor.insert_text("roc", cx);
                        }
                        "slash" => {
                            editor.insert_text("/", cx);
                            editor.insert_text("insert", cx);
                        }
                        _ => {
                            // A selection across the first sentence, for
                            // the selection stats in the status bar.
                            editor.select(
                                Selection::new(
                                    Cursor::new(1, Part::Body, 0),
                                    Cursor::new(1, Part::Body, 52),
                                ),
                                cx,
                            );
                        }
                    }
                });
            }
        }
        // Slow-startup diagnostic (Settings -> General): the time
        // to a restored, interactive vault, reported when it is
        // slow enough to wonder about. Shot seeds skip it: their
        // clock is the harness's, not the app's.
        // SHOT_UPDATE_BANNER=1 seeds an available update so the
        // pill photographs without a release or the network.
        // In-memory only; the check loop below stands down in shot
        // runs, so nothing overwrites the seed.
        if let Some(shot_update) = std::env::var_os("SHOT_UPDATE_BANNER")
            && let Ok(version) = crate::update::Version::parse("0.2.0")
        {
            let platform =
                crate::update::Platform::current().unwrap_or(crate::update::Platform::LinuxX86_64);
            let seeded = crate::update::AvailableUpdate {
                version: version.clone(),
                tag: format!("v{version}"),
                release_name: format!("MindVault v{version}"),
                html_url: "https://github.com/JaberChowdhury/MindVault/releases".to_string(),
                notes: "## What's new in v0.2.0\n\nAll changes since v0.0.1.\n\n### \u{2728} Features\n\n- **cli:** `mindvault open` launches the GUI\n- **wave14:** i18n framework + locales\n\n### \u{1f41b} Bug fixes\n\n- **icon:** dock icon groups with running dot\n- **modal:** unified modal shell, topbar close X\n- **panel:** left/right panel text contrast\n\n**Full changelog:** https://github.com/JaberChowdhury/MindVault/compare/v0.0.1...v0.2.0".to_string(),
                asset: crate::update::Asset {
                    name: platform.asset_name(&version),
                    url: "https://example.invalid/update".to_string(),
                    size: 48_200_000,
                },
                sums: None,
                allow_local_urls: false,
            };
            // SHOT_UPDATE_BANNER=downloading|restart|failed|checking
            // seeds those pill states; anything else seeds
            // "available". SHOT_UPDATE_PILL=closed photographs the
            // pill alone; otherwise its dropdown is open.
            this.updater.state = match shot_update.to_string_lossy().as_ref() {
                "downloading" => crate::update::UpdateState::Downloading {
                    // 16%, like MD's Zed screenshot.
                    downloaded: 7_712_000,
                    update: Box::new(seeded),
                },
                "restart" => crate::update::UpdateState::ReadyToRestart {
                    exe: std::path::PathBuf::from("/tmp/mindvault"),
                    windows_helper: None,
                    update: Box::new(seeded),
                },
                "failed" => crate::update::UpdateState::Failed {
                    message: "Download failed: connection reset while fetching the release archive. Your current version is untouched.".to_string(),
                    update: Some(Box::new(seeded)),
                },
                "checking" => crate::update::UpdateState::Checking,
                _ => crate::update::UpdateState::Available(Box::new(seeded)),
            };
            this.updater.pill_open = std::env::var("SHOT_UPDATE_PILL").as_deref() != Ok("closed");
            this.updater.show_notes = std::env::var_os("SHOT_UPDATE_NOTES").is_some();
        }
        // Auto-update: startup check (when the setting is on) plus
        // the 6-hour re-check loop. Never installs without a click.
        this.start_update_loop(cx);
        this.settings.startup_ms =
            u64::try_from(startup_started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let accounted: u64 = this
            .settings
            .startup_breakdown
            .iter()
            .map(|(_, ms)| *ms)
            .sum();
        this.settings.startup_breakdown.push((
            "hooks & update check".to_string(),
            this.settings.startup_ms.saturating_sub(accounted),
        ));
        if this.settings.notify_slow_startup
            && this.settings.startup_ms > 3_000
            && std::env::var_os("SHOT_APPEARANCE").is_none()
        {
            let ms = this.settings.startup_ms;
            let breakdown =
                crate::diagnostics::startup_breakdown_line(&this.settings.startup_breakdown);
            this.show_notice(
                format!(
                    "Startup took {:.1}s ({breakdown}). Settings \u{2192} General \u{2192} Advanced can turn this notice off; full breakdown in Settings \u{2192} About.",
                    ms as f64 / 1000.0
                ),
                cx,
            );
        }
        this
    }

    /// Bind the app's chords. Called once at startup, before the first window.
    ///
    /// Written per platform rather than with `secondary-`: the static
    /// `KeyBinding::new` parses without an OS, so only the concrete modifier
    /// is a valid chord there.
    pub fn init(cx: &mut App) {
        // Obsidian's `==highlight==`: the mark the editor's toggle
        // already knew, registered so it parses, paints and saves.
        // `<mark>` reads as the same mark.
        markdown::AppExt::set_marks(
            cx,
            markdown::Marks::new().with(editor::HIGHLIGHT_MARK, "=="),
        );
        markdown::AppExt::set_mark_paint(cx, |name, theme| {
            (name == editor::HIGHLIGHT_MARK).then_some(markdown::MarkPaint {
                background: Some(markdown::default_highlight(
                    markdown::HighlightColor::Yellow,
                    theme,
                )),
                ..Default::default()
            })
        });
        tree::init(cx);
        // Canvas key bindings; after `editor::init` (the host's job,
        // done before this in both main and the shot example), as the
        // canvas binds escape over the editor's own.
        canvas::init(cx);
        // Command chords come from the registry plus the persisted
        // overrides, so a rebind survives restart without a second list.
        let global = crate::vault_config::load_global();
        // The dialect documents are read in, installed before any
        // document is constructed (strict line breaks).
        markdown::AppExt::set_parse_options(
            cx,
            markdown::ParseOptions {
                strict_line_breaks: global.strict_line_breaks,
            },
        );
        crate::commands::bind_all(
            cx,
            &crate::commands::clean_overrides(&global.hotkey_overrides),
        );
        crate::switcher::bind(cx);
        // Document zoom: 10% steps, 25%..500% of the configured
        // reading size (see `fonts.rs`); `apply_zoom` installs the
        // exact step/range for the restored fonts. This default
        // only covers chords before restore.
        <App as editor::AppExt>::set_editor_text_size(
            cx,
            editor::TextSize {
                step: 1.6,
                min: 2.0,
                max: 80.0,
            },
        );
        cx.bind_keys([
            KeyBinding::new("enter", OpenSearchResult, Some(SEARCH_CONTEXT)),
            KeyBinding::new("down", SearchNextResult, Some(SEARCH_CONTEXT)),
            KeyBinding::new("enter", AiChatSend, Some(ai_pane::AI_CHAT_CONTEXT)),
            KeyBinding::new("up", SearchPreviousResult, Some(SEARCH_CONTEXT)),
            KeyBinding::new("enter", CommitProperty, Some(PROPERTY_CONTEXT)),
            KeyBinding::new("escape", CancelProperty, Some(PROPERTY_CONTEXT)),
            KeyBinding::new(
                "enter",
                CommitBookmarkRename,
                Some(bookmarks_pane::BOOKMARK_RENAME_CONTEXT),
            ),
            KeyBinding::new(
                "escape",
                CancelBookmarkRename,
                Some(bookmarks_pane::BOOKMARK_RENAME_CONTEXT),
            ),
            KeyBinding::new(
                "enter",
                CommitFileRename,
                Some(file_ops::FILE_RENAME_CONTEXT),
            ),
            KeyBinding::new(
                "escape",
                CancelFileRename,
                Some(file_ops::FILE_RENAME_CONTEXT),
            ),
            KeyBinding::new(
                "enter",
                ConfirmSavePrompt,
                Some(file_ops::SAVE_PROMPT_CONTEXT),
            ),
            KeyBinding::new(
                "escape",
                CancelSavePrompt,
                Some(file_ops::SAVE_PROMPT_CONTEXT),
            ),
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
            KeyBinding::new(
                "enter",
                crate::todo_board::CommitTodoEdit,
                Some(crate::todo_board::TODO_CONTEXT),
            ),
            KeyBinding::new(
                "escape",
                crate::todo_board::CancelTodoEdit,
                Some(crate::todo_board::TODO_CONTEXT),
            ),
            KeyBinding::new("escape", CloseSettings, None),
            KeyBinding::new("enter", SettingsSearchJump, Some(SETTINGS_SEARCH_CONTEXT)),
            KeyBinding::new("tab", ModalFocusNext, Some(SETTINGS_CONTEXT)),
            KeyBinding::new("shift-tab", ModalFocusPrev, Some(SETTINGS_CONTEXT)),
            KeyBinding::new("tab", ModalFocusNext, Some(DIALOG_CONTEXT)),
            KeyBinding::new("shift-tab", ModalFocusPrev, Some(DIALOG_CONTEXT)),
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
            // The vault-replace dialog's fields: Enter refreshes the
            // preview, Escape closes — only while a dialog field is
            // focused. Apply is deliberately not on a key: replacing
            // across the vault takes a click on the counted button.
            KeyBinding::new(
                "enter",
                crate::vault_replace::VaultReplaceConfirm,
                Some(crate::vault_replace::VAULT_REPLACE_CONTEXT),
            ),
            KeyBinding::new(
                "escape",
                crate::vault_replace::VaultReplaceDismiss,
                Some(crate::vault_replace::VAULT_REPLACE_CONTEXT),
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
            // Slides presentation keys, only while the overlay holds
            // the keyboard (Obsidian/reveal conventions).
            KeyBinding::new(
                "right",
                crate::slides::SlideNext,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            KeyBinding::new(
                "down",
                crate::slides::SlideNext,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            KeyBinding::new(
                "space",
                crate::slides::SlideNext,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            KeyBinding::new(
                "pagedown",
                crate::slides::SlideNext,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            KeyBinding::new(
                "left",
                crate::slides::SlidePrevious,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            KeyBinding::new(
                "up",
                crate::slides::SlidePrevious,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            KeyBinding::new(
                "pageup",
                crate::slides::SlidePrevious,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            KeyBinding::new(
                "home",
                crate::slides::SlideFirst,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            KeyBinding::new(
                "end",
                crate::slides::SlideLast,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            KeyBinding::new(
                "s",
                crate::slides::SlideSpeaker,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            KeyBinding::new(
                "o",
                crate::slides::SlideOverview,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            KeyBinding::new(
                "escape",
                crate::slides::SlideClose,
                Some(crate::slides::SLIDES_CONTEXT),
            ),
            // Mind map keys, only while the pane holds the keyboard.
            KeyBinding::new(
                "0",
                crate::mindmap_view::MindMapFit,
                Some(crate::mindmap_view::MINDMAP_CONTEXT),
            ),
            KeyBinding::new(
                "+",
                crate::mindmap_view::MindMapZoomIn,
                Some(crate::mindmap_view::MINDMAP_CONTEXT),
            ),
            KeyBinding::new(
                "=",
                crate::mindmap_view::MindMapZoomIn,
                Some(crate::mindmap_view::MINDMAP_CONTEXT),
            ),
            KeyBinding::new(
                "-",
                crate::mindmap_view::MindMapZoomOut,
                Some(crate::mindmap_view::MINDMAP_CONTEXT),
            ),
            KeyBinding::new(
                "escape",
                crate::mindmap_view::MindMapClose,
                Some(crate::mindmap_view::MINDMAP_CONTEXT),
            ),
            // The web viewer's address field: Enter navigates,
            // Escape closes the pane.
            KeyBinding::new(
                "enter",
                web_pane::WebAddressConfirm,
                Some(web_pane::WEB_ADDRESS_CONTEXT),
            ),
            KeyBinding::new(
                "escape",
                web_pane::WebAddressDismiss,
                Some(web_pane::WEB_ADDRESS_CONTEXT),
            ),
            KeyBinding::new(
                "enter",
                feat_web_pane::FeatWebConfirm,
                Some(feat_web_pane::FEAT_WEB_CONTEXT),
            ),
            KeyBinding::new(
                "escape",
                feat_web_pane::FeatWebDismiss,
                Some(feat_web_pane::FEAT_WEB_CONTEXT),
            ),
        ]);
    }
}

// `NotesApp` method groups, split mechanically from this file
// (Wave 7 architecture): each submodule is one `impl NotesApp`
// block holding whole sections of the former 19k-line impl, with
// private methods widened to `pub(super)`. Types, state and
// construction stay here; behaviour is unchanged.
mod actions;
mod ai_pane;
pub(crate) use ai_pane::render_ai_settings;
mod bases_pane;
mod bookmarks_pane;
mod breadcrumb_pane;
mod canvas_drawings;
mod commands_pane;
mod export_pane;
mod feat_index;
mod feat_web_pane;
pub(crate) mod file_ops;
mod formatting_pane;
mod graph_kanban;
mod import_pane;
mod inspector;
mod links_tasks;
mod mcp_log_pane;
mod media_pane;
mod multi_window;
mod obsidian_pane;
mod study_features;
pub(crate) use obsidian_pane::render_migration;
mod organise;
mod paint;
mod panes;
mod plugin_host;
mod publish_pane;
mod reading_pane;
mod settings_panes;
mod sync_pane;
pub(crate) use sync_pane::render_sync_settings;
mod templates_capture;
mod toast;
mod update_pane;
pub(crate) use update_pane::render_notes_markdown;
mod vault;
mod vault_changes;
mod vault_replace_pane;
mod visual_pane;
mod web_pane;
impl Render for NotesApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Paint-time host callbacks must not read this entity while
        // it is leased for render (see wikilinks::host_leased).
        crate::wikilinks::set_host_leased(true);
        self.sync_sidebar_anims(cx);
        // The editor's Ctrl/Cmd +/-/0 chords move the shared zoom
        // adjustment directly; adopt + persist it here so zoom
        // survives restart however it was changed.
        self.sync_zoom_from_editor(cx);
        self.flush_shared_broadcasts(cx);
        if window.is_window_active() && crate::multi_window::claim_global_host(self.window_id) {
            self.install_global_hosts(cx);
        }
        self.apply_pending_uri(window, cx);
        // SHOT_MENU=file|export|editor|bottom|folder|status: open that menu on
        // first render for the headless shot example (menus need a
        // window, which `new` does not have). In-memory only.
        if !self.shot_menu_done
            && let Ok(mode) = std::env::var("SHOT_MENU")
        {
            self.shot_menu_done = true;
            let viewport = window.viewport_size();
            match mode.as_str() {
                "status" => {
                    let items = self.status_details_items(1284, 7312, 3, 2000, false);
                    self.status_menu.open(
                        (),
                        Place::At(Point::new(
                            viewport.width - px(theme::layout::LENGTH_320),
                            viewport.height - px(theme::layout::LENGTH_40),
                        )),
                        items,
                        |this, path, _window, cx| this.handle_status_details(path, cx),
                        window,
                        cx,
                    );
                }
                "editor" => {
                    let items = self.editor_menu_items(cx);
                    self.editor_menu.open(
                        (),
                        Place::At(Point::new(
                            viewport.width - px(theme::layout::LENGTH_320),
                            px(theme::layout::LENGTH_48),
                        )),
                        items,
                        |this, path, window, cx| this.handle_editor_menu(path, window, cx),
                        window,
                        cx,
                    );
                }
                "file" | "export" | "bottom" => {
                    if let Some(note) =
                        self.active_note()
                            .or(if self.notes.is_empty() { None } else { Some(0) })
                    {
                        let key = ExplorerMenu::Note(note);
                        let items = self.explorer_menu_items(key);
                        let at = if mode == "bottom" {
                            Point::new(
                                px(theme::layout::LENGTH_120),
                                viewport.height - px(theme::layout::LENGTH_40),
                            )
                        } else {
                            Point::new(px(theme::layout::LENGTH_120), px(theme::layout::LENGTH_120))
                        };
                        self.explorer_menu.open(
                            key,
                            Place::At(at),
                            items,
                            move |this, path, window, cx| {
                                this.handle_explorer_menu(key, path, window, cx);
                            },
                            window,
                            cx,
                        );
                        if mode == "export" {
                            // Row 25 is the Export submenu; pointing
                            // at it opens its panel.
                            self.explorer_menu.point_at(&[25]);
                        }
                    }
                }
                "folder" => {
                    if let Some(folder) = self
                        .folders
                        .iter()
                        .position(|f| f.path.is_some() && f.path != self.vault_path)
                    {
                        let key = ExplorerMenu::Folder(folder);
                        let items = self.explorer_menu_items(key);
                        self.explorer_menu.open(
                            key,
                            Place::At(Point::new(
                                px(theme::layout::LENGTH_120),
                                px(theme::layout::LENGTH_120),
                            )),
                            items,
                            move |this, path, window, cx| {
                                this.handle_explorer_menu(key, path, window, cx);
                            },
                            window,
                            cx,
                        );
                    }
                }
                _ => {}
            }
        }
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
        if let Some(note) = self.pending_focus.take().and_then(|id| self.note_index(id))
            && let Some(open) = self.open.get(&note)
        {
            // A reading tab focuses its read-only surface, never
            // the hidden editor: keystrokes must not reach a
            // document nobody can see being edited.
            let handle = if open.view.mode.is_reading() {
                open.view.focus.clone()
            } else {
                open.editor.read(cx).focus_handle(cx)
            };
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
        if let Some(view) = &self.slides {
            let handle = view.update(cx, |view, _| {
                std::mem::take(&mut view.state.focus_next).then(|| view.state.focus.clone())
            });
            if let Some(handle) = handle {
                window.focus(&handle, cx);
            }
        }
        if let Some(state) = &mut self.mindmap {
            if std::mem::take(&mut state.focus_next) {
                let handle = state.focus.clone();
                window.focus(&handle, cx);
            }
            if state.fit_next {
                if state.bounds.get().is_some() {
                    state.fit();
                    state.fit_next = false;
                } else {
                    // Bounds land in prepaint; ask for one more frame
                    // so the fit actually happens.
                    cx.notify();
                }
            }
        } // Link preview cards queue fetches at paint; starting them
        // here (and on each landing) keeps paint side-effect-free.
        self.drain_web_preview_queue(cx);
        // OCR search background scan (no-op when the plugin is off
        // or the attachment set is unchanged since the last pass).
        self.maybe_start_ocr_scan(cx, false);
        self.open_pending_canvas_menu(window, cx);
        if std::mem::take(&mut self.bookmark_focus_next)
            && let Some(rename) = &self.bookmark_rename
        {
            let handle = rename.field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            let end = rename.field.read(cx).content().len();
            rename
                .field
                .update(cx, |field, cx| field.select(0..end, cx));
        }
        if std::mem::take(&mut self.file_rename_focus_next)
            && let Some(rename) = &self.file_rename
        {
            let handle = rename.field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            let end = rename.field.read(cx).content().len();
            rename
                .field
                .update(cx, |field, cx| field.select(0..end, cx));
            self.file_rename_armed = true;
        } else if self.file_rename_armed
            && let Some(rename) = &self.file_rename
            && !rename.field.read(cx).focus_handle(cx).is_focused(window)
        {
            // Blur commits (Obsidian title behaviour). Deferred:
            // committing renames files and repaints the tree.
            self.file_rename_armed = false;
            let entity = cx.entity();
            cx.defer(move |cx| {
                entity.update(cx, |this, cx| this.commit_file_rename(cx));
            });
        }
        if std::mem::take(&mut self.save_prompt_focus_next)
            && let Some(prompt) = &self.save_prompt
        {
            let handle = prompt.field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            let end = prompt.field.read(cx).content().len();
            prompt
                .field
                .update(cx, |field, cx| field.select(0..end, cx));
        }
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
        if std::mem::take(&mut self.vault_replace.focus_next) {
            let handle = self.vault_replace.query.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            let end = self.vault_replace.query.read(cx).content().len();
            self.vault_replace
                .query
                .update(cx, |field, cx| field.select(0..end, cx));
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
        if std::mem::take(&mut self.vault_switcher_focus_next) {
            let handle = self.key_focus_handle("vault-switcher", cx);
            window.focus(&handle, cx);
        }
        if std::mem::take(&mut self.tab_group_focus_next) {
            let handle = self.tab_group_name_field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            let end = self.tab_group_name_field.read(cx).content().len();
            self.tab_group_name_field
                .update(cx, |field, cx| field.select(0..end, cx));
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

        let root =
            stack::column()
                .id("bezel-notes")
                .size_full()
                .gap(px(theme::layout::space_0()))
                .bg(theme.window_bg())
                // Global ink floor: bare text anywhere in the shell
                // inherits primary ink, never GPUI's near-black
                // default (black-on-dark panel rows, MD 2026-12-22).
                .text_color(theme.text)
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
                .on_action(cx.listener(Self::commit_bookmark_rename_action))
                .on_action(cx.listener(Self::cancel_bookmark_rename_action))
                .on_action(cx.listener(Self::commit_file_rename_action))
                .on_action(cx.listener(Self::cancel_file_rename_action))
                .on_action(cx.listener(Self::confirm_save_prompt_action))
                .on_action(cx.listener(Self::cancel_save_prompt_action))
                .on_action(cx.listener(Self::cancel_property_action))
                .on_action(cx.listener(Self::on_submit_capture))
                .on_action(cx.listener(Self::on_ai_chat_send))
                .on_action(cx.listener(Self::on_submit_template_prompt))
                .on_action(cx.listener(|this, _: &web_pane::WebAddressConfirm, _, cx| {
                    this.web_address_confirm(cx)
                }))
                .on_action(cx.listener(|this, _: &web_pane::WebAddressDismiss, _, cx| {
                    this.close_web_viewer(cx)
                }))
                .on_action(
                    cx.listener(|this, _: &feat_web_pane::FeatWebConfirm, _, cx| {
                        this.feat_web_confirm(cx)
                    }),
                )
                .on_action(
                    cx.listener(|this, _: &feat_web_pane::FeatWebDismiss, _, cx| {
                        this.close_feat_web(cx)
                    }),
                )
                .on_action(
                    cx.listener(|this, _: &crate::switcher::SwitcherNext, _, cx| {
                        this.switcher_step(1, cx)
                    }),
                )
                .on_action(
                    cx.listener(|this, _: &crate::switcher::SwitcherPrevious, _, cx| {
                        this.switcher_step(-1, cx)
                    }),
                )
                .on_action(
                    cx.listener(|this, _: &crate::switcher::SwitcherConfirm, window, cx| {
                        this.switcher_confirm(crate::switcher::OpenMode::Current, window, cx)
                    }),
                )
                .on_action(cx.listener(
                    |this, _: &crate::switcher::SwitcherConfirmNewTab, window, cx| {
                        this.switcher_confirm(crate::switcher::OpenMode::NewTab, window, cx)
                    },
                ))
                .on_action(cx.listener(
                    |this, _: &crate::switcher::SwitcherConfirmSplit, window, cx| {
                        this.switcher_confirm(crate::switcher::OpenMode::SplitRight, window, cx)
                    },
                ))
                .on_action(
                    cx.listener(|this, _: &crate::switcher::SwitcherCreate, window, cx| {
                        this.switcher_create(window, cx)
                    }),
                )
                .on_action(
                    cx.listener(|this, _: &crate::switcher::SwitcherDismiss, _, cx| {
                        this.close_switcher(cx)
                    }),
                )
                .on_action(
                    cx.listener(|this, _: &crate::switcher::SwitcherPageNext, _, cx| {
                        this.switcher_jump(10, cx)
                    }),
                )
                .on_action(
                    cx.listener(|this, _: &crate::switcher::SwitcherPagePrevious, _, cx| {
                        this.switcher_jump(-10, cx)
                    }),
                )
                .on_action(
                    cx.listener(|this, _: &crate::switcher::SwitcherFirst, _, cx| {
                        this.switcher_jump(isize::MIN, cx)
                    }),
                )
                .on_action(
                    cx.listener(|this, _: &crate::switcher::SwitcherLast, _, cx| {
                        this.switcher_jump(isize::MAX, cx)
                    }),
                )
                .on_action(cx.listener(Self::on_find_next))
                .on_action(cx.listener(Self::on_find_previous))
                .on_action(cx.listener(Self::on_close_find))
                .on_action(cx.listener(Self::on_vault_replace_confirm))
                .on_action(cx.listener(Self::on_vault_replace_dismiss))
                .child(self.title_bar(&theme, window, cx))
                .child(
                    stack::row()
                        .flex_1()
                        .min_h_0()
                        .gap(px(theme::layout::space_0()))
                        .when(self.settings.show_ribbon, |row| {
                            row.child(self.ribbon(&theme, window, cx))
                        })
                        .child(self.workspace(&theme, window, cx)),
                )
                .when(self.terminal.open, |column| {
                    column.child(self.render_terminal(&theme, cx))
                })
                .child(self.status_bar(&theme, window, cx));
        let root = crate::commands::register_handlers(root, cx);

        // Bezel `ui::pending` which-key overlay for multi-stroke
        // sequences; it needs the window, so first render creates it.
        if self.pending_keys.is_none() {
            self.pending_keys = Some(cx.new(|cx| ui::pending::PendingKeys::new(window, cx)));
        }
        // Keyboard-first entry points: opening Settings lands focus
        // on its nav, the delete dialog on Cancel (the safe button),
        // so Tab/Enter/Esc work without a mouse click first.
        if self.focus_settings_next {
            self.focus_settings_next = false;
            if self.settings.open && !self.settings.in_own_window {
                let key = format!("settings-nav-{}", self.settings.tab.name());
                let handle = self.key_focus_handle(&key, cx);
                window.focus(&handle, cx);
            }
        }
        if self.pending_delete.is_some() {
            if !self.delete_focus_done {
                self.delete_focus_done = true;
                let handle = self.key_focus_handle("delete-cancel", cx);
                window.focus(&handle, cx);
            }
        } else {
            self.delete_focus_done = false;
        }
        let mut frame = gpui::div()
            .relative()
            .size_full()
            // Mouse back/forward buttons navigate the focused
            // pane's trail, like Obsidian.
            .on_mouse_down(
                gpui::MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|this, _, _, cx| this.back(cx)),
            )
            .on_mouse_down(
                gpui::MouseButton::Navigate(gpui::NavigationDirection::Forward),
                cx.listener(|this, _, _, cx| this.forward(cx)),
            );
        // SHOT_BACKDROP=#rrggbb|photo: paint a desktop behind the
        // window for the headless shot example (glass audit). Never
        // set outside screenshot runs.
        if let Some(backdrop) = shot_backdrop() {
            frame = frame.child(backdrop);
        }
        frame = frame.child(ui::window::frame(root, window, cx));
        // The update pill lives in the status bar; only its
        // anchored dropdown paints here, over the workspace.
        if let Some(dropdown) = self.update_dropdown(&theme, window, cx) {
            frame = frame.child(dropdown);
        }
        if self.settings.open && self.settings.in_own_window {
            // Settings is up in its own window (settings_window.rs
            // renders this same entity there); never also paint
            // the modal here.
        } else if self.settings.open && self.settings.settings_in_window {
            // A site that set `settings.open` directly instead of
            // going through `open_settings`: honour the standing
            // preference and move this visit into the window.
            // Deferred — opening a window mid-render is not
            // allowed; the flag settles synchronously so this
            // runs once.
            self.settings.in_own_window = true;
            let entity = cx.entity();
            cx.defer(move |cx| crate::settings_window::open(entity, cx));
        } else if self.settings.open {
            frame = frame.child(crate::settings::render(self, &theme, window, cx));
        }
        if self.pdf_export.open {
            frame = frame.child(crate::pdf_export::render(self, &theme, window, cx));
        }
        if self.export_dialog.open {
            frame = frame.child(crate::export::render(self, &theme, window, cx));
        }
        if self.publish_dialog.open {
            frame = frame.child(crate::publish::render(self, &theme, window, cx));
        }
        if self.mermaid_viewer.is_some() {
            frame = frame.child(self.render_mermaid_viewer(&theme, window, cx));
        }
        if self.import_wizard.is_some() {
            frame = frame.child(self.render_import_wizard(&theme, window, cx));
        }
        if self.diagram_editor.is_some() {
            frame = frame.child(self.render_diagram_editor(&theme, window, cx));
        }
        if self.help_open {
            frame = frame.child(self.render_help(&theme, cx));
        }
        if self.mcp_log.is_some() {
            frame = frame.child(self.render_mcp_log(&theme, cx));
        }
        if self.pending_delete.is_some() {
            frame = frame.child(self.render_delete_confirm(&theme, cx));
        }
        if self.duplicates_open() {
            frame = frame.child(self.render_duplicates(&theme, cx));
        }
        if self.tag_rename.is_some() {
            frame = frame.child(self.render_tag_rename(&theme, cx));
        }
        if self.save_prompt.is_some() {
            frame = frame.child(self.render_save_prompt(&theme, cx));
        }
        frame = frame.child(self.render_git_overlays(&theme, cx));
        if self.sync_panel.open {
            frame = frame.child(self.render_sync_dialog(&theme, cx));
        }
        if self.snapshot_browser.is_some() {
            frame = frame.child(self.render_snapshot_browser(&theme, cx));
        }
        if self.palette_open {
            frame = frame.child(crate::commands::render_palette(self, &theme, window, cx));
        }
        if let Some(view) = &self.slides {
            frame = frame.child(view.clone());
        }
        if self.switcher_open {
            frame = frame.child(crate::switcher::render_switcher(self, &theme, window, cx));
        }
        if self.template_picker_open {
            frame = frame.child(crate::templates::render_picker(self, &theme, cx));
        }
        if self.feat_web.is_some() {
            frame = frame.child(self.render_feat_web(&theme, cx));
        }
        if self.template_prompt.is_some() {
            frame = frame.child(crate::templater::render_prompt(self, &theme, cx));
        }
        if self.capture.open {
            frame = frame.child(crate::quick_capture::render(self, &theme, cx));
        }
        if self.system.modal.is_some() {
            frame = frame.child(crate::system_features::render_modal(self, &theme, cx));
        }
        if self.vault_replace.open {
            frame = frame.child(crate::vault_replace::render(self, &theme, cx));
        }
        if self.task_dialog.is_some() {
            frame = frame.child(crate::tasks::render_dialog(self, &theme, cx));
        }
        if self.todo_pane().is_some_and(|pane| pane.has_modal()) {
            frame = frame.child(crate::todo_board::render_modal(self, &theme, window, cx));
        }
        if self.workspace_switcher_open {
            frame = frame.child(self.render_workspace_switcher(&theme, cx));
        }
        if self.vault_switcher_open {
            frame = frame.child(self.render_vault_switcher(&theme, cx));
        }
        if !self.toasts.is_empty() {
            frame = frame.child(self.render_toasts(&theme, cx));
        }
        if self.tab_group_editing.is_some() {
            frame = frame.child(self.render_tab_group_editor(&theme, cx));
        }
        if self.icon_target.is_some() {
            frame = frame.child(crate::iconize::render_overlay(self, &theme, cx));
        }
        if self.settings.show_stats {
            frame = frame.child(self.perf.render(window));
        }
        if self.whichkey.visible() {
            frame = frame.child(crate::commands::render_whichkey(self, &theme));
        }
        if let Some(pending) = self.pending_keys.clone() {
            frame = frame.child(
                gpui::div()
                    .absolute()
                    .bottom(px(theme::layout::space_48()))
                    .right(px(theme::layout::space_16()))
                    .child(pending),
            );
        }
        // Keyboard focus traversal (Tab/Shift+Tab between controls,
        // `ui::focus`), the which-key modifier watcher, and the modal
        // Tab traps. Without the traversal handler the globally bound
        // FocusNext/FocusPrev actions dispatched to nobody and
        // keyboard-only flow outside the editor was dead (Wave 11).
        if self.whichkey_activation.is_none() {
            self.whichkey_activation =
                Some(cx.observe_window_activation(window, |this, window, cx| {
                    if !window.is_window_active() && this.whichkey.focus_lost() {
                        cx.notify();
                    }
                }));
        }
        let frame = ui::focus::traversal(frame)
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_key_down(cx.listener(|this, _: &gpui::KeyDownEvent, _, cx| {
                this.dismiss_whichkey(cx);
            }))
            .on_action(cx.listener(|this, _: &ModalFocusNext, window, cx| {
                let keys = this.modal_focus_keys();
                this.focus_step_in(&keys, 1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ModalFocusPrev, window, cx| {
                let keys = this.modal_focus_keys();
                this.focus_step_in(&keys, -1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SettingsSearchJump, _, cx| {
                this.jump_to_first_settings_result(cx);
            }));
        crate::wikilinks::set_host_leased(false);
        frame
    }
}
/// The `SHOT_BACKDROP` desktop painted behind the window in
/// screenshot runs (see the call site in `render`): a solid
/// `#rrggbb`, or `photo` for a busy saturated checker with a
/// bright band — the unblurred worst case glass has to survive.
/// Read once; unset in every real run.
fn shot_backdrop() -> Option<AnyElement> {
    static BACKDROP: std::sync::LazyLock<Option<String>> =
        std::sync::LazyLock::new(|| std::env::var("SHOT_BACKDROP").ok());
    let spec = BACKDROP.as_deref()?;
    if spec == "photo" {
        let mut grid = gpui::div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col();
        for row in 0..7 {
            let mut strip = gpui::div().flex().flex_1();
            for col in 0..12 {
                let color = match (row, (row + col) % 3) {
                    (0, _) => "#87beeb",
                    (_, 0) => "#28a03c",
                    (_, 1) => "#e8c832",
                    _ => "#2040c0",
                };
                strip =
                    strip.child(gpui::div().flex_1().bg(
                        crate::themes::parse_hex(color).unwrap_or(gpui::hsla(0.0, 0.0, 0.5, 1.0)),
                    ));
            }
            grid = grid.child(strip);
        }
        return Some(grid.into_any_element());
    }
    let color = crate::themes::parse_hex(spec)?;
    Some(
        gpui::div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(color)
            .into_any_element(),
    )
}

// ---- the vault -----------------------------------------------------------

/// Scan counts + truncation notice, for the scale harness.
#[allow(dead_code)] // scale harness only
pub(crate) fn scan_vault_counts(root: &Path) -> Option<(usize, usize, usize, Option<String>)> {
    let (_, folders, notes, attachments, notice) = read_vault(root, &[])?;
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
    excluded: &[String],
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
        root,
        excluded,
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
    root: &Path,
    dir: &Path,
    excluded: &[String],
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
        // Excluded files/folders never enter the explorer (or the
        // caps): the pattern list is this vault's, read before scan.
        if let Some(rel) = crate::explorer_ops::rel_key(root, &entry)
            && crate::explorer_ops::is_excluded(excluded, &rel)
        {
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
            root,
            &dir,
            excluded,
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
        id: NoteId::next(),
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
        // The 250px default (and the 190px minimum) cannot fit five
        // labelled tabs + close; a widened pane gets labels back.
        assert!(inspector_icon_only(190.0));
        assert!(inspector_icon_only(250.0));
        assert!(inspector_icon_only(340.0));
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
