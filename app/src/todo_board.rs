//! `.todo` boards: the board pane, card modal, and host wiring.
//!
//! Format/model lives in [`crate::todo_format`] (pure JSON model);
//! this module is everything GPUI: a board opens as a pane with a
//! synthetic tab (the Vault-statistics pattern — a `NoteId` with no
//! note behind it, mapped to the board's path in
//! `NotesApp::todo_tabs`), so the tab strip, pin/group/reorder,
//! split panes and stacked columns treat it like any tab while the
//! file itself never enters the note save path. Exactly one board's
//! state is held (`NotesApp::todo_pane`); other board tabs reopen
//! from disk on click, which is safe because every edit writes
//! through atomically at once — there is no dirty board state to
//! lose, only view state (filter/sort/menus).
//!
//! Persistence contract (mirrors bases): each mutation serialises
//! the whole board and `save::atomic_write_bytes` it, recording the
//! write in `own_writes`. Before writing, the on-disk hash is
//! checked against the baseline this pane loaded/saved at; a
//! mismatch refuses the write and raises a conflict banner with a
//! reload action instead of clobbering an external edit. The vault
//! watcher only tracks `.md`, so external changes are detected by
//! polling the open board's hash on the watcher's 300ms tick
//! (`todo_check_external`, hooked in `drain_watcher`): clean panes
//! reload in place, a pane with the card modal open keeps the
//! modal and shows the conflict notice. A file that does not parse
//! opens as an error view and is never written.
//!
//! Dragging is Bezel's `ui::drag` like kanban: one domain whose
//! regions are columns (vertical) and whose handles are cards, with
//! the displacement feedback as the insertion indicator. Column
//! reorder is menu-driven (move left/right): a second, horizontal
//! domain for columns would nest inside the card domain's regions
//! and the two gestures fight. Card click-to-edit is a
//! press/release distance check so a drag never opens the modal on
//! release. Per-column rendering is capped (show-more) so a
//! 1000-card board paints a bounded number of cards.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, Axis, Context, Entity, Focusable as _, MouseButton, ScrollHandle, SharedString,
    Window, actions, div, prelude::*, px,
};
use theme::{Appearance, TextStyle, Theme};
use ui::drag::{self, Domain};
use ui::icons::glyph;
use ui::input::{FieldEvent, Shape, TextField};
use ui::scroll::{self, Axes};
use ui::stack;
use ui::tooltip::Tooltip;

use crate::app::NotesApp;
use crate::note_id::NoteId;
use crate::shell;
use crate::todo_format::{self, Priority, TodoBoard, TodoCard, TodoColumn};

actions!(mindvault_todo, [CommitTodoEdit, CancelTodoEdit]);

/// Key context for the board's inline fields (enter commits, esc
/// cancels) and the card modal (esc closes).
pub(crate) const TODO_CONTEXT: &str = "MindVaultTodo";

/// Column width: roomy enough for a markdown preview, narrow
/// enough that four columns fit a laptop pane.
/// Minimum column width; columns flex to fill the pane (full
/// width board) and only scroll sideways past this floor.
const COLUMN_MIN_W: f32 = 280.0;
/// Cards painted per column before "Show more" (virtualisation-
/// lite: the scroll region only ever holds this many card
/// elements, however large the board).
const CARD_CAP: usize = 50;

/// Card/column colour palette (Apple system hues). Stored as hex
/// in the file; the UI tints surfaces from the hue so both
/// appearances and glass stay readable.
pub(crate) const PALETTE: &[(&str, &str)] = &[
    ("Red", "#e5484d"),
    ("Orange", "#f76b15"),
    ("Amber", "#ffb224"),
    ("Green", "#30a46c"),
    ("Teal", "#12a594"),
    ("Blue", "#0090ff"),
    ("Indigo", "#6e56cf"),
    ("Pink", "#d6409f"),
    ("Grey", "#8b8d98"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sort {
    #[default]
    Manual,
    Priority,
    Due,
    Updated,
    Title,
}

impl Sort {
    fn label(self) -> &'static str {
        match self {
            Sort::Manual => "Manual order",
            Sort::Priority => "Priority",
            Sort::Due => "Due date",
            Sort::Updated => "Recently updated",
            Sort::Title => "Title",
        }
    }
    const ALL: [Sort; 5] = [
        Sort::Manual,
        Sort::Priority,
        Sort::Due,
        Sort::Updated,
        Sort::Title,
    ];
}

/// Which inline menu/panel is open. One at a time, kanban-style:
/// menus paint in flow (in the header row / column / card) rather
/// than as floating popovers, so they can never be clipped by the
/// board's scroll regions.
#[derive(Clone, Debug, PartialEq)]
enum Menu {
    None,
    Sort,
    Export,
    Column(String),
    Card(String),
    DeleteColumn(String),
}

/// Inline text edit (shared field entity, kanban pattern).
#[derive(Clone, Debug, PartialEq)]
enum Inline {
    NewColumn,
    RenameColumn(String),
    RenameBoard,
}

/// Create/edit card modal state. One shape for both: `card_id`
/// `None` creates in `column_id`.
pub(crate) struct CardModal {
    card_id: Option<String>,
    column_id: String,
    title: Entity<TextField>,
    description: Entity<TextField>,
    labels: Entity<TextField>,
    due_text: Entity<TextField>,
    due_picker: Entity<ui::date::Calendar>,
    hex: Entity<TextField>,
    color_picker: Entity<ui::color::ColorPicker>,
    color_open: bool,
    priority: Priority,
    color: Option<String>,
    preview: bool,
    /// Description opened in the big reading/editing modal.
    big_desc: bool,
    error: Option<String>,
    confirm_delete: bool,
    focus_title: Cell<bool>,
}

/// Snapshot of a card for the drag ghost: the domain's ghost
/// closure only receives the card id, so render keeps this map
/// current and the closure paints a full replica from it
/// (MD, 2026-12-24: dragging showed a little "Card" label
/// instead of the entire box).
#[derive(Clone)]
struct GhostCard {
    title: String,
    description: String,
    chips: Vec<String>,
    color: Option<String>,
    width: f32,
}

type GhostCards = Rc<RefCell<HashMap<String, GhostCard>>>;

/// The dragged card, whole: title, description lines, chips and
/// colour stripe at the card's own width, lifted (shadow) and
/// slightly translucent so the drop target reads under it.
fn ghost_card(theme: &Theme, snap: &GhostCard) -> gpui::Div {
    let accent = snap.color.as_deref().and_then(|hex| strong(theme, hex));
    let mut body = stack::column().gap(px(5.0)).child(
        div()
            .text_size(crate::ui_tokens::TEXT_SUBHEAD)
            .line_height(px(18.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text)
            .child(snap.title.clone()),
    );
    if !snap.description.is_empty() {
        body = body.child(
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(snap.description.clone()),
        );
    }
    if !snap.chips.is_empty() {
        let mut chips = stack::row().flex_wrap().gap(px(5.0));
        for chip in &snap.chips {
            chips = chips.child(pill(theme, chip.clone(), None));
        }
        body = body.child(chips);
    }
    div()
        .relative()
        .w(px(snap.width))
        .rounded(px(Theme::panel_radius()))
        .border_1()
        .border_color(theme.border)
        .bg(card_bg(theme))
        .px(px(12.0))
        .py(px(10.0))
        .shadow_lg()
        .opacity(0.92)
        .when_some(accent, |el, color| {
            el.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(10.0))
                    .bottom(px(10.0))
                    .w(px(3.0))
                    .rounded(px(999.0))
                    .bg(color),
            )
        })
        .child(body)
}

/// Plain first lines of a markdown description for the ghost.
fn ghost_description(source: &str) -> String {
    source
        .lines()
        .map(|line| {
            line.trim()
                .trim_start_matches(['#', '>', '-', '*', ' '])
                .replace("**", "")
                .replace('`', "")
        })
        .filter(|line| !line.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join("\n")
}

/// One open board. `board` is `None` exactly when `parse_error`
/// is set: the error view paints and nothing writes.
pub(crate) struct TodoPane {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    board: Option<TodoBoard>,
    parse_error: Option<String>,
    disk_hash: Option<u64>,
    domain: Domain<String, String>,
    filter: Entity<TextField>,
    field: Entity<TextField>,
    inline: Option<Inline>,
    focus_field: Cell<bool>,
    menu: Menu,
    sort: Sort,
    show_archived: bool,
    modal: Option<CardModal>,
    /// External-change / refused-write banner copy, when raised.
    conflict: Option<String>,
    board_scroll: ScrollHandle,
    /// Per-column scroll handles, created on first paint
    /// (render holds `&self`, hence the cell).
    column_scrolls: RefCell<HashMap<String, ScrollHandle>>,
    shown: HashMap<String, usize>,
    /// Card press position, for click-vs-drag discrimination.
    press: Cell<Option<(f32, f32)>>,
    /// Parsed description previews, keyed by card id + source hash
    /// so a repaint never re-parses markdown.
    md_cache: RefCell<HashMap<String, (u64, Rc<markdown::Doc>)>>,
    /// Drag-ghost snapshots by card id, refreshed on render.
    ghost_cards: GhostCards,
    /// Screenshot seed: paint this card's ghost + placeholder.
    shot_ghost: Option<String>,
}

impl TodoPane {
    fn new(path: PathBuf, cx: &mut Context<NotesApp>) -> Self {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Board.todo")
            .to_string();
        // Open validation: an empty/whitespace `.todo` (created
        // externally, renamed empty note) auto-initialises to
        // the basic board JSON on disk and renders; corrupt
        // non-empty content opens the error view and is never
        // overwritten (the `.bak` copy is the recovery path).
        let mut init_conflict = None;
        let (board, parse_error, disk_hash) = match std::fs::read(&path) {
            Ok(bytes) => {
                let title = todo_format::todo_title_for_path(&path);
                match TodoBoard::parse_or_init(&bytes, title) {
                    Ok((board, Some(init))) => {
                        let hash = crate::watcher::content_hash(&init);
                        match crate::save::atomic_write_bytes(&path, &init) {
                            Ok(()) => (Some(board), None, Some(hash)),
                            Err(error) => {
                                init_conflict = Some(format!(
                                    "This board file was empty and could not be initialised: {error}"
                                ));
                                (
                                    Some(board),
                                    None,
                                    Some(crate::watcher::content_hash(&bytes)),
                                )
                            }
                        }
                    }
                    Ok((board, None)) => (
                        Some(board),
                        None,
                        Some(crate::watcher::content_hash(&bytes)),
                    ),
                    Err(error) => (
                        None,
                        Some(error),
                        Some(crate::watcher::content_hash(&bytes)),
                    ),
                }
            }
            Err(error) => (
                None,
                Some(format!("Could not read the file: {error}")),
                None,
            ),
        };
        let filter = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Filter cards…")
                .with_label("Filter cards")
        });
        cx.subscribe(&filter, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        let ghost_cards: GhostCards = Rc::new(RefCell::new(HashMap::new()));
        Self {
            path,
            name,
            board,
            parse_error,
            disk_hash,
            domain: {
                let ghosts = ghost_cards.clone();
                Domain::with_ghost(move |id, _window, _cx| {
                    let snap = ghosts.borrow().get(id).cloned();
                    match snap {
                        Some(snap) => drag::ghost(
                            SharedString::from(format!("todo-ghost-{id}")),
                            move |theme, _, _| ghost_card(theme, &snap),
                        )
                        .into_any_element(),
                        None => drag::ghost_label(
                            SharedString::from(format!("todo-ghost-{id}")),
                            "Card",
                        )
                        .into_any_element(),
                    }
                    .into_any_element()
                })
            },
            filter,
            field: cx.new(|cx| {
                TextField::new(cx)
                    .with_placeholder("Name…")
                    .with_key_context(TODO_CONTEXT)
            }),
            inline: None,
            focus_field: Cell::new(false),
            menu: Menu::None,
            sort: Sort::Manual,
            show_archived: false,
            modal: None,
            conflict: init_conflict,
            board_scroll: ScrollHandle::new(),
            column_scrolls: RefCell::new(HashMap::new()),
            shown: HashMap::new(),
            press: Cell::new(None),
            md_cache: RefCell::new(HashMap::new()),
            ghost_cards,
            shot_ghost: None,
        }
    }

    pub(crate) fn title(&self) -> String {
        self.board
            .as_ref()
            .map(|board| board.title.clone())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| todo_format::todo_title_for_path(&self.path))
    }

    pub(crate) fn has_modal(&self) -> bool {
        self.modal.is_some()
    }

    fn column_scroll(&self, column_id: &str) -> ScrollHandle {
        self.column_scrolls
            .borrow_mut()
            .entry(column_id.to_string())
            .or_default()
            .clone()
    }
}

// ---------------------------------------------------------------------
// Colour helpers
// ---------------------------------------------------------------------

fn parse_hex(text: &str) -> Option<gpui::Hsla> {
    crate::chart::parse_color(text).map(|color| color.to_hsla())
}

/// The full-strength colour, lightness-clamped for dots/bars/pills
/// so a near-white custom hex still reads on a light board.
fn strong(theme: &Theme, hex: &str) -> Option<gpui::Hsla> {
    let color = parse_hex(hex)?;
    let l = match theme.appearance {
        Appearance::Dark => color.l.clamp(0.45, 0.72),
        Appearance::Light => color.l.clamp(0.32, 0.58),
    };
    Some(gpui::hsla(color.h, color.s.max(0.35), l, 1.0))
}

/// Priority tint, from theme state tokens only: urgent/high carry
/// a muted danger/warning tint, medium/low stay neutral like the
/// rest of the app chrome (no rainbow chips).
fn priority_tint(theme: &Theme, priority: Priority) -> Option<gpui::Hsla> {
    match priority {
        Priority::Urgent => Some(theme.danger),
        Priority::High => Some(theme.warning),
        Priority::Medium | Priority::Low | Priority::None => None,
    }
}

/// `2026-12-24` → `Thu 24 Dec` (falls back to the raw string).
fn due_label(due: &str) -> String {
    match chrono::NaiveDate::parse_from_str(due, "%Y-%m-%d") {
        Ok(date) => date.format("%a %-d %b").to_string(),
        Err(_) => due.to_string(),
    }
}

/// Relative "updated" copy from an RFC 3339 stamp.
fn relative(updated: &str) -> String {
    let Ok(stamp) = chrono::DateTime::parse_from_rfc3339(updated) else {
        return String::new();
    };
    let seconds = chrono::Local::now()
        .signed_duration_since(stamp)
        .num_seconds();
    match seconds {
        i64::MIN..=59 => "just now".to_string(),
        60..=3599 => format!("{}m ago", seconds / 60),
        3600..=86_399 => format!("{}h ago", seconds / 3600),
        86_400..=604_799 => format!("{}d ago", seconds / 86_400),
        _ => stamp.format("%-d %b %Y").to_string(),
    }
}

fn valid_due(text: &str) -> bool {
    text.len() == 10 && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
}

fn valid_hex(text: &str) -> bool {
    let Some(hex) = text.trim().strip_prefix('#') else {
        return false;
    };
    matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------
// Host wiring (NotesApp methods)
// ---------------------------------------------------------------------

impl NotesApp {
    pub(crate) fn todo_pane(&self) -> Option<&TodoPane> {
        self.todo_pane.as_ref()
    }

    /// The board path a synthetic tab stands for, if it is one.
    pub(crate) fn todo_tab_path(&self, id: NoteId) -> Option<PathBuf> {
        self.todo_tabs
            .iter()
            .find(|(tab, _)| *tab == id)
            .map(|(_, path)| path.clone())
    }

    pub(crate) fn is_todo_tab(&self, id: NoteId) -> bool {
        self.todo_tabs.iter().any(|(tab, _)| *tab == id)
    }

    /// Tab-strip title for a board tab: the open board's title
    /// when it is the loaded one, else the file stem.
    pub(crate) fn todo_tab_title(&self, id: NoteId) -> String {
        let Some(path) = self.todo_tab_path(id) else {
            return "Board".to_string();
        };
        if let Some(pane) = &self.todo_pane
            && pane.path == path
        {
            return pane.title();
        }
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Board")
            .to_string()
    }

    /// Palette / explorer "New todo board" in the vault root.
    pub(crate) fn create_todo_board(&mut self, cx: &mut Context<Self>) {
        self.create_todo_in(None, cx);
    }

    pub(crate) fn create_todo_in(&mut self, folder: Option<usize>, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to create a todo board", cx);
            return;
        };
        if !self.todo_leave_panes(cx) {
            return;
        }
        let dir = self.todo_folder_path(folder).unwrap_or(vault);
        let name = todo_format::new_todo_name(|candidate| dir.join(candidate).exists());
        let title = todo_format::todo_title_for_path(Path::new(&name));
        let board = TodoBoard::new(title);
        let path = dir.join(&name);
        let bytes = board.to_bytes();
        self.todo_record_own_write(&path, crate::watcher::content_hash(&bytes));
        if let Err(error) = crate::save::atomic_write_bytes(&path, &bytes) {
            self.show_notice(format!("Could not create {name}: {error}"), cx);
            return;
        }
        self.todo_register_attachment(&path);
        self.refresh_git_status(cx);
        self.open_todo_path(path, cx);
    }

    /// Palette "Open todo board": the first board in the vault
    /// (the explorer opens any specific one), creating one when
    /// the vault has none — the base/canvas command shape.
    pub(crate) fn open_todo_command(&mut self, cx: &mut Context<Self>) {
        if self.todo_pane.is_some() {
            cx.notify();
            return;
        }
        let mut boards: Vec<PathBuf> = self
            .attachments
            .iter()
            .filter(|a| a.kind == crate::attachments::Kind::Todo)
            .map(|a| a.path.clone())
            .collect();
        boards.sort();
        match boards.into_iter().next() {
            Some(path) => self.open_todo_path(path, cx),
            None => self.create_todo_board(cx),
        }
    }

    /// Open `path` as the board pane and focus its synthetic tab
    /// (minted on first open, reused after). A file that cannot
    /// parse still opens — as the error view, never overwritten.
    pub(crate) fn open_todo_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.todo_leave_panes(cx) {
            return;
        }
        let already = self
            .todo_pane
            .as_ref()
            .is_some_and(|pane| pane.path == path);
        if !already {
            self.todo_pane = Some(TodoPane::new(path.clone(), cx));
        }
        self.todo_clear_surfaces();
        let id = match self.todo_tabs.iter().find(|(_, held)| *held == path) {
            Some((id, _)) => *id,
            None => {
                let id = NoteId::next();
                self.todo_tabs.push((id, path.clone()));
                id
            }
        };
        self.todo_focus_tab(id, cx);
        // Recent-files (quick switcher) covers boards like notes.
        self.recent_files.retain(|held| held != &path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(50);
        self.persist_state(cx);
        cx.notify();
    }

    /// A board tab was clicked (strip / stacked spine): load that
    /// board if another is held, then focus the tab.
    pub(crate) fn open_todo_tab(&mut self, id: NoteId, cx: &mut Context<Self>) {
        let Some(path) = self.todo_tab_path(id) else {
            return;
        };
        self.open_todo_path(path, cx);
    }

    /// Close a board tab (pinned refuses, like any tab). Closing
    /// the loaded board drops its pane state; the file is already
    /// written through, so nothing is lost.
    pub(crate) fn close_todo_tab(&mut self, id: NoteId, cx: &mut Context<Self>) {
        if !self.todo_close_tab_strip(id, cx) {
            return;
        }
        if let Some(path) = self.todo_tab_path(id)
            && self
                .todo_pane
                .as_ref()
                .is_some_and(|pane| pane.path == path)
        {
            self.todo_pane = None;
        }
        self.todo_tabs.retain(|(tab, _)| *tab != id);
        self.persist_state(cx);
        cx.notify();
    }

    /// The board header's close button: close its tab.
    pub(crate) fn todo_close(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.todo_pane.as_ref().map(|pane| pane.path.clone()) else {
            return;
        };
        match self.todo_tabs.iter().find(|(_, held)| *held == path) {
            Some((id, _)) => {
                let id = *id;
                self.close_todo_tab(id, cx);
            }
            None => {
                self.todo_pane = None;
                cx.notify();
            }
        }
    }

    /// Write the held board through to its file. Refuses (with a
    /// conflict banner) when the file changed on disk since this
    /// pane's baseline, and never writes an unparseable board.
    /// Returns whether the bytes landed.
    fn todo_write(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pane) = &mut self.todo_pane else {
            return false;
        };
        let Some(board) = &pane.board else {
            return false;
        };
        let (path, name, bytes, baseline) = (
            pane.path.clone(),
            pane.name.clone(),
            board.to_bytes(),
            pane.disk_hash,
        );
        let current = crate::watcher::disk_hash(&path);
        if crate::watcher::save_decision(baseline, current, false)
            == crate::watcher::SaveDecision::RefuseChangedOnDisk
        {
            if let Some(pane) = &mut self.todo_pane {
                pane.conflict = Some(format!(
                    "“{name}” changed on disk — this edit was not saved. Reload to take the disk version."
                ));
            }
            cx.notify();
            return false;
        }
        let hash = crate::watcher::content_hash(&bytes);
        self.todo_record_own_write(&path, hash);
        match crate::save::atomic_write_bytes(&path, &bytes) {
            Ok(()) => {
                if let Some(pane) = &mut self.todo_pane
                    && pane.path == path
                {
                    pane.disk_hash = Some(hash);
                    pane.conflict = None;
                }
                self.refresh_git_status(cx);
                cx.notify();
                true
            }
            Err(error) => {
                self.show_notice(format!("Could not save '{name}': {error}"), cx);
                false
            }
        }
    }

    /// Reload the held board from disk (conflict banner / error
    /// view retry), keeping view state where it still applies.
    pub(crate) fn todo_reload(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.todo_pane.as_ref().map(|pane| pane.path.clone()) else {
            return;
        };
        let mut fresh = TodoPane::new(path, cx);
        if let Some(old) = self.todo_pane.take() {
            fresh.sort = old.sort;
            fresh.show_archived = old.show_archived;
            fresh.shown = old.shown;
            fresh.column_scrolls = old.column_scrolls;
            fresh.board_scroll = old.board_scroll;
        }
        self.todo_pane = Some(fresh);
        cx.notify();
    }

    /// External-change poll, hooked into the watcher tick (the
    /// watcher itself only tracks `.md`). Clean pane: reload in
    /// place. Modal open: keep editing, raise the conflict
    /// banner — the save path will refuse until reload.
    pub(crate) fn todo_check_external(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &self.todo_pane else {
            return;
        };
        let current = crate::watcher::disk_hash(&pane.path);
        if current == pane.disk_hash {
            return;
        }
        if pane.modal.is_some() || pane.conflict.is_some() {
            if let Some(pane) = &mut self.todo_pane
                && pane.conflict.is_none()
            {
                pane.conflict = Some(format!(
                    "“{}” changed on disk while you were editing — saving will be refused until you reload.",
                    pane.name
                ));
                cx.notify();
            }
            return;
        }
        self.todo_reload(cx);
    }

    fn todo_drop(&mut self, drop: &drag::Drop<String, String>, cx: &mut Context<Self>) {
        let now = todo_format::now_rfc3339();
        let moved = match &mut self.todo_pane {
            Some(pane) => match &mut pane.board {
                Some(board) => {
                    board.move_card(&drop.item, &drop.region, drop.before.as_deref(), &now)
                }
                None => false,
            },
            None => false,
        };
        if moved {
            self.todo_write(cx);
        }
    }

    // ---- inline edits -------------------------------------------------

    fn todo_begin_inline(&mut self, inline: Inline, text: &str, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.todo_pane else {
            return;
        };
        pane.inline = Some(inline);
        pane.menu = Menu::None;
        pane.focus_field.set(true);
        let field = pane.field.clone();
        let text = text.to_string();
        field.update(cx, |field, cx| {
            field.set_content(text, cx);
            let end = field.content().len();
            field.select(0..end, cx);
        });
        cx.notify();
    }

    pub(crate) fn todo_commit_inline(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.todo_pane else {
            return;
        };
        let Some(inline) = pane.inline.take() else {
            return;
        };
        let text = pane.field.read(cx).content().trim().to_string();
        if text.is_empty() {
            cx.notify();
            return;
        }
        let changed = match (&mut pane.board, &inline) {
            (Some(board), Inline::NewColumn) => {
                board.add_column(text);
                true
            }
            (Some(board), Inline::RenameColumn(id)) => board.rename_column(id, text),
            (Some(board), Inline::RenameBoard) => {
                board.title = text;
                true
            }
            (None, _) => false,
        };
        if changed {
            self.todo_write(cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn todo_cancel_inline(&mut self, cx: &mut Context<Self>) {
        // Esc in the big description returns to the card modal;
        // it does not throw the whole edit away.
        if let Some(pane) = &mut self.todo_pane
            && let Some(modal) = &mut pane.modal
            && modal.big_desc
        {
            modal.big_desc = false;
            cx.notify();
            return;
        }
        if let Some(pane) = &mut self.todo_pane {
            pane.inline = None;
            pane.menu = Menu::None;
            if pane.modal.is_some() {
                pane.modal = None;
            }
        }
        cx.notify();
    }

    // ---- card modal ---------------------------------------------------

    fn todo_open_modal(
        &mut self,
        card_id: Option<String>,
        column_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = &self.todo_pane else {
            return;
        };
        let Some(board) = &pane.board else {
            return;
        };
        let card = card_id.as_deref().and_then(|id| board.card(id)).cloned();
        let (title, description, labels, due, priority, color, column_id) = match &card {
            Some(card) => (
                card.title.clone(),
                card.description.clone(),
                card.labels.join(", "),
                card.due.clone().unwrap_or_default(),
                card.priority,
                card.color.clone(),
                card.column_id.clone(),
            ),
            None => (
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                Priority::None,
                None,
                column_id,
            ),
        };
        let title_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Card title")
                .with_label("Card title")
                .with_key_context(TODO_CONTEXT)
        });
        title_field.update(cx, |field, cx| field.set_content(title, cx));
        let description_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Description — markdown, checklists welcome…")
                .with_label("Card description")
                .with_shape(Shape::Rows(7))
        });
        description_field.update(cx, |field, cx| field.set_content(description, cx));
        let labels_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Labels, comma separated")
                .with_label("Card labels")
        });
        labels_field.update(cx, |field, cx| field.set_content(labels, cx));
        let due_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("YYYY-MM-DD")
                .with_label("Due date")
        });
        due_field.update(cx, |field, cx| field.set_content(due.clone(), cx));
        let hex_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("#rrggbb")
                .with_label("Custom card colour")
        });
        if let Some(color) = &color {
            let color = color.clone();
            hex_field.update(cx, |field, cx| field.set_content(color, cx));
        }
        let due_date = chrono::NaiveDate::parse_from_str(&due, "%Y-%m-%d").ok();
        let picker = crate::calendar_view::make_picker(due_date, "Pick a date…", cx);
        // Picking a day fills the text field (the field stays the
        // single source the save path validates).
        let due_for_picker = due_field.clone();
        cx.subscribe(&picker, move |this, _, event, cx| {
            if let ui::date::CalendarEvent::Selected(date) = event {
                let text = format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day());
                due_for_picker.update(cx, |field, cx| field.set_content(text, cx));
                if let Some(pane) = &mut this.todo_pane
                    && let Some(modal) = &mut pane.modal
                {
                    modal.error = None;
                }
                cx.notify();
            }
        })
        .detach();
        // Real Bezel ColorPicker beside the preset swatches;
        // dragging it writes modal colour + hex field live.
        let initial = color
            .as_deref()
            .and_then(parse_hex)
            .unwrap_or(gpui::hsla(0.6, 0.7, 0.55, 1.0));
        let color_picker = cx.new(|cx| ui::color::ColorPicker::new(initial, false, cx));
        let hex_for_picker = hex_field.clone();
        cx.subscribe(&color_picker, move |this, _, event, cx| {
            let ui::color::ColorPickerEvent::Changed(color) = event;
            let hex = crate::themes::to_hex(*color);
            hex_for_picker.update(cx, |field, cx| field.set_content(hex.clone(), cx));
            if let Some(pane) = &mut this.todo_pane
                && let Some(modal) = &mut pane.modal
            {
                modal.color = Some(hex);
            }
            cx.notify();
        })
        .detach();
        if let Some(pane) = &mut self.todo_pane {
            pane.menu = Menu::None;
            pane.modal = Some(CardModal {
                card_id,
                column_id,
                title: title_field,
                description: description_field,
                labels: labels_field,
                due_text: due_field,
                due_picker: picker,
                hex: hex_field,
                color_picker,
                color_open: false,
                priority,
                color,
                preview: false,
                big_desc: false,
                error: None,
                confirm_delete: false,
                focus_title: Cell::new(true),
            });
        }
        cx.notify();
    }

    fn todo_save_modal(&mut self, cx: &mut Context<Self>) {
        // External change while the modal was open: refuse before
        // touching the model, keep the modal up with the reason.
        self.todo_check_external(cx);
        let Some(pane) = &self.todo_pane else {
            return;
        };
        let Some(modal) = &pane.modal else {
            return;
        };
        let title = modal.title.read(cx).content().trim().to_string();
        let description = modal.description.read(cx).content().to_string();
        let labels: Vec<String> = modal
            .labels
            .read(cx)
            .content()
            .split(',')
            .map(|label| label.trim().trim_start_matches('#').to_string())
            .filter(|label| !label.is_empty())
            .collect();
        let due_raw = modal.due_text.read(cx).content().trim().to_string();
        let hex_raw = modal.hex.read(cx).content().trim().to_string();
        let fail = |this: &mut Self, message: &str, cx: &mut Context<Self>| {
            if let Some(pane) = &mut this.todo_pane
                && let Some(modal) = &mut pane.modal
            {
                modal.error = Some(message.to_string());
            }
            cx.notify();
        };
        if title.is_empty() {
            fail(self, "Give the card a title.", cx);
            return;
        }
        if !due_raw.is_empty() && !valid_due(&due_raw) {
            fail(self, "Due date must be a real date as YYYY-MM-DD.", cx);
            return;
        }
        if !hex_raw.is_empty() && !valid_hex(&hex_raw) {
            fail(self, "Custom colour must look like #rrggbb.", cx);
            return;
        }
        let due = (!due_raw.is_empty()).then_some(due_raw);
        let color = if hex_raw.is_empty() {
            modal.color.clone()
        } else {
            Some(hex_raw.to_ascii_lowercase())
        };
        let (card_id, column_id, priority) = (
            modal.card_id.clone(),
            modal.column_id.clone(),
            modal.priority,
        );
        let now = todo_format::now_rfc3339();
        let Some(pane) = &mut self.todo_pane else {
            return;
        };
        let Some(board) = &mut pane.board else {
            return;
        };
        let id = match &card_id {
            Some(id) => {
                // Column change goes through move_card so the
                // done/completed stamp stays consistent.
                if board
                    .card(id)
                    .is_some_and(|card| card.column_id != column_id)
                {
                    board.move_card(id, &column_id, None, &now);
                }
                Some(id.clone())
            }
            None => board.add_card(&column_id, title.clone(), &now),
        };
        let Some(id) = id else {
            fail(self, "That column no longer exists.", cx);
            return;
        };
        board.update_card(&id, &now, |card| {
            card.title = title;
            card.description = description;
            card.priority = priority;
            card.due = due;
            card.labels = labels;
            card.color = color;
        });
        if self.todo_write(cx)
            && let Some(pane) = &mut self.todo_pane
        {
            pane.modal = None;
            cx.notify();
        }
    }

    fn todo_delete_modal_card(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.todo_pane else {
            return;
        };
        let Some(modal) = &mut pane.modal else {
            return;
        };
        if !modal.confirm_delete {
            modal.confirm_delete = true;
            cx.notify();
            return;
        }
        let Some(id) = modal.card_id.clone() else {
            return;
        };
        if let Some(board) = &mut pane.board {
            board.delete_card(&id);
        }
        if self.todo_write(cx)
            && let Some(pane) = &mut self.todo_pane
        {
            pane.modal = None;
            cx.notify();
        }
    }

    // ---- exports ------------------------------------------------------

    /// Export beside the board (`Name.md` / `Name.json`,
    /// uniquified — never overwrites), then say where it landed.
    fn todo_export(&mut self, markdown: bool, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.todo_pane else {
            return;
        };
        pane.menu = Menu::None;
        let Some(board) = &pane.board else {
            return;
        };
        let stem = todo_format::todo_title_for_path(&pane.path);
        let (file_name, text) = if markdown {
            (format!("{stem}.md"), board.to_markdown())
        } else {
            (format!("{stem}.json"), board.to_json_pretty())
        };
        let dir = pane
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let path = crate::attachments::unique_path(&dir, &file_name);
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.todo_record_own_write(&path, hash);
        match crate::save::atomic_write(&path, &text) {
            Ok(()) => {
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("export")
                    .to_string();
                self.todo_register_attachment(&path);
                self.refresh_git_status(cx);
                self.show_notice(format!("Exported {name} beside the board"), cx);
            }
            Err(error) => self.show_notice(format!("Export failed: {error}"), cx),
        }
    }

    /// Error-view recovery: copy the raw bytes beside the board
    /// (`Name.todo.bak`, uniquified) so nothing is lost whatever
    /// the user does next. The original is never touched.
    fn todo_export_raw(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &self.todo_pane else {
            return;
        };
        let dir = pane
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let target = crate::attachments::unique_path(&dir, &format!("{}.bak", pane.name));
        match std::fs::copy(&pane.path, &target) {
            Ok(_) => {
                let name = target
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("backup")
                    .to_string();
                self.show_notice(format!("Raw copy saved as {name}"), cx);
            }
            Err(error) => self.show_notice(format!("Could not copy the file: {error}"), cx),
        }
    }
}

// ---------------------------------------------------------------------
// Rendering: shared pieces
// ---------------------------------------------------------------------

/// Column fill. Glass: the section-card wash over the pane's
/// `content_bg` — painting `sidebar_bg` here stacked a second
/// frost layer over the content layer and the board read opaque
/// beside the editor (MD, 2026-12-24). Non-glass keeps the
/// sidebar tone columns always had.
fn column_bg(theme: &Theme) -> gpui::Hsla {
    if theme.glass {
        theme.card_glass_bg()
    } else {
        theme.sidebar_bg()
    }
}

/// Card / inset-panel fill: the Settings grouped-card surface.
/// In glass `surface_card` is already a translucent plate
/// (alpha set by the glass curve), so cards stay readable over
/// the washed column without going opaque.
fn card_bg(theme: &Theme) -> gpui::Hsla {
    theme.surface_card
}

fn chip(theme: &Theme, id: SharedString, label: String, active: bool) -> gpui::Stateful<gpui::Div> {
    let hover = theme.element_hover;
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(Theme::control_radius()))
        .border_1()
        .border_color(if active {
            theme.border_strong
        } else {
            theme.border_faint
        })
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .cursor_pointer()
        .flex_none()
        .bg(if active {
            theme.element_active
        } else {
            // Glass wash on the board/modal, Settings-card
            // surface otherwise (surface_raised read as grey
            // slabs on the board).
            if theme.glass {
                theme.card_glass_bg()
            } else {
                theme.surface_card
            }
        })
        .text_color(if active { theme.text } else { theme.text_muted })
        .hover(move |style| style.bg(hover))
        .child(label)
}

/// Card-modal action buttons, theme primary/secondary/
/// destructive (MD, 2026-12-24: the old chips all read the
/// same grey). Primary = accent plate + on_accent label,
/// hover accent; secondary = card surface, hover element;
/// destructive = danger text on wash, solid danger plate
/// once confirming.
#[derive(Clone, Copy, PartialEq)]
enum ModalButton {
    Primary,
    Secondary,
    Destructive,
    DestructiveConfirm,
}

fn modal_button(
    theme: &Theme,
    id: SharedString,
    label: String,
    kind: ModalButton,
) -> gpui::Stateful<gpui::Div> {
    let (bg, fg, border, hover) = match kind {
        ModalButton::Primary => (
            theme.accent_strong,
            theme.on_accent,
            theme.accent_strong,
            theme.accent,
        ),
        ModalButton::Secondary => (
            card_bg(theme),
            theme.text,
            theme.border_faint,
            theme.element_hover,
        ),
        ModalButton::Destructive => (
            if theme.glass {
                theme.card_glass_bg()
            } else {
                theme.surface_card
            },
            theme.danger,
            theme.border_faint,
            theme.element_hover,
        ),
        ModalButton::DestructiveConfirm => {
            (theme.danger, theme.on_accent, theme.danger, theme.danger)
        }
    };
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .px(px(14.0))
        .py(px(7.0))
        .rounded(px(Theme::control_radius()))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .flex_none()
        .hover(move |style| style.bg(hover))
        .child(label)
}

fn menu_row(
    theme: &Theme,
    id: SharedString,
    label: String,
    danger: bool,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.element_hover;
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .w_full()
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(Theme::control_radius()))
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .cursor_pointer()
        .text_color(if danger { theme.danger } else { theme.text })
        .hover(move |style| style.bg(hover))
        .child(label)
}

fn menu_panel(theme: &Theme) -> gpui::Div {
    stack::column()
        .gap(px(2.0))
        .rounded(px(Theme::panel_radius()))
        .border_1()
        .border_color(theme.border_faint)
        .bg(theme.surface_overlay)
        .p(px(6.0))
}

/// Card chip: monochrome theme wash by default (tags, future due
/// dates, archived); a state tint only where the state matters
/// (urgent/high priority, overdue/today/done due).
fn pill(theme: &Theme, label: String, tint: Option<gpui::Hsla>) -> AnyElement {
    let (bg, border, text) = match tint {
        Some(color) => (
            color.opacity(match theme.appearance {
                Appearance::Dark => 0.12,
                Appearance::Light => 0.10,
            }),
            color.opacity(0.28),
            color,
        ),
        None => (theme.element_hover, theme.border_faint, theme.text_muted),
    };
    div()
        .flex_none()
        .px(px(7.0))
        .py(px(1.0))
        .rounded(px(Theme::control_radius()))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_size(crate::ui_tokens::TEXT_CAPTION_PLUS)
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(text)
        .child(label)
        .into_any_element()
}

fn swatch(
    theme: &Theme,
    id: SharedString,
    hex: Option<&str>,
    selected: bool,
    label: &str,
) -> gpui::Stateful<gpui::Div> {
    let fill = hex
        .and_then(|hex| strong(theme, hex))
        .unwrap_or(theme.surface_raised);
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.to_string())
        .flex_none()
        .size(px(22.0))
        .rounded(px(999.0))
        .border_2()
        .border_color(if selected {
            theme.accent
        } else {
            theme.border_faint
        })
        .bg(fill)
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .text_size(crate::ui_tokens::TEXT_CAPTION)
        .text_color(theme.text_muted)
        .child(if hex.is_none() { "∅" } else { "" })
        .tooltip({
            let label = label.to_string();
            move |window, cx| Tooltip::text(label.clone(), window, cx)
        })
}

/// Truncated markdown preview for a card: first lines only, parsed
/// once per (card, source) and cached in the pane. Fences/toggles
/// are off — reading-view rules — so painting inside the app's
/// render can never re-enter the app entity through a callback.
fn description_preview(
    pane: &TodoPane,
    theme: &Theme,
    card: &TodoCard,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> Option<AnyElement> {
    let source = card.description.trim();
    if source.is_empty() {
        return None;
    }
    let mut lines: Vec<&str> = source.lines().take(6).collect();
    let truncated = source.lines().count() > 6 || source.len() > 420;
    let mut text = lines.join("\n");
    if text.len() > 420 {
        text.truncate(420);
        while !text.is_char_boundary(text.len()) {
            text.pop();
        }
    }
    lines.clear();
    let hash = crate::watcher::content_hash(text.as_bytes());
    let doc = {
        let mut cache = pane.md_cache.borrow_mut();
        if cache.len() > 512 {
            cache.clear();
        }
        match cache.get(&card.id) {
            Some((held, doc)) if *held == hash => doc.clone(),
            _ => {
                let doc = Rc::new(markdown::parse(&text));
                cache.insert(card.id.clone(), (hash, doc.clone()));
                doc
            }
        }
    };
    let base = pane.path.parent().map(Path::to_path_buf);
    let body = markdown::render_with(
        &doc,
        markdown::Editing {
            caption: markdown::Caption::Hidden,
            copy: markdown::CopyButton::Hidden,
            toggle: None,
            table_controls: false,
            fence: None,
            base: base.as_deref(),
            typography: Some(markdown::Typography::default().scaled(0.92)),
            text_color: Some(theme.text_muted),
            ..markdown::Editing::default()
        },
        window,
        cx,
    );
    Some(
        stack::column()
            .gap(px(2.0))
            .child(body)
            .when(truncated, |col| {
                col.child(
                    div()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_faint)
                        .child("…"),
                )
            })
            .into_any_element(),
    )
}

// ---------------------------------------------------------------------
// Rendering: board
// ---------------------------------------------------------------------

pub(crate) fn render(
    app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(pane) = &app.todo_pane else {
        return div().into_any_element();
    };
    if pane.focus_field.replace(false) {
        let handle = pane.field.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }
    let painter = app.painter();
    let title = pane.title();
    let breadcrumb = app
        .vault_path
        .as_deref()
        .and_then(|vault| pane.path.strip_prefix(vault).ok())
        .map(|rel| rel.display().to_string())
        .unwrap_or_else(|| pane.name.clone());

    // ---- header ----
    let archived_count = pane
        .board
        .as_ref()
        .map(|board| board.cards.iter().filter(|card| card.archived).count())
        .unwrap_or(0);
    let mut header = stack::row()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .px(px(16.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            ui::icons::icon(glyph::ListTodo)
                .size(crate::ui_tokens::icon_16())
                .text_color(theme.text_muted),
        );
    if pane.inline == Some(Inline::RenameBoard) {
        header = header.child(div().w(px(260.0)).flex_none().child(pane.field.clone()));
    } else {
        header = header.child(
            stack::column()
                .gap(px(0.0))
                .child(
                    div()
                        .id("todo-board-title")
                        .text_size(crate::ui_tokens::TEXT_TITLE_SM)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .cursor_pointer()
                        .tooltip(|window, cx| Tooltip::text("Rename board", window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let title = this
                                .todo_pane
                                .as_ref()
                                .map(|pane| pane.title())
                                .unwrap_or_default();
                            this.todo_begin_inline(Inline::RenameBoard, &title, cx);
                        }))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_faint)
                        .child(breadcrumb),
                ),
        );
    }
    header = header
        .child(shell::spacer())
        .child(div().w(px(200.0)).flex_none().child(pane.filter.clone()))
        .child(
            chip(
                theme,
                "todo-sort".into(),
                format!("Sort: {}", pane.sort.label()),
                pane.menu == Menu::Sort,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(pane) = &mut this.todo_pane {
                    pane.menu = if pane.menu == Menu::Sort {
                        Menu::None
                    } else {
                        Menu::Sort
                    };
                }
                cx.notify();
            })),
        )
        .child(
            chip(
                theme,
                "todo-archived".into(),
                format!("Archived ({archived_count})"),
                pane.show_archived,
            )
            .tooltip(|window, cx| Tooltip::text("Show archived cards in their columns", window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(pane) = &mut this.todo_pane {
                    pane.show_archived = !pane.show_archived;
                }
                cx.notify();
            })),
        )
        .child(
            chip(
                theme,
                "todo-export".into(),
                "Export".to_string(),
                pane.menu == Menu::Export,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(pane) = &mut this.todo_pane {
                    pane.menu = if pane.menu == Menu::Export {
                        Menu::None
                    } else {
                        Menu::Export
                    };
                }
                cx.notify();
            })),
        )
        .child(
            chip(
                theme,
                "todo-add-column".into(),
                "+ Column".to_string(),
                false,
            )
            .on_click(
                cx.listener(|this, _, _, cx| this.todo_begin_inline(Inline::NewColumn, "", cx)),
            ),
        )
        .child(
            shell::icon(theme, painter, "todo-close", glyph::X, false)
                .id("todo-close")
                .tooltip(|window, cx| Tooltip::text("Close board", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.todo_close(cx))),
        );

    let mut page = shell::page(theme)
        .key_context(TODO_CONTEXT)
        .on_action(cx.listener(|this, _: &CommitTodoEdit, _, cx| this.todo_commit_inline(cx)))
        .on_action(cx.listener(|this, _: &CancelTodoEdit, _, cx| this.todo_cancel_inline(cx)))
        .child(header);

    // Header menus paint as a strip under the header (in flow, so
    // nothing floats over the columns).
    match &pane.menu {
        Menu::Sort => {
            let mut strip = stack::row()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .px(px(16.0))
                .py(px(8.0))
                .border_b_1()
                .border_color(theme.border_faint)
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text_muted,
                    "Sort cards by (view only — manual order is kept):",
                ));
            for sort in Sort::ALL {
                strip = strip.child(
                    chip(
                        theme,
                        SharedString::from(format!("todo-sort-{}", sort.label())),
                        sort.label().to_string(),
                        pane.sort == sort,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(pane) = &mut this.todo_pane {
                            pane.sort = sort;
                            pane.menu = Menu::None;
                        }
                        cx.notify();
                    })),
                );
            }
            page = page.child(strip);
        }
        Menu::Export => {
            page = page.child(
                stack::row()
                    .flex_none()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(16.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.border_faint)
                    .child(shell::text(
                        TextStyle::Callout,
                        theme.text_muted,
                        "Export beside the board:",
                    ))
                    .child(
                        chip(
                            theme,
                            "todo-export-md".into(),
                            "Markdown (.md)".into(),
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.todo_export(true, cx))),
                    )
                    .child(
                        chip(
                            theme,
                            "todo-export-json".into(),
                            "JSON (.json)".into(),
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.todo_export(false, cx))),
                    ),
            );
        }
        Menu::None | Menu::Column(_) | Menu::Card(_) | Menu::DeleteColumn(_) => {}
    }

    if let Some(conflict) = &pane.conflict {
        page = page.child(
            stack::row()
                .flex_none()
                .items_center()
                .gap(px(10.0))
                .px(px(16.0))
                .py(px(8.0))
                .bg(theme.warning.opacity(0.14))
                .border_b_1()
                .border_color(theme.warning.opacity(0.4))
                .child(
                    ui::icons::icon(glyph::TriangleAlert)
                        .size(crate::ui_tokens::icon_14())
                        .text_color(theme.warning),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text)
                        .child(conflict.clone()),
                )
                .child(
                    chip(theme, "todo-reload".into(), "Reload from disk".into(), true)
                        .on_click(cx.listener(|this, _, _, cx| this.todo_reload(cx))),
                ),
        );
    }

    // ---- error view ----
    if let Some(error) = &pane.parse_error {
        let body = stack::column()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .p(px(32.0))
            .child(
                ui::icons::icon(glyph::TriangleAlert)
                    .size(px(28.0))
                    .text_color(theme.danger),
            )
            .child(shell::text(
                TextStyle::Title3,
                theme.text,
                format!("{} could not be read as a todo board", pane.name),
            ))
            .child(
                div()
                    .max_w(px(560.0))
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .child(error.clone()),
            )
            .child(shell::text(
                TextStyle::Callout,
                theme.text_faint,
                "MindVault will not overwrite a file it cannot parse. Fix it in another editor, or take a raw copy first.",
            ))
            .child(
                stack::row()
                    .gap(px(8.0))
                    .child(
                        chip(theme, "todo-raw-copy".into(), "Save raw copy (.bak)".into(), false)
                            .on_click(cx.listener(|this, _, _, cx| this.todo_export_raw(cx))),
                    )
                    .child(
                        chip(theme, "todo-open-raw".into(), "Open raw in default app".into(), false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(pane) = &this.todo_pane {
                                    let path = pane.path.clone();
                                    this.open_path_in_default_app(&path, cx);
                                }
                            })),
                    )
                    .child(
                        chip(theme, "todo-error-reload".into(), "Retry".into(), true)
                            .on_click(cx.listener(|this, _, _, cx| this.todo_reload(cx))),
                    ),
            );
        return page.child(body).into_any_element();
    }

    let Some(board) = &pane.board else {
        return page.into_any_element();
    };

    // ---- empty board ----
    if board.columns.is_empty() {
        let first_column = pane.inline == Some(Inline::NewColumn);
        let mut body = stack::column()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .p(px(32.0))
            .child(
                ui::icons::icon(glyph::ListTodo)
                    .size(px(36.0))
                    .text_color(theme.text_faint),
            )
            .child(shell::text(TextStyle::Title3, theme.text, "A blank board"))
            .child(shell::text(
                TextStyle::Callout,
                theme.text_muted,
                "Add a column to start — Todo, In Progress and Finished are the usual three.",
            ));
        if first_column {
            body = body.child(
                stack::row()
                    .gap(px(8.0))
                    .items_center()
                    .child(div().w(px(240.0)).child(pane.field.clone()))
                    .child(
                        chip(
                            theme,
                            "todo-empty-add-col".into(),
                            "Add column".into(),
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.todo_commit_inline(cx))),
                    ),
            );
        } else {
            body = body.child(
                chip(theme, "todo-empty-add".into(), "+ Add column".into(), true).on_click(
                    cx.listener(|this, _, _, cx| this.todo_begin_inline(Inline::NewColumn, "", cx)),
                ),
            );
        }
        return page.child(body).into_any_element();
    }

    // ---- columns ----
    // Compact windows: narrower column floor so all three
    // default columns fit side by side at 800px instead of the
    // third clipping off-screen (horizontal scroll still covers
    // extra columns).
    let column_min_w = if f32::from(window.viewport_size().width) < 1100.0 {
        232.0
    } else {
        COLUMN_MIN_W
    };
    let filter = pane.filter.read(cx).content().trim().to_ascii_lowercase();
    let mut row = stack::row()
        .items_start()
        .gap(px(14.0))
        .p(px(14.0))
        .w_full()
        .min_w_full()
        .h_full();
    for column in &board.columns {
        row = row.child(render_column(
            app, theme, pane, board, column, &filter, window, cx,
        ));
    }
    if pane.inline == Some(Inline::NewColumn) {
        row = row.child(
            stack::column()
                .flex_1()
                .min_w(px(column_min_w))
                .gap(px(8.0))
                .rounded(px(Theme::panel_radius()))
                .border_1()
                .border_color(theme.border_faint)
                .bg(column_bg(theme))
                .p(px(12.0))
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text_muted,
                    "New column",
                ))
                .child(pane.field.clone())
                .child(
                    stack::row()
                        .gap(px(6.0))
                        .child(
                            chip(theme, "todo-new-col-save".into(), "Add column".into(), true)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.todo_commit_inline(cx)),
                                ),
                        )
                        .child(
                            chip(theme, "todo-new-col-cancel".into(), "Cancel".into(), false)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.todo_cancel_inline(cx)),
                                ),
                        ),
                ),
        );
    }
    let body = scroll::pane("todo-board-scroll", Axes::Horizontal)
        .flex_1()
        .min_h_0()
        .track_scroll(&pane.board_scroll)
        .child(row);
    let mut page = page.relative().child(body);
    // Screenshot seed only: the drag ghost mid-flight over the
    // board, source card faded as placeholder (real drags paint
    // the same replica through the domain ghost closure).
    if let Some(id) = &pane.shot_ghost
        && let Some(snap) = pane.ghost_cards.borrow().get(id).cloned()
    {
        page = page.child(
            div()
                .absolute()
                .left(px(420.0))
                .top(px(240.0))
                .child(ghost_card(theme, &snap)),
        );
    }
    page.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_column(
    app: &NotesApp,
    theme: &Theme,
    pane: &TodoPane,
    board: &TodoBoard,
    column: &TodoColumn,
    filter: &str,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let painter = app.painter();
    let all = board.cards_in(&column.id);
    let visible: Vec<&TodoCard> = all
        .iter()
        .copied()
        .filter(|card| pane.show_archived || !card.archived)
        .filter(|card| {
            filter.is_empty()
                || card.title.to_ascii_lowercase().contains(filter)
                || card.description.to_ascii_lowercase().contains(filter)
                || card
                    .labels
                    .iter()
                    .any(|label| label.to_ascii_lowercase().contains(filter))
                || card.priority.label().to_ascii_lowercase().contains(filter)
        })
        .collect();
    let mut sorted = visible.clone();
    match pane.sort {
        Sort::Manual => {}
        Sort::Priority => sorted.sort_by_key(|card| std::cmp::Reverse(card.priority)),
        Sort::Due => sorted.sort_by(|a, b| match (&a.due, &b.due) {
            (Some(x), Some(y)) => x.cmp(y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }),
        Sort::Updated => sorted.sort_by(|a, b| b.updated.cmp(&a.updated)),
        Sort::Title => sorted.sort_by(|a, b| {
            a.title
                .to_ascii_lowercase()
                .cmp(&b.title.to_ascii_lowercase())
        }),
    }
    let active_count = all.iter().filter(|card| !card.archived).count();
    let dot = column
        .color
        .as_deref()
        .and_then(|hex| strong(theme, hex))
        .unwrap_or(theme.text_faint);

    // Collapsed: a narrow rail with dot, count and expand.
    if column.collapsed {
        let id = column.id.clone();
        return stack::column()
            .w(px(52.0))
            .flex_none()
            .h_full()
            .min_h_0()
            .items_center()
            .gap(px(10.0))
            .py(px(12.0))
            .rounded(px(Theme::panel_radius()))
            .border_1()
            .border_color(theme.border_faint)
            .bg(column_bg(theme))
            .child(div().size(px(10.0)).rounded(px(999.0)).bg(dot))
            .child(
                shell::icon(
                    theme,
                    painter,
                    SharedString::from(format!("todo-col-expand-{}", column.id)),
                    glyph::ChevronRight,
                    false,
                )
                .tooltip(|window, cx| Tooltip::text("Expand column", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(board) = &mut pane.board
                        && let Some(column) = board.column_mut(&id)
                    {
                        column.collapsed = false;
                    }
                    this.todo_write(cx);
                })),
            )
            .child(
                div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child(format!("{active_count}")),
            )
            .child(
                div()
                    .w(px(40.0))
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_muted)
                    .child(column.title.clone()),
            )
            .into_any_element();
    }

    let column_id = column.id.clone();
    let mut head = stack::row()
        .flex_none()
        .items_center()
        .gap(px(7.0))
        .px(px(2.0))
        .child(div().flex_none().size(px(8.0)).rounded(px(999.0)).bg(dot));
    if pane.inline == Some(Inline::RenameColumn(column.id.clone())) {
        head = head.child(div().flex_1().min_w_0().child(pane.field.clone()));
    } else {
        let id = column.id.clone();
        let title = column.title.clone();
        head = head.child(
            div()
                .id(SharedString::from(format!("todo-col-title-{}", column.id)))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .cursor_pointer()
                .tooltip(|window, cx| Tooltip::text("Rename column", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.todo_begin_inline(Inline::RenameColumn(id.clone()), &title, cx)
                }))
                .child(column.title.clone()),
        );
        head = head.child(
            div()
                .flex_none()
                .px(px(7.0))
                .py(px(1.0))
                .rounded(px(Theme::control_radius()))
                .bg(theme.element_hover)
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .child(match column.wip_limit {
                    Some(limit) => format!("{active_count}/{limit}"),
                    None => format!("{active_count}"),
                }),
        );
        if column.wip_limit.is_some_and(|limit| active_count > limit) {
            head = head.child(pill(theme, "Over WIP".into(), Some(theme.danger)));
        }
        if column.done {
            head = head.child(
                ui::icons::icon(glyph::Check)
                    .size(crate::ui_tokens::icon_14())
                    .text_color(theme.success),
            );
        }
        let add_id = column.id.clone();
        head = head
            .child(
                shell::icon(
                    theme,
                    painter,
                    SharedString::from(format!("todo-col-add-{}", column.id)),
                    glyph::Plus,
                    false,
                )
                .tooltip(|window, cx| Tooltip::text("Add card", window, cx))
                .on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.todo_open_modal(None, add_id.clone(), cx)
                    }),
                ),
            )
            .child(
                shell::icon(
                    theme,
                    painter,
                    SharedString::from(format!("todo-col-menu-{}", column.id)),
                    glyph::Ellipsis,
                    pane.menu == Menu::Column(column.id.clone()),
                )
                .tooltip(|window, cx| Tooltip::text("Column actions", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane {
                        pane.menu = if pane.menu == Menu::Column(column_id.clone()) {
                            Menu::None
                        } else {
                            Menu::Column(column_id.clone())
                        };
                    }
                    cx.notify();
                })),
            );
    }

    let column_min_w = if f32::from(window.viewport_size().width) < 1100.0 {
        232.0
    } else {
        COLUMN_MIN_W
    };
    let mut col = stack::column()
        .flex_1()
        .min_w(px(column_min_w))
        .h_full()
        .min_h_0()
        .rounded(px(Theme::panel_radius()))
        .border_1()
        .border_color(theme.border_faint)
        .bg(column_bg(theme))
        .p(px(8.0))
        .gap(px(8.0))
        .child(head);

    if pane.menu == Menu::Column(column.id.clone()) {
        col = col.child(column_menu(theme, pane, board, column, cx));
    }
    if pane.menu == Menu::DeleteColumn(column.id.clone()) {
        col = col.child(delete_column_prompt(theme, board, column, active_count, cx));
    }

    let cap = pane.shown.get(&column.id).copied().unwrap_or(CARD_CAP);
    let mut cards = stack::column().gap(px(8.0)).w_full().min_h(px(56.0));
    for card in sorted.iter().take(cap) {
        cards = cards.child(render_card(
            app, theme, pane, board, column, card, window, cx,
        ));
    }
    if sorted.is_empty() {
        cards = cards.child(
            div()
                .px(px(6.0))
                .py(px(14.0))
                .rounded(px(Theme::panel_radius()))
                .border_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child(if filter.is_empty() {
                    "No cards — drop one here, or add the first."
                } else {
                    "No cards match the filter."
                }),
        );
    }
    if sorted.len() > cap {
        let id = column.id.clone();
        let remaining = sorted.len() - cap;
        cards = cards.child(
            chip(
                theme,
                SharedString::from(format!("todo-show-more-{}", column.id)),
                format!("Show more ({remaining} hidden)"),
                false,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(pane) = &mut this.todo_pane {
                    let shown = pane.shown.entry(id.clone()).or_insert(CARD_CAP);
                    *shown += CARD_CAP;
                }
                cx.notify();
            })),
        );
    }

    let scroll_handle = pane.column_scroll(&column.id);
    let handle = cx.entity().downgrade();
    let region = pane
        .domain
        .region(
            SharedString::from(format!("todo-col-{}", column.id)),
            column.id.clone(),
            Axis::Vertical,
            div()
                .id(SharedString::from(format!("todo-col-scroll-{}", column.id)))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&scroll_handle)
                .child(cards),
        )
        .track_scroll(scroll_handle)
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .on_drop(move |drop: &drag::Drop<String, String>, _window, cx| {
            let drop = drop.clone();
            handle.update(cx, |this, cx| this.todo_drop(&drop, cx)).ok();
        });
    col = col.child(region);

    let add_id = column.id.clone();
    col = col.child(
        div()
            .id(SharedString::from(format!("todo-add-card-{}", column.id)))
            .role(gpui::Role::Button)
            .aria_label(format!("Add card to {}", column.title))
            .w_full()
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(Theme::control_radius()))
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .text_color(theme.text_muted)
            .cursor_pointer()
            .hover(|style| style.bg(theme.element_hover))
            .on_click(
                cx.listener(move |this, _, _, cx| this.todo_open_modal(None, add_id.clone(), cx)),
            )
            .child("+  Add card"),
    );
    col.into_any_element()
}

fn column_menu(
    theme: &Theme,
    pane: &TodoPane,
    board: &TodoBoard,
    column: &TodoColumn,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let id = column.id.clone();
    let index = board
        .columns
        .iter()
        .position(|held| held.id == column.id)
        .unwrap_or(0);
    let title = column.title.clone();
    let mut menu = menu_panel(theme);
    menu = menu
        .child(
            menu_row(
                theme,
                SharedString::from(format!("todo-col-rename-{}", column.id)),
                "Rename column".into(),
                false,
            )
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    this.todo_begin_inline(Inline::RenameColumn(id.clone()), &title, cx)
                }
            })),
        )
        .child(
            menu_row(
                theme,
                SharedString::from(format!("todo-col-left-{}", column.id)),
                "Move column left".into(),
                false,
            )
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    if index > 0
                        && let Some(pane) = &mut this.todo_pane
                        && let Some(board) = &mut pane.board
                    {
                        board.move_column(&id, index - 1);
                        pane.menu = Menu::None;
                        this.todo_write(cx);
                    }
                }
            })),
        )
        .child(
            menu_row(
                theme,
                SharedString::from(format!("todo-col-right-{}", column.id)),
                "Move column right".into(),
                false,
            )
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(board) = &mut pane.board
                    {
                        board.move_column(&id, index + 1);
                        pane.menu = Menu::None;
                        this.todo_write(cx);
                    }
                }
            })),
        )
        .child(
            menu_row(
                theme,
                SharedString::from(format!("todo-col-collapse-{}", column.id)),
                "Collapse column".into(),
                false,
            )
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(board) = &mut pane.board
                        && let Some(column) = board.column_mut(&id)
                    {
                        column.collapsed = true;
                        pane.menu = Menu::None;
                    }
                    this.todo_write(cx);
                }
            })),
        )
        .child(
            menu_row(
                theme,
                SharedString::from(format!("todo-col-done-{}", column.id)),
                if column.done {
                    "✓ Done column (cards stamp completed)".into()
                } else {
                    "Mark as done column".into()
                },
                false,
            )
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(board) = &mut pane.board
                        && let Some(column) = board.column_mut(&id)
                    {
                        column.done = !column.done;
                    }
                    this.todo_write(cx);
                }
            })),
        );

    // WIP limit stepper.
    let wip = column.wip_limit;
    menu = menu.child(
        stack::row()
            .items_center()
            .gap(px(6.0))
            .px(px(8.0))
            .py(px(4.0))
            .child(
                div()
                    .flex_1()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text)
                    .child(match wip {
                        Some(limit) => format!("WIP limit: {limit}"),
                        None => "WIP limit: none".to_string(),
                    }),
            )
            .child(
                chip(
                    theme,
                    SharedString::from(format!("todo-col-wip-minus-{}", column.id)),
                    "−".into(),
                    false,
                )
                .on_click(cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| {
                        if let Some(pane) = &mut this.todo_pane
                            && let Some(board) = &mut pane.board
                            && let Some(column) = board.column_mut(&id)
                        {
                            column.wip_limit = match column.wip_limit {
                                Some(limit) if limit > 1 => Some(limit - 1),
                                _ => None,
                            };
                        }
                        this.todo_write(cx);
                    }
                })),
            )
            .child(
                chip(
                    theme,
                    SharedString::from(format!("todo-col-wip-plus-{}", column.id)),
                    "+".into(),
                    false,
                )
                .on_click(cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| {
                        if let Some(pane) = &mut this.todo_pane
                            && let Some(board) = &mut pane.board
                            && let Some(column) = board.column_mut(&id)
                        {
                            column.wip_limit = Some(column.wip_limit.unwrap_or(0) + 1);
                        }
                        this.todo_write(cx);
                    }
                })),
            ),
    );

    // Colour swatches.
    let mut swatches = stack::row()
        .flex_wrap()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(4.0));
    swatches = swatches.child(
        swatch(
            theme,
            SharedString::from(format!("todo-col-color-none-{}", column.id)),
            None,
            column.color.is_none(),
            "No colour",
        )
        .on_click(cx.listener({
            let id = id.clone();
            move |this, _, _, cx| {
                if let Some(pane) = &mut this.todo_pane
                    && let Some(board) = &mut pane.board
                    && let Some(column) = board.column_mut(&id)
                {
                    column.color = None;
                }
                this.todo_write(cx);
            }
        })),
    );
    for (name, hex) in PALETTE {
        let selected = column.color.as_deref() == Some(*hex);
        swatches = swatches.child(
            swatch(
                theme,
                SharedString::from(format!("todo-col-color-{name}-{}", column.id)),
                Some(hex),
                selected,
                name,
            )
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(board) = &mut pane.board
                        && let Some(column) = board.column_mut(&id)
                    {
                        column.color = Some((*hex).to_string());
                    }
                    this.todo_write(cx);
                }
            })),
        );
    }
    let _ = pane;
    menu.child(swatches)
        .child(
            menu_row(
                theme,
                SharedString::from(format!("todo-col-delete-{}", column.id)),
                "Delete column…".into(),
                true,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(pane) = &mut this.todo_pane {
                    pane.menu = Menu::DeleteColumn(id.clone());
                }
                cx.notify();
            })),
        )
        .into_any_element()
}

fn delete_column_prompt(
    theme: &Theme,
    board: &TodoBoard,
    column: &TodoColumn,
    active_count: usize,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let id = column.id.clone();
    let mut panel = menu_panel(theme).child(
        div()
            .px(px(8.0))
            .py(px(4.0))
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .text_color(theme.text)
            .child(format!(
                "Delete “{}”{}?",
                column.title,
                if active_count > 0 {
                    format!(" — it holds {active_count} cards")
                } else {
                    String::new()
                }
            )),
    );
    for target in board.columns.iter().filter(|held| held.id != column.id) {
        let target_id = target.id.clone();
        panel = panel.child(
            menu_row(
                theme,
                SharedString::from(format!("todo-col-del-move-{}-{}", column.id, target.id)),
                format!("Move cards to “{}” and delete", target.title),
                false,
            )
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(board) = &mut pane.board
                    {
                        board.delete_column(&id, Some(&target_id));
                        pane.menu = Menu::None;
                    }
                    this.todo_write(cx);
                }
            })),
        );
    }
    panel
        .child(
            menu_row(
                theme,
                SharedString::from(format!("todo-col-del-cards-{}", column.id)),
                "Delete column and its cards".into(),
                true,
            )
            .on_click(cx.listener({
                move |this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(board) = &mut pane.board
                    {
                        board.delete_column(&id, None);
                        pane.menu = Menu::None;
                    }
                    this.todo_write(cx);
                }
            })),
        )
        .child(
            menu_row(
                theme,
                SharedString::from(format!("todo-col-del-cancel-{}", column.id)),
                "Cancel".into(),
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(pane) = &mut this.todo_pane {
                    pane.menu = Menu::None;
                }
                cx.notify();
            })),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_card(
    app: &NotesApp,
    theme: &Theme,
    pane: &TodoPane,
    board: &TodoBoard,
    column: &TodoColumn,
    card: &TodoCard,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let painter = app.painter();
    let id = card.id.clone();
    // Accent is an extra UI element only (left stripe + hover
    // border); the card body stays a neutral theme surface so
    // bright/custom colours never flood the card.
    // Custom colour is the card's own only — the column colour
    // already shows as the header dot, so falling back to it put
    // a bright stripe on every card. It paints as one 3px bar.
    let accent = card.color.as_deref().and_then(|hex| strong(theme, hex));
    // Keep the drag-ghost snapshot current (see GhostCard).
    // Width: pane estimate from the viewport minus open
    // sidebars, split across columns, clamped to the column
    // floor — the ghost matches the card it came from.
    {
        let viewport = f32::from(window.viewport_size().width);
        let chrome =
            if app.left_open { 390.0 } else { 48.0 } + if app.right_open { 250.0 } else { 0.0 };
        let cols = board.columns.len().max(1) as f32;
        let width = ((viewport - chrome - 28.0 - 14.0 * (cols - 1.0)) / cols - 16.0)
            .clamp(COLUMN_MIN_W - 16.0, 560.0);
        let mut chips = Vec::new();
        if card.priority != Priority::None {
            chips.push(card.priority.label().to_string());
        }
        if let Some(due) = &card.due {
            chips.push(due_label(due));
        }
        chips.extend(card.labels.iter().map(|label| format!("#{label}")));
        pane.ghost_cards.borrow_mut().insert(
            card.id.clone(),
            GhostCard {
                title: card.title.clone(),
                description: ghost_description(&card.description),
                chips,
                color: card.color.clone(),
                width,
            },
        );
    }
    // Settings grouped-card surface (see `card_bg`): a
    // translucent plate in glass, one hairline step over the
    // washed column; `surface_raised` read as a grey slab.
    let bg = card_bg(theme);
    let border = theme.border_faint;

    let mut body = stack::column().gap(px(5.0));
    body = body.child(
        div()
            .text_size(crate::ui_tokens::TEXT_SUBHEAD)
            .line_height(px(18.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(if card.archived {
                theme.text_muted
            } else {
                theme.text
            })
            .child(card.title.clone()),
    );
    if let Some(preview) = description_preview(pane, theme, card, window, cx) {
        body = body.child(preview);
    }
    if let Some((done, total)) = todo_format::checklist_progress(&card.description) {
        let fraction = if total == 0 {
            0.0
        } else {
            done as f32 / total as f32
        };
        body = body.child(
            stack::row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .h(px(3.0))
                        .rounded(px(999.0))
                        .bg(theme.element_hover)
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(fraction))
                                .rounded(px(999.0))
                                .bg(theme.accent),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_muted)
                        .child(format!("{done}/{total}")),
                ),
        );
    }

    let mut chips = stack::row().flex_wrap().gap(px(5.0));
    let mut has_chips = false;
    if card.priority != Priority::None {
        has_chips = true;
        chips = chips.child(pill(
            theme,
            card.priority.label().to_string(),
            priority_tint(theme, card.priority),
        ));
    }
    if let Some(due) = &card.due {
        has_chips = true;
        let today = todo_format::today();
        let (label, color) = if card.completed.is_some() {
            (format!("✓ {}", due_label(due)), Some(theme.success))
        } else if due.as_str() < today.as_str() {
            (format!("⚠ {}", due_label(due)), Some(theme.danger))
        } else if due == &today {
            (format!("Today · {}", due_label(due)), Some(theme.warning))
        } else {
            (due_label(due), None)
        };
        chips = chips.child(pill(theme, label, color));
    }
    for label in &card.labels {
        has_chips = true;
        chips = chips.child(pill(theme, format!("#{label}"), None));
    }
    if card.archived {
        has_chips = true;
        chips = chips.child(pill(theme, "Archived".into(), None));
    }
    if has_chips {
        body = body.child(chips);
    }

    let updated = relative(&card.updated);
    if !updated.is_empty() {
        body = body.child(
            div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(format!("Updated {updated}")),
        );
    }
    if pane.menu == Menu::Card(card.id.clone()) {
        body = body.child(card_menu(theme, board, card, cx));
    }

    // Hover actions: an overlay pill, top-right, revealed by the
    // card's hover group (tab-close pattern). Buttons stop
    // mouse-down so they never start a drag or a click-to-edit.
    let group = SharedString::from(format!("todo-card-group-{}", card.id));
    let actions = stack::row()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(Theme::control_radius()))
        .border_1()
        .border_color(theme.border_faint)
        .bg(theme.surface_overlay)
        .shadow_sm()
        .child(
            shell::icon(
                theme,
                painter,
                SharedString::from(format!("todo-card-edit-{}", card.id)),
                glyph::SquarePen,
                false,
            )
            .tooltip(|window, cx| Tooltip::text("Edit card", window, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let id = id.clone();
                    let column_id = column.id.clone();
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.todo_open_modal(Some(id.clone()), column_id.clone(), cx);
                    }
                }),
            ),
        )
        .child(
            shell::icon(
                theme,
                painter,
                SharedString::from(format!("todo-card-dup-{}", card.id)),
                glyph::CopyPlus,
                false,
            )
            .tooltip(|window, cx| Tooltip::text("Duplicate card", window, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        let now = todo_format::now_rfc3339();
                        if let Some(pane) = &mut this.todo_pane
                            && let Some(board) = &mut pane.board
                        {
                            board.duplicate_card(&id, &now);
                        }
                        this.todo_write(cx);
                    }
                }),
            ),
        )
        .child(
            shell::icon(
                theme,
                painter,
                SharedString::from(format!("todo-card-archive-{}", card.id)),
                glyph::BookmarkCheck,
                false,
            )
            .tooltip({
                let archived = card.archived;
                move |window, cx| {
                    Tooltip::text(
                        if archived {
                            "Unarchive card"
                        } else {
                            "Archive card"
                        },
                        window,
                        cx,
                    )
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let id = id.clone();
                    let archived = card.archived;
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        let now = todo_format::now_rfc3339();
                        if let Some(pane) = &mut this.todo_pane
                            && let Some(board) = &mut pane.board
                        {
                            board.set_archived(&id, !archived, &now);
                            pane.menu = Menu::None;
                        }
                        this.todo_write(cx);
                    }
                }),
            ),
        )
        .child(
            shell::icon(
                theme,
                painter,
                SharedString::from(format!("todo-card-menu-{}", card.id)),
                glyph::Ellipsis,
                pane.menu == Menu::Card(card.id.clone()),
            )
            .tooltip(|window, cx| Tooltip::text("Card actions — move, delete", window, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(pane) = &mut this.todo_pane {
                            pane.menu = if pane.menu == Menu::Card(id.clone()) {
                                Menu::None
                            } else {
                                Menu::Card(id.clone())
                            };
                        }
                        cx.notify();
                    }
                }),
            ),
        );
    let actions = div()
        .absolute()
        .top(px(6.0))
        .right(px(6.0))
        .invisible()
        .group_hover(group.clone(), |el| el.visible())
        .child(actions);

    let hover_bg = theme.element_active;
    // Source placeholder while dragging: the slot stays, faded,
    // so the board doesn't collapse around the ghost.
    let dragging =
        pane.domain.carries(&card.id) || pane.shot_ghost.as_deref() == Some(card.id.as_str());
    let element = div()
        .id(SharedString::from(format!("todo-card-{}", card.id)))
        .group(group)
        .relative()
        .w_full()
        .rounded(px(Theme::panel_radius()))
        .border_1()
        .border_color(border)
        .when_some(accent, |el, color| {
            el.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(10.0))
                    .bottom(px(10.0))
                    .w(px(3.0))
                    .rounded(px(999.0))
                    .bg(color),
            )
        })
        .bg(bg)
        .when(dragging, |el| el.opacity(0.35).border_color(theme.accent))
        .px(px(12.0))
        .py(px(10.0))
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg).border_color(theme.border))
        .child(body)
        .child(actions)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                if let Some(pane) = &this.todo_pane {
                    pane.press.set(Some((
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                    )));
                }
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener({
                let column_id = column.id.clone();
                move |this, event: &gpui::MouseUpEvent, _, cx| {
                    let press = this
                        .todo_pane
                        .as_ref()
                        .and_then(|pane| pane.press.replace(None));
                    if let Some((x, y)) = press {
                        let dx = f32::from(event.position.x) - x;
                        let dy = f32::from(event.position.y) - y;
                        if dx * dx + dy * dy < 16.0 {
                            this.todo_open_modal(Some(id.clone()), column_id.clone(), cx);
                        }
                    }
                }
            }),
        );
    // Drag only in manual order: under a view sort the painted
    // neighbours are not the manual neighbours a drop would name.
    if pane.sort == Sort::Manual {
        pane.domain
            .handle(card.id.clone(), element)
            .into_any_element()
    } else {
        element.into_any_element()
    }
}

fn card_menu(
    theme: &Theme,
    board: &TodoBoard,
    card: &TodoCard,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let id = card.id.clone();
    let mut menu = menu_panel(theme).child(
        div()
            .px(px(8.0))
            .py(px(2.0))
            .text_size(crate::ui_tokens::TEXT_LABEL)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text_faint)
            .child("Move to column"),
    );
    for target in &board.columns {
        let current = target.id == card.column_id;
        let target_id = target.id.clone();
        menu = menu.child(
            menu_row(
                theme,
                SharedString::from(format!("todo-card-move-{}-{}", card.id, target.id)),
                if current {
                    format!("✓ {}", target.title)
                } else {
                    target.title.clone()
                },
                false,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        if !current {
                            let now = todo_format::now_rfc3339();
                            if let Some(pane) = &mut this.todo_pane
                                && let Some(board) = &mut pane.board
                            {
                                board.move_card(&id, &target_id, None, &now);
                                pane.menu = Menu::None;
                            }
                            this.todo_write(cx);
                        }
                    }
                }),
            ),
        );
    }
    // Move up/down within the column (keyboard-friendly reorder).
    let siblings: Vec<String> = board
        .cards_in(&card.column_id)
        .iter()
        .filter(|held| !held.archived)
        .map(|held| held.id.clone())
        .collect();
    let position = siblings.iter().position(|held| held == &card.id);
    for (label, delta) in [("Move up", -1isize), ("Move down", 1isize)] {
        let before = position.and_then(|at| {
            let target = at as isize + delta;
            if target < 0 {
                siblings.first().cloned()
            } else if (target as usize) < siblings.len() {
                // Moving down lands before the card after next.
                siblings.get(target as usize + 1).cloned()
            } else {
                None
            }
        });
        let column_id = card.column_id.clone();
        menu = menu.child(
            menu_row(
                theme,
                SharedString::from(format!("todo-card-{label}-{}", card.id)),
                label.to_string(),
                false,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        let now = todo_format::now_rfc3339();
                        if let Some(pane) = &mut this.todo_pane
                            && let Some(board) = &mut pane.board
                        {
                            board.move_card(&id, &column_id, before.as_deref(), &now);
                            pane.menu = Menu::None;
                        }
                        this.todo_write(cx);
                    }
                }),
            ),
        );
    }
    menu.child(
        menu_row(
            theme,
            SharedString::from(format!("todo-card-delete-{}", card.id)),
            "Delete card".into(),
            true,
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if let Some(pane) = &mut this.todo_pane
                    && let Some(board) = &mut pane.board
                {
                    board.delete_card(&id);
                    pane.menu = Menu::None;
                }
                this.todo_write(cx);
            }),
        ),
    )
    .into_any_element()
}

// ---------------------------------------------------------------------
// Rendering: card modal
// ---------------------------------------------------------------------

fn field_label(theme: &Theme, label: &str) -> AnyElement {
    div()
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(label.to_string())
        .into_any_element()
}

/// The create/edit card modal: `modal.rs` shell (topbar + glass
/// plate card) over an occluding scrim, mounted by the app frame like
/// the task dialog. Description is markdown source with a rendered
/// preview toggle (the block editor is per-note; a card gets the
/// honest source+preview pair).
pub(crate) fn render_modal(
    app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(pane) = &app.todo_pane else {
        return div().into_any_element();
    };
    let Some(modal) = &pane.modal else {
        return div().into_any_element();
    };
    if modal.focus_title.replace(false) {
        let handle = modal.title.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }
    let painter = app.painter();
    let editing = modal.card_id.is_some();
    let board = pane.board.as_ref();

    // Big description (MD, 2026-12-24): full markdown reading
    // surface — headings/code/mermaid/table/tasks/SVG render
    // through the same renderer as notes — with an Edit toggle
    // back to the same field entity, so edits sync to the card
    // modal by construction. Esc / Back returns (see
    // todo_cancel_inline); Save saves the whole card.
    if modal.big_desc {
        let title = modal.title.read(cx).content().to_string();
        let content: AnyElement = if modal.preview {
            let source = modal.description.read(cx).content().to_string();
            if source.trim().is_empty() {
                shell::hint(theme, "Nothing to preview yet.").into_any_element()
            } else {
                let doc = markdown::parse(&source);
                let base = pane.path.parent().map(Path::to_path_buf);
                markdown::render_with(
                    &doc,
                    markdown::Editing {
                        caption: markdown::Caption::Hidden,
                        copy: markdown::CopyButton::Hidden,
                        toggle: None,
                        table_controls: false,
                        fence: None,
                        base: base.as_deref(),
                        ..markdown::Editing::default()
                    },
                    window,
                    cx,
                )
            }
        } else {
            modal.description.clone().into_any_element()
        };
        let body = stack::column()
            .id("todo-big-desc-body")
            .flex_1()
            .min_h(px(0.0))
            .gap(px(12.0))
            .p(px(24.0))
            .overflow_y_scroll()
            .child(content);
        let footer = stack::row()
            .items_center()
            .gap(px(8.0))
            .p(px(16.0))
            .child(
                modal_button(
                    theme,
                    "todo-big-desc-back".into(),
                    "Back".into(),
                    ModalButton::Secondary,
                )
                .on_click(cx.listener(|this, _, _, cx| this.todo_cancel_inline(cx))),
            )
            .child(shell::spacer())
            .child(
                chip(
                    theme,
                    "todo-big-desc-edit".into(),
                    "Edit".into(),
                    !modal.preview,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(modal) = &mut pane.modal
                    {
                        modal.preview = false;
                    }
                    cx.notify();
                })),
            )
            .child(
                chip(
                    theme,
                    "todo-big-desc-preview".into(),
                    "Preview".into(),
                    modal.preview,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(modal) = &mut pane.modal
                    {
                        modal.preview = true;
                    }
                    cx.notify();
                })),
            )
            .child(
                modal_button(
                    theme,
                    "todo-big-desc-save".into(),
                    if editing { "Save card" } else { "Add card" }.to_string(),
                    ModalButton::Primary,
                )
                .on_click(cx.listener(|this, _, _, cx| this.todo_save_modal(cx))),
            );
        let card = crate::modal::card(theme)
            .bg(theme.surface_overlay)
            .w(px(980.0))
            .max_w(gpui::relative(0.96))
            .h(gpui::relative(0.92))
            .occlude()
            .key_context(TODO_CONTEXT)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(crate::modal::topbar(
                theme,
                if title.trim().is_empty() {
                    "Description"
                } else {
                    title.trim()
                },
                crate::modal::close_button(theme, painter, "todo-big-desc-close", "Back")
                    .on_click(cx.listener(|this, _, _, cx| this.todo_cancel_inline(cx))),
            ))
            .child(body)
            .child(footer);
        return crate::modal::backdrop(theme, "todo-big-desc-backdrop")
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.todo_cancel_inline(cx)),
            )
            .child(card)
            .into_any_element();
    }

    let mut body = stack::column()
        .id("todo-modal-body")
        .gap(px(12.0))
        .p(px(20.0))
        .overflow_y_scroll()
        .child(field_label(theme, "Title"))
        .child(modal.title.clone());

    // Description: source / preview toggle.
    body = body.child(
        stack::row()
            .items_center()
            .gap(px(8.0))
            .child(field_label(theme, "Description (markdown)"))
            .child(shell::spacer())
            .child(
                chip(
                    theme,
                    "todo-modal-source".into(),
                    "Source".into(),
                    !modal.preview,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(modal) = &mut pane.modal
                    {
                        modal.preview = false;
                    }
                    cx.notify();
                })),
            )
            .child(
                chip(
                    theme,
                    "todo-modal-preview".into(),
                    "Preview".into(),
                    modal.preview,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(modal) = &mut pane.modal
                    {
                        modal.preview = true;
                    }
                    cx.notify();
                })),
            )
            .child(
                modal_button(
                    theme,
                    "todo-modal-open-big".into(),
                    "Open big".into(),
                    ModalButton::Secondary,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(modal) = &mut pane.modal
                    {
                        modal.big_desc = true;
                        modal.preview = true;
                    }
                    cx.notify();
                })),
            ),
    );
    if modal.preview {
        let source = modal.description.read(cx).content().to_string();
        let preview = if source.trim().is_empty() {
            shell::hint(theme, "Nothing to preview yet.").into_any_element()
        } else {
            let doc = markdown::parse(&source);
            let base = pane.path.parent().map(Path::to_path_buf);
            markdown::render_with(
                &doc,
                markdown::Editing {
                    caption: markdown::Caption::Hidden,
                    copy: markdown::CopyButton::Hidden,
                    toggle: None,
                    table_controls: false,
                    fence: None,
                    base: base.as_deref(),
                    ..markdown::Editing::default()
                },
                window,
                cx,
            )
        };
        body = body.child(
            div()
                .id("todo-modal-preview-body")
                .min_h(px(120.0))
                .max_h(px(260.0))
                .overflow_y_scroll()
                .rounded(px(Theme::panel_radius()))
                .border_1()
                .border_color(theme.border_faint)
                .bg(column_bg(theme))
                .p(px(14.0))
                .child(preview),
        );
    } else {
        body = body.child(modal.description.clone());
    }

    // Priority segmented control.
    let mut priorities = stack::row().flex_wrap().gap(px(6.0));
    for priority in [
        Priority::None,
        Priority::Low,
        Priority::Medium,
        Priority::High,
        Priority::Urgent,
    ] {
        priorities = priorities.child(
            chip(
                theme,
                SharedString::from(format!("todo-modal-priority-{}", priority.as_str())),
                priority.label().to_string(),
                modal.priority == priority,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(pane) = &mut this.todo_pane
                    && let Some(modal) = &mut pane.modal
                {
                    modal.priority = priority;
                }
                cx.notify();
            })),
        );
    }
    body = body.child(field_label(theme, "Priority")).child(priorities);

    // Due: picker + validated text + quick chips.
    let today = chrono::Local::now().date_naive();
    let quick: [(&str, Option<chrono::NaiveDate>); 4] = [
        ("Today", Some(today)),
        ("Tomorrow", today.succ_opt()),
        ("Next week", today.checked_add_days(chrono::Days::new(7))),
        ("None", None),
    ];
    let mut due_row = stack::row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(modal.due_picker.clone())
        .child(div().w(px(130.0)).flex_none().child(modal.due_text.clone()));
    for (label, date) in quick {
        due_row = due_row.child(
            chip(
                theme,
                SharedString::from(format!("todo-modal-due-{label}")),
                label.to_string(),
                false,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let text = date
                    .map(|date| date.format("%Y-%m-%d").to_string())
                    .unwrap_or_default();
                if let Some(pane) = &this.todo_pane
                    && let Some(modal) = &pane.modal
                {
                    let field = modal.due_text.clone();
                    field.update(cx, |field, cx| field.set_content(text, cx));
                }
                cx.notify();
            })),
        );
    }
    body = body.child(field_label(theme, "Due date")).child(due_row);

    body = body
        .child(field_label(theme, "Labels"))
        .child(modal.labels.clone());

    // Colour: palette swatches + custom hex.
    let mut swatches = stack::row().flex_wrap().items_center().gap(px(8.0));
    swatches = swatches.child(
        swatch(
            theme,
            "todo-modal-color-none".into(),
            None,
            modal.color.is_none(),
            "No colour",
        )
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(pane) = &mut this.todo_pane
                && let Some(modal) = &mut pane.modal
            {
                modal.color = None;
                let field = modal.hex.clone();
                field.update(cx, |field, cx| field.set_content("", cx));
            }
            cx.notify();
        })),
    );
    for (name, hex) in PALETTE {
        swatches = swatches.child(
            swatch(
                theme,
                SharedString::from(format!("todo-modal-color-{name}")),
                Some(hex),
                modal.color.as_deref() == Some(*hex),
                name,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(pane) = &mut this.todo_pane
                    && let Some(modal) = &mut pane.modal
                {
                    modal.color = Some((*hex).to_string());
                    let field = modal.hex.clone();
                    let hex = (*hex).to_string();
                    field.update(cx, |field, cx| field.set_content(hex, cx));
                }
                cx.notify();
            })),
        );
    }
    swatches = swatches.child(div().w(px(110.0)).flex_none().child(modal.hex.clone()));
    swatches = swatches.child(
        chip(
            theme,
            "todo-modal-color-custom".into(),
            "Custom…".into(),
            modal.color_open,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(pane) = &mut this.todo_pane
                && let Some(modal) = &mut pane.modal
            {
                modal.color_open = !modal.color_open;
            }
            cx.notify();
        })),
    );
    body = body.child(field_label(theme, "Colour")).child(swatches);
    if modal.color_open {
        body = body.child(
            div()
                .w(px(320.0))
                .p(px(12.0))
                .rounded(px(Theme::panel_radius()))
                .border_1()
                .border_color(theme.border_faint)
                .bg(column_bg(theme))
                .child(modal.color_picker.clone()),
        );
    }

    // Column select.
    if let Some(board) = board {
        let mut columns = stack::row().flex_wrap().gap(px(6.0));
        for column in &board.columns {
            let column_id = column.id.clone();
            columns = columns.child(
                chip(
                    theme,
                    SharedString::from(format!("todo-modal-col-{}", column.id)),
                    column.title.clone(),
                    modal.column_id == column.id,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(pane) = &mut this.todo_pane
                        && let Some(modal) = &mut pane.modal
                    {
                        modal.column_id = column_id.clone();
                    }
                    cx.notify();
                })),
            );
        }
        body = body.child(field_label(theme, "Column")).child(columns);
    }

    if let Some(error) = &modal.error {
        body = body.child(
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.danger)
                .child(error.clone()),
        );
    }

    let mut footer = stack::row().items_center().gap(px(8.0));
    if editing {
        footer = footer.child(
            modal_button(
                theme,
                "todo-modal-delete".into(),
                if modal.confirm_delete {
                    "Delete this card?".to_string()
                } else {
                    "Delete".to_string()
                },
                if modal.confirm_delete {
                    ModalButton::DestructiveConfirm
                } else {
                    ModalButton::Destructive
                },
            )
            .on_click(cx.listener(|this, _, _, cx| this.todo_delete_modal_card(cx))),
        );
    }
    footer = footer
        .child(shell::spacer())
        .child(
            modal_button(
                theme,
                "todo-modal-cancel".into(),
                "Cancel".into(),
                ModalButton::Secondary,
            )
            .on_click(cx.listener(|this, _, _, cx| this.todo_cancel_inline(cx))),
        )
        .child(
            modal_button(
                theme,
                "todo-modal-save".into(),
                if editing { "Save card" } else { "Add card" }.to_string(),
                ModalButton::Primary,
            )
            .on_click(cx.listener(|this, _, _, cx| this.todo_save_modal(cx))),
        );
    body = body.child(footer);

    // Theme-oriented modal: `surface_overlay` is the glass
    // dialog plate (translucent in glass themes, opaque
    // otherwise) instead of the shared shell's opaque
    // `modal_bg` — MD asked the todo modal to carry the same
    // transparency as the board (2026-12-24). The scrim under
    // it keeps text contrast; topbar already paints sidebar_bg.
    let card = crate::modal::card(theme)
        .bg(theme.surface_overlay)
        .w(px(640.0))
        .max_w(gpui::relative(0.94))
        .max_h(gpui::relative(0.92))
        .occlude()
        .key_context(TODO_CONTEXT)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(crate::modal::topbar(
            theme,
            if editing { "Edit card" } else { "New card" },
            crate::modal::close_button(theme, painter, "todo-modal-close", "Close")
                .on_click(cx.listener(|this, _, _, cx| this.todo_cancel_inline(cx))),
        ))
        .child(body);

    crate::modal::backdrop(theme, "todo-modal-backdrop")
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.todo_cancel_inline(cx)),
        )
        .child(card)
        .into_any_element()
}

// ---------------------------------------------------------------------

/// A proper labelled diagram (gradient boxes, arrows, text) for
/// the SVG screenshot seeds: file embed, `svg` fence and inline
/// forms all paint this. Text uses `font-family="sans-serif"`
/// on purpose — the generic-family resolution is under test.
pub(crate) const SHOT_DIAGRAM_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"760\" height=\"280\" viewBox=\"0 0 760 280\" font-family=\"sans-serif\">\n  <defs>\n    <linearGradient id=\"blue\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\n      <stop offset=\"0\" stop-color=\"#38bdf8\" stop-opacity=\"0.55\"/><stop offset=\"1\" stop-color=\"#2563eb\" stop-opacity=\"0.55\"/>\n    </linearGradient>\n    <linearGradient id=\"violet\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\n      <stop offset=\"0\" stop-color=\"#c084fc\" stop-opacity=\"0.55\"/><stop offset=\"1\" stop-color=\"#7c3aed\" stop-opacity=\"0.55\"/>\n    </linearGradient>\n    <linearGradient id=\"green\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\n      <stop offset=\"0\" stop-color=\"#34d399\" stop-opacity=\"0.55\"/><stop offset=\"1\" stop-color=\"#059669\" stop-opacity=\"0.55\"/>\n    </linearGradient>\n    <marker id=\"arrow\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerWidth=\"7\" markerHeight=\"7\" orient=\"auto-start-reverse\">\n      <path d=\"M0,0 L10,5 L0,10 z\" fill=\"#94a3b8\"/>\n    </marker>\n  </defs>\n  <text x=\"380\" y=\"44\" text-anchor=\"middle\" font-size=\"24\" font-weight=\"bold\" fill=\"#94a3b8\">How MindVault renders SVG (transparent)</text>\n  <rect x=\"40\" y=\"96\" width=\"180\" height=\"96\" rx=\"16\" fill=\"url(#blue)\"/>\n  <text x=\"130\" y=\"136\" text-anchor=\"middle\" font-size=\"21\" font-weight=\"bold\" fill=\"#ffffff\">Your note</text>\n  <text x=\"130\" y=\"164\" text-anchor=\"middle\" font-size=\"15\" fill=\"#dbeafe\">.svg file · fence · inline</text>\n  <line x1=\"228\" y1=\"144\" x2=\"282\" y2=\"144\" stroke=\"#94a3b8\" stroke-width=\"3\" marker-end=\"url(#arrow)\"/>\n  <text x=\"255\" y=\"128\" text-anchor=\"middle\" font-size=\"13\" fill=\"#cbd5e1\">parse</text>\n  <rect x=\"290\" y=\"96\" width=\"180\" height=\"96\" rx=\"16\" fill=\"url(#violet)\"/>\n  <text x=\"380\" y=\"136\" text-anchor=\"middle\" font-size=\"21\" font-weight=\"bold\" fill=\"#ffffff\">Renderer</text>\n  <text x=\"380\" y=\"164\" text-anchor=\"middle\" font-size=\"15\" fill=\"#ede9fe\">sanitize + resvg at 3x</text>\n  <line x1=\"478\" y1=\"144\" x2=\"532\" y2=\"144\" stroke=\"#94a3b8\" stroke-width=\"3\" marker-end=\"url(#arrow)\"/>\n  <text x=\"505\" y=\"128\" text-anchor=\"middle\" font-size=\"13\" fill=\"#cbd5e1\">paint</text>\n  <rect x=\"540\" y=\"96\" width=\"180\" height=\"96\" rx=\"16\" fill=\"url(#green)\"/>\n  <text x=\"630\" y=\"136\" text-anchor=\"middle\" font-size=\"21\" font-weight=\"bold\" fill=\"#ffffff\">On screen</text>\n  <text x=\"630\" y=\"164\" text-anchor=\"middle\" font-size=\"15\" fill=\"#d1fae5\">crisp text, no scripts</text>\n  <text x=\"380\" y=\"240\" text-anchor=\"middle\" font-size=\"15\" fill=\"#94a3b8\">Same diagram three ways: file embed, svg fence, inline SVG</text>\n</svg>";

/// MD's stick diagram shape: black labels/linework and saturated
/// rails on transparency — unreadable on dark before theme
/// adaptation, the SHOT_SVG=stick regression seed.
pub(crate) const SHOT_STICK_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"900\" height=\"420\" viewBox=\"0 0 900 420\" font-family=\"sans-serif\">\n<text x=\"40\" y=\"70\" font-size=\"22\" fill=\"#000\">VDD</text>\n<line x1=\"220\" y1=\"60\" x2=\"840\" y2=\"60\" stroke=\"#2563eb\" stroke-width=\"5\"/>\n<text x=\"40\" y=\"150\" font-size=\"22\" fill=\"#000\">P-diffusion</text>\n<line x1=\"220\" y1=\"140\" x2=\"840\" y2=\"140\" stroke=\"#f59e0b\" stroke-width=\"5\"/>\n<text x=\"40\" y=\"290\" font-size=\"22\" fill=\"#000\">N-diffusion</text>\n<line x1=\"220\" y1=\"280\" x2=\"840\" y2=\"280\" stroke=\"#16a34a\" stroke-width=\"5\"/>\n<text x=\"40\" y=\"370\" font-size=\"22\" fill=\"#000\">GND</text>\n<line x1=\"220\" y1=\"360\" x2=\"840\" y2=\"360\" stroke=\"#2563eb\" stroke-width=\"5\"/>\n<line x1=\"380\" y1=\"100\" x2=\"380\" y2=\"320\" stroke=\"#dc2626\" stroke-width=\"5\"/>\n<line x1=\"620\" y1=\"100\" x2=\"620\" y2=\"320\" stroke=\"#dc2626\" stroke-width=\"5\"/>\n<g stroke=\"#000\" stroke-width=\"3\" fill=\"none\">\n<path d=\"M300 60 V140 M288 48 L312 72 M312 48 L288 72 M288 128 L312 152 M312 128 L288 152\"/>\n<path d=\"M720 60 V140 M708 48 L732 72 M732 48 L708 72 M708 128 L732 152 M732 128 L708 152\"/>\n<path d=\"M500 140 V210 M488 128 L512 152 M512 128 L488 152\"/>\n<path d=\"M300 280 V210 H560 M288 268 L312 292 M312 268 L288 292\"/>\n<path d=\"M720 280 V360 M708 268 L732 292 M732 268 L708 292 M708 348 L732 372 M732 348 L708 372\"/>\n</g>\n<g font-size=\"20\" fill=\"#000\">\n<text x=\"330\" y=\"125\">S</text><text x=\"400\" y=\"125\">D</text>\n<text x=\"570\" y=\"125\">D</text><text x=\"650\" y=\"125\">S</text>\n<text x=\"330\" y=\"265\">D</text><text x=\"400\" y=\"265\">S</text>\n<text x=\"570\" y=\"265\">D</text><text x=\"650\" y=\"265\">S</text>\n<text x=\"575\" y=\"218\">Y = (AB)&#8315;</text>\n</g>\n</svg>\n";

// Screenshot seed (SHOT_TODO)
// ---------------------------------------------------------------------

impl NotesApp {
    /// SHOT_TODO=board|modal|empty|light|narrow|custom: seed a
    /// rich in-memory board (never written — the pane's path is a
    /// temp file that does not exist, and shots do not mutate).
    /// `light`/`narrow` are the same board; the shot env pairs
    /// them with SHOT_APPEARANCE/SHOT_WIDTH. `custom` seeds custom
    /// hex colours everywhere.
    pub(crate) fn seed_todo_shot(&mut self, mode: &str, cx: &mut Context<Self>) {
        // `empty-file`: a zero-byte `.todo` as created externally;
        // opening it must auto-init the basic board and render
        // the three default columns (never the note editor).
        if mode == "empty-file" {
            let path = std::env::temp_dir().join("mindvault-shot-empty.todo");
            if std::fs::write(&path, b"").is_err() {
                return;
            }
            self.open_todo_path(path, cx);
            self.left_open = false;
            self.right_open = false;
            return;
        }
        let path = std::env::temp_dir().join("mindvault-shot-board.todo");
        // Local SVG diagram embed target for the rich description.
        let _ = std::fs::write(
            std::env::temp_dir().join("mindvault-shot-diagram.svg"),
            if mode == "big-desc-stick" {
                SHOT_STICK_SVG
            } else {
                SHOT_DIAGRAM_SVG
            },
        );
        let mut board = TodoBoard::new("Product launch");
        if mode != "empty" {
            seed_rich_board(&mut board, mode == "custom");
        } else {
            board.columns.clear();
            board.cards.clear();
        }
        // Write the seed so the pane loads through the real parse
        // path, then open it like any board.
        let bytes = board.to_bytes();
        if crate::save::atomic_write_bytes(&path, &bytes).is_err() {
            return;
        }
        self.open_todo_path(path, cx);
        if (mode == "modal"
            || mode == "modal-color"
            || mode == "big-desc"
            || mode == "big-desc-stick")
            && let Some(pane) = &self.todo_pane
            && let Some(board) = &pane.board
            && let Some(card) = board
                .cards
                .iter()
                .find(|card| card.priority == Priority::Urgent)
                .map(|card| (card.id.clone(), card.column_id.clone()))
        {
            self.todo_open_modal(Some(card.0), card.1, cx);
            if mode == "modal-color"
                && let Some(pane) = &mut self.todo_pane
                && let Some(modal) = &mut pane.modal
            {
                modal.color_open = true;
            }
            if (mode == "big-desc" || mode == "big-desc-stick")
                && let Some(pane) = &mut self.todo_pane
                && let Some(modal) = &mut pane.modal
            {
                modal.big_desc = true;
                modal.preview = true;
            }
        }
        if mode == "drag-ghost"
            && let Some(pane) = &mut self.todo_pane
            && let Some(card) = pane
                .board
                .as_ref()
                .and_then(|board| board.cards.first())
                .map(|card| card.id.clone())
        {
            pane.shot_ghost = Some(card);
        }
        self.left_open = false;
        self.right_open = false;
    }
}

fn seed_rich_board(board: &mut TodoBoard, custom: bool) {
    let today = chrono::Local::now().date_naive();
    let day = |offset: i64| {
        (today + chrono::Duration::days(offset))
            .format("%Y-%m-%d")
            .to_string()
    };
    let now = todo_format::now_rfc3339();
    let colors = ["#0090ff", "#f76b15", "#30a46c"];
    for (index, column) in board.columns.iter_mut().enumerate() {
        column.color = Some(
            if custom {
                ["#7c3aed", "#db2777", "#059669"][index % 3]
            } else {
                colors[index % 3]
            }
            .to_string(),
        );
    }
    if let Some(first) = board.columns.first_mut() {
        first.wip_limit = Some(4);
    }
    let columns: Vec<String> = board.columns.iter().map(|c| c.id.clone()).collect();
    let add = |board: &mut TodoBoard,
               column: usize,
               title: &str,
               description: &str,
               priority: Priority,
               due: Option<String>,
               labels: &[&str],
               color: Option<&str>| {
        if let Some(id) = board.add_card(&columns[column], title, &now) {
            board.update_card(&id, &now, |card| {
                card.description = description.to_string();
                card.priority = priority;
                card.due = due;
                card.labels = labels.iter().map(|label| label.to_string()).collect();
                card.color = color.map(str::to_string);
            });
        }
    };
    add(
        board,
        0,
        "Freeze the release scope",
        "# Freeze plan\n\nLock the **0.0.6** list with MD before Friday.\n\n![SVG diagram](mindvault-shot-diagram.svg)\n\n- [x] Draft the list\n- [ ] Final sign-off\n\n| Area | State |\n| --- | --- |\n| Todo glass | Done |\n| SVG | Done |\n\n```rust\nfn ship() { println!(\"0.0.6\"); }\n```\n\n```mermaid\ngraph LR\n  A[Board] --> B[Modal]\n```\n\n```svg\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"760\" height=\"280\" viewBox=\"0 0 760 280\" font-family=\"sans-serif\">\n  <defs>\n    <linearGradient id=\"blue\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\n      <stop offset=\"0\" stop-color=\"#38bdf8\" stop-opacity=\"0.55\"/><stop offset=\"1\" stop-color=\"#2563eb\" stop-opacity=\"0.55\"/>\n    </linearGradient>\n    <linearGradient id=\"violet\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\n      <stop offset=\"0\" stop-color=\"#c084fc\" stop-opacity=\"0.55\"/><stop offset=\"1\" stop-color=\"#7c3aed\" stop-opacity=\"0.55\"/>\n    </linearGradient>\n    <linearGradient id=\"green\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\n      <stop offset=\"0\" stop-color=\"#34d399\" stop-opacity=\"0.55\"/><stop offset=\"1\" stop-color=\"#059669\" stop-opacity=\"0.55\"/>\n    </linearGradient>\n    <marker id=\"arrow\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerWidth=\"7\" markerHeight=\"7\" orient=\"auto-start-reverse\">\n      <path d=\"M0,0 L10,5 L0,10 z\" fill=\"#94a3b8\"/>\n    </marker>\n  </defs>\n  <text x=\"380\" y=\"44\" text-anchor=\"middle\" font-size=\"24\" font-weight=\"bold\" fill=\"#94a3b8\">How MindVault renders SVG (transparent)</text>\n  <rect x=\"40\" y=\"96\" width=\"180\" height=\"96\" rx=\"16\" fill=\"url(#blue)\"/>\n  <text x=\"130\" y=\"136\" text-anchor=\"middle\" font-size=\"21\" font-weight=\"bold\" fill=\"#ffffff\">Your note</text>\n  <text x=\"130\" y=\"164\" text-anchor=\"middle\" font-size=\"15\" fill=\"#dbeafe\">.svg file · fence · inline</text>\n  <line x1=\"228\" y1=\"144\" x2=\"282\" y2=\"144\" stroke=\"#94a3b8\" stroke-width=\"3\" marker-end=\"url(#arrow)\"/>\n  <text x=\"255\" y=\"128\" text-anchor=\"middle\" font-size=\"13\" fill=\"#cbd5e1\">parse</text>\n  <rect x=\"290\" y=\"96\" width=\"180\" height=\"96\" rx=\"16\" fill=\"url(#violet)\"/>\n  <text x=\"380\" y=\"136\" text-anchor=\"middle\" font-size=\"21\" font-weight=\"bold\" fill=\"#ffffff\">Renderer</text>\n  <text x=\"380\" y=\"164\" text-anchor=\"middle\" font-size=\"15\" fill=\"#ede9fe\">sanitize + resvg at 3x</text>\n  <line x1=\"478\" y1=\"144\" x2=\"532\" y2=\"144\" stroke=\"#94a3b8\" stroke-width=\"3\" marker-end=\"url(#arrow)\"/>\n  <text x=\"505\" y=\"128\" text-anchor=\"middle\" font-size=\"13\" fill=\"#cbd5e1\">paint</text>\n  <rect x=\"540\" y=\"96\" width=\"180\" height=\"96\" rx=\"16\" fill=\"url(#green)\"/>\n  <text x=\"630\" y=\"136\" text-anchor=\"middle\" font-size=\"21\" font-weight=\"bold\" fill=\"#ffffff\">On screen</text>\n  <text x=\"630\" y=\"164\" text-anchor=\"middle\" font-size=\"15\" fill=\"#d1fae5\">crisp text, no scripts</text>\n  <text x=\"380\" y=\"240\" text-anchor=\"middle\" font-size=\"15\" fill=\"#94a3b8\">Same diagram three ways: file embed, svg fence, inline SVG</text>\n</svg>\n```\n\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"760\" height=\"280\" viewBox=\"0 0 760 280\" font-family=\"sans-serif\">\n  <defs>\n    <linearGradient id=\"blue\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\n      <stop offset=\"0\" stop-color=\"#38bdf8\" stop-opacity=\"0.55\"/><stop offset=\"1\" stop-color=\"#2563eb\" stop-opacity=\"0.55\"/>\n    </linearGradient>\n    <linearGradient id=\"violet\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\n      <stop offset=\"0\" stop-color=\"#c084fc\" stop-opacity=\"0.55\"/><stop offset=\"1\" stop-color=\"#7c3aed\" stop-opacity=\"0.55\"/>\n    </linearGradient>\n    <linearGradient id=\"green\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\n      <stop offset=\"0\" stop-color=\"#34d399\" stop-opacity=\"0.55\"/><stop offset=\"1\" stop-color=\"#059669\" stop-opacity=\"0.55\"/>\n    </linearGradient>\n    <marker id=\"arrow\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerWidth=\"7\" markerHeight=\"7\" orient=\"auto-start-reverse\">\n      <path d=\"M0,0 L10,5 L0,10 z\" fill=\"#94a3b8\"/>\n    </marker>\n  </defs>\n  <text x=\"380\" y=\"44\" text-anchor=\"middle\" font-size=\"24\" font-weight=\"bold\" fill=\"#94a3b8\">How MindVault renders SVG (transparent)</text>\n  <rect x=\"40\" y=\"96\" width=\"180\" height=\"96\" rx=\"16\" fill=\"url(#blue)\"/>\n  <text x=\"130\" y=\"136\" text-anchor=\"middle\" font-size=\"21\" font-weight=\"bold\" fill=\"#ffffff\">Your note</text>\n  <text x=\"130\" y=\"164\" text-anchor=\"middle\" font-size=\"15\" fill=\"#dbeafe\">.svg file · fence · inline</text>\n  <line x1=\"228\" y1=\"144\" x2=\"282\" y2=\"144\" stroke=\"#94a3b8\" stroke-width=\"3\" marker-end=\"url(#arrow)\"/>\n  <text x=\"255\" y=\"128\" text-anchor=\"middle\" font-size=\"13\" fill=\"#cbd5e1\">parse</text>\n  <rect x=\"290\" y=\"96\" width=\"180\" height=\"96\" rx=\"16\" fill=\"url(#violet)\"/>\n  <text x=\"380\" y=\"136\" text-anchor=\"middle\" font-size=\"21\" font-weight=\"bold\" fill=\"#ffffff\">Renderer</text>\n  <text x=\"380\" y=\"164\" text-anchor=\"middle\" font-size=\"15\" fill=\"#ede9fe\">sanitize + resvg at 3x</text>\n  <line x1=\"478\" y1=\"144\" x2=\"532\" y2=\"144\" stroke=\"#94a3b8\" stroke-width=\"3\" marker-end=\"url(#arrow)\"/>\n  <text x=\"505\" y=\"128\" text-anchor=\"middle\" font-size=\"13\" fill=\"#cbd5e1\">paint</text>\n  <rect x=\"540\" y=\"96\" width=\"180\" height=\"96\" rx=\"16\" fill=\"url(#green)\"/>\n  <text x=\"630\" y=\"136\" text-anchor=\"middle\" font-size=\"21\" font-weight=\"bold\" fill=\"#ffffff\">On screen</text>\n  <text x=\"630\" y=\"164\" text-anchor=\"middle\" font-size=\"15\" fill=\"#d1fae5\">crisp text, no scripts</text>\n  <text x=\"380\" y=\"240\" text-anchor=\"middle\" font-size=\"15\" fill=\"#94a3b8\">Same diagram three ways: file embed, svg fence, inline SVG</text>\n</svg>",
        Priority::Urgent,
        Some(day(-1)),
        &["release", "planning"],
        Some(if custom { "#b45309" } else { "#e5484d" }),
    );
    add(
        board,
        0,
        "Write the migration notes",
        "Cover the `.todo` format, the *gzip import* path and `mindvault todo list`.\n\n> Keep it short — link the format doc.",
        Priority::High,
        Some(day(0)),
        &["docs"],
        None,
    );
    add(
        board,
        0,
        "Audit glass contrast on cards",
        "Check tinted cards over the photo backdrop in both appearances.",
        Priority::Medium,
        Some(day(3)),
        &["design", "glass"],
        Some("#12a594"),
    );
    add(
        board,
        0,
        "Book the demo recording",
        "",
        Priority::Low,
        Some(day(9)),
        &["marketing"],
        None,
    );
    add(
        board,
        1,
        "Board drag between columns",
        "Bezel `ui::drag` regions per column; insertion indicator from displacement.\n\n- [x] Regions\n- [x] Ghost\n- [ ] Edge auto-scroll check",
        Priority::High,
        Some(day(1)),
        &["ui", "drag"],
        Some("#6e56cf"),
    );
    add(
        board,
        1,
        "Card modal polish",
        "Priority segmented control, due picker, colour swatches — *Apple HIG* spacing.",
        Priority::Medium,
        Some(day(2)),
        &["ui"],
        None,
    );
    add(
        board,
        1,
        "1000-card board stays smooth",
        "Cap painted cards per column with show-more; parse previews once and cache.",
        Priority::None,
        None,
        &["perf"],
        None,
    );
    add(
        board,
        2,
        "Ship v0.0.3",
        "Linux, Windows and macOS assets with the auto-changelog.",
        Priority::High,
        Some(day(-4)),
        &["release"],
        Some("#30a46c"),
    );
    add(
        board,
        2,
        "Icon in the dock",
        "Verified on MD's machine — *actually visible this time*.",
        Priority::Low,
        Some(day(-6)),
        &["design"],
        None,
    );
}

#[cfg(test)]
mod ghost_tests {
    use super::ghost_description;

    #[test]
    fn ghost_description_strips_markdown() {
        let text = ghost_description("Lock the **0.0.4** list.\n\n- [ ] Final sign-off\n> note");
        assert!(text.contains("Lock the 0.0.4 list."));
        assert!(!text.contains("**"));
        assert_eq!(ghost_description(""), "");
    }
}
