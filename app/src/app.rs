//! The app shell, laid out the way Obsidian lays a vault out: a window
//! titlebar the app paints itself, the ribbon, the file explorer, the tab
//! strip and the document, and the outline/backlinks panel on the right.
//!
//! Everything here is the host's: the shell owns the vault, the tabs and the
//! panels, and hands the editor crate only the document it is editing.

use std::collections::{HashMap, HashSet};

use editor::{Document, DocumentEvent, Editor, Mode};
use gpui::{
    AnyElement, App, AppContext as _, Context, DragMoveEvent, Entity, FocusHandle, Focusable,
    KeyBinding, Render, ScrollHandle, SharedString, Window, actions, prelude::*, px,
};
use markdown::{Cursor, Part, Selection};
use motion::Painter;
use theme::{Appearance, AppExt as _, Selection as RowSelection, TextStyle, Theme, Typeset};
use ui::icons::{Icon, glyph};
use ui::input::{FieldEvent, TextField};
use ui::scroll::{self, Axes};
use ui::stack;
use ui::tabs::{self, Close, Label, Reorder, Strip};
use ui::titlebar::{self, DragState};
use ui::tree::{self, Direction, Row};
use ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Icons as _, Layout as _, SplitStyle, Status as _,
};

use crate::shell;

actions!(bezel_notes, [
    ToggleLeftSidebar,
    ToggleRightSidebar,
    NewNote,
    CloseNote,
    QuickSwitch,
    ToggleSource,
    SaveNote,
    OpenSearchResult,
    OpenSettings,
    CloseSettings,
]);

/// The text field's key context, so `enter` can mean "open the first match"
/// only while the field is the one holding the keyboard.
const SEARCH_CONTEXT: &str = "BezelNotesSearch";

const SIDEBAR_MIN: f32 = 190.0;
const SIDEBAR_MAX: f32 = 460.0;
const RIBBON_WIDTH: f32 = 46.0;

/// One markdown file. `folder` indexes [`NotesApp::folders`]; `None` is a note
/// at the vault root.
struct Note {
    title: String,
    source: String,
    folder: Option<usize>,
}

struct Folder {
    name: String,
}

/// One open tab's editing state. The document is shared with the editor and
/// keeps its own undo history, so switching tabs does not lose a stroke.
#[derive(Clone)]
struct OpenNote {
    document: Entity<Document>,
    editor: Entity<Editor>,
    scroll: ScrollHandle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Outline,
    Backlinks,
}

/// Which view the left sidebar is showing. Obsidian's titlebar carries the
/// switcher: the file explorer, search and bookmarks share one panel.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LeftView {
    Files,
    Search,
    Bookmarks,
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
}

/// One visible row, flattened: the library's depth-annotated row plus the
/// thing it points at.
struct TreeEntry {
    row: Row,
    kind: TreeKind,
    label: String,
}

pub struct NotesApp {
    notes: Vec<Note>,
    folders: Vec<Folder>,
    expanded: HashSet<usize>,
    open: HashMap<usize, OpenNote>,
    tabs: Strip<usize>,
    dirty: HashSet<usize>,
    /// The notes visited, and where in them back/forward stands.
    history: Vec<usize>,
    history_at: usize,
    left_open: bool,
    right_open: bool,
    left_view: LeftView,
    right_tab: RightTab,
    left_width: f32,
    right_width: f32,
    search: Entity<TextField>,
    filter: String,
    sort_alpha: bool,
    drag: DragState,
    reorder: Reorder<usize>,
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
    settings: crate::settings::SettingsState,
}

impl NotesApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Search notes…")
                .with_key_context(SEARCH_CONTEXT)
        });
        cx.subscribe(&search, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                this.filter = field.read(cx).content().to_string();
                cx.notify();
            }
        })
        .detach();

        let (notes, folders) = vault();
        let folder_count = folders.len();
        let mut this = Self {
            notes,
            folders,
            expanded: (0..folder_count).collect(),
            open: HashMap::new(),
            tabs: Strip::new(),
            dirty: HashSet::new(),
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
            sort_alpha: false,
            drag: DragState::default(),
            reorder: Reorder::new(),
            painter: Painter::of(cx),
            tree_focus: cx.focus_handle(),
            tree_cursor: 0,
            pending_focus: None,
            focus_search_next: false,
            window_title: "Bezel Notes".into(),
            theme_name: "DBDelve Dark",
            settings: crate::settings::SettingsState::default(),
        };
        this.apply_theme("DBDelve Dark", cx);
        this.tabs.open(0);
        this.ensure_open(0, cx);
        this.history.push(0);
        this.pending_focus = Some(0);
        this
    }

    /// Bind the app's chords. Called once at startup, before the first window.
    ///
    /// Written per platform rather than with `secondary-`: the static
    /// `KeyBinding::new` parses without an OS, so only the concrete modifier
    /// is a valid chord there.
    pub fn init(cx: &mut App) {
        tree::init(cx);
        cx.bind_keys([
            #[cfg(target_os = "macos")]
            KeyBinding::new("cmd-shift-n", NewNote, None),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new("ctrl-shift-n", NewNote, None),
            #[cfg(target_os = "macos")]
            KeyBinding::new("cmd-w", CloseNote, None),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new("ctrl-w", CloseNote, None),
            #[cfg(target_os = "macos")]
            KeyBinding::new("cmd-o", QuickSwitch, None),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new("ctrl-o", QuickSwitch, None),
            #[cfg(target_os = "macos")]
            KeyBinding::new("cmd-s", SaveNote, None),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new("ctrl-s", SaveNote, None),
            #[cfg(target_os = "macos")]
            KeyBinding::new("cmd-shift-e", ToggleSource, None),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new("ctrl-shift-e", ToggleSource, None),
            #[cfg(target_os = "macos")]
            KeyBinding::new("cmd-shift-b", ToggleLeftSidebar, None),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new("ctrl-shift-b", ToggleLeftSidebar, None),
            #[cfg(target_os = "macos")]
            KeyBinding::new("cmd-shift-r", ToggleRightSidebar, None),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new("ctrl-shift-r", ToggleRightSidebar, None),
            KeyBinding::new("enter", OpenSearchResult, Some(SEARCH_CONTEXT)),
            #[cfg(target_os = "macos")]
            KeyBinding::new("cmd-,", OpenSettings, None),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new("ctrl-,", OpenSettings, None),
            KeyBinding::new("escape", CloseSettings, None),
        ]);
    }

    // ---- settings --------------------------------------------------------

    pub(crate) fn painter(&self) -> Painter {
        self.painter
    }

    pub(crate) fn settings(&self) -> &crate::settings::SettingsState {
        &self.settings
    }

    pub(crate) fn theme_name(&self) -> &'static str {
        self.theme_name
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
    }

    pub(crate) fn set_settings_tab(&mut self, tab: crate::settings::SettingsTab, cx: &mut Context<Self>) {
        self.settings.tab = tab;
        cx.notify();
    }

    fn on_open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(cx);
    }

    fn on_close_settings(&mut self, _: &CloseSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.close_settings(cx);
    }

    // ---- the vault -------------------------------------------------------

    fn ensure_open(&mut self, note: usize, cx: &mut Context<Self>) {
        if self.open.contains_key(&note) {
            return;
        }
        let source = self.notes[note].source.clone();
        let scroll = ScrollHandle::new();
        let document = cx.new(|cx| Document::new(&source, cx));
        let editor = cx.new({
            let document = document.clone();
            let scroll = scroll.clone();
            |cx| Editor::for_document(document, cx).with_scroll(scroll)
        });
        cx.subscribe(&document, move |this, _document, event: &DocumentEvent, cx| {
            if !event.edited() {
                return;
            }
            if let Some(open) = this.open.get(&note) {
                this.notes[note].source = open.document.read(cx).source();
            }
            this.dirty.insert(note);
            cx.notify();
        })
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

    fn visit(&mut self, note: usize) {
        if self.history.get(self.history_at) == Some(&note) {
            return;
        }
        self.history.truncate(self.history_at + 1);
        self.history.push(note);
        self.history_at = self.history.len() - 1;
    }

    fn show(&mut self, note: usize, cx: &mut Context<Self>) {
        self.ensure_open(note, cx);
        self.tabs.open(note);
        self.visit(note);
        self.pending_focus = Some(note);
        cx.notify();
    }

    fn activate(&mut self, note: usize, cx: &mut Context<Self>) {
        self.ensure_open(note, cx);
        self.tabs.open(note);
        self.pending_focus = Some(note);
        cx.notify();
    }

    fn close(&mut self, note: usize, cx: &mut Context<Self>) {
        self.commit(note, cx);
        self.tabs.close(&note);
        self.open.remove(&note);
        self.dirty.remove(&note);
        if let Some(next) = self.tabs.active().copied() {
            self.pending_focus = Some(next);
        }
        cx.notify();
    }

    /// Write the editor's markdown back into the vault. The document is the
    /// live copy; this is what a closed and reopened tab reads.
    fn commit(&mut self, note: usize, cx: &App) {
        if let Some(open) = self.open.get(&note) {
            self.notes[note].source = open.document.read(cx).source();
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
            folder: None,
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
        self.folders.push(Folder { name });
        self.expanded.insert(id);
        cx.notify();
    }

    fn toggle_folder(&mut self, folder: usize, cx: &mut Context<Self>) {
        if !self.expanded.remove(&folder) {
            self.expanded.insert(folder);
        }
        cx.notify();
    }

    /// The explorer's visible rows, in the order it paints them: every open
    /// folder, its notes, then the notes at the vault root. The library walks
    /// this flat list; the app is what decides it is flat.
    fn tree_rows(&self) -> Vec<TreeEntry> {
        let needle = self.filter.to_lowercase();
        let filtered = !needle.is_empty();

        let mut folder_order: Vec<usize> = (0..self.folders.len()).collect();
        if self.sort_alpha {
            folder_order.sort_by(|a, b| self.folders[*a].name.cmp(&self.folders[*b].name));
        }

        let mut rows = Vec::new();
        for folder in folder_order {
            let mut notes: Vec<usize> = self
                .notes
                .iter()
                .enumerate()
                .filter(|(_, note)| note.folder == Some(folder) && self.matches(note, &needle))
                .map(|(note, _)| note)
                .collect();
            if self.sort_alpha {
                notes.sort_by(|a, b| self.notes[*a].title.cmp(&self.notes[*b].title));
            }
            if filtered && notes.is_empty() {
                continue;
            }
            let open = filtered || self.expanded.contains(&folder);
            rows.push(TreeEntry {
                row: Row::branch(0, open),
                kind: TreeKind::Folder(folder),
                label: self.folders[folder].name.clone(),
            });
            if open {
                rows.extend(notes.into_iter().map(|note| TreeEntry {
                    row: Row::leaf(1),
                    kind: TreeKind::Note(note),
                    label: self.notes[note].title.clone(),
                }));
            }
        }

        let mut roots: Vec<usize> = self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| note.folder.is_none() && self.matches(note, &needle))
            .map(|(note, _)| note)
            .collect();
        if self.sort_alpha {
            roots.sort_by(|a, b| self.notes[*a].title.cmp(&self.notes[*b].title));
        }
        rows.extend(roots.into_iter().map(|note| TreeEntry {
            row: Row::leaf(0),
            kind: TreeKind::Note(note),
            label: self.notes[note].title.clone(),
        }));
        rows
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
                }
            }
            Some(tree::Move::Collapse(index)) => {
                if let TreeKind::Folder(folder) = rows[index].kind {
                    self.expanded.remove(&folder);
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
        cx.notify();
    }

    /// Switch the left panel to one of its views, opening it if it was shut.
    fn show_in_left(&mut self, view: LeftView, cx: &mut Context<Self>) {
        self.left_open = true;
        self.left_view = view;
        cx.notify();
    }

    /// Switch the right panel to one of its views, opening it if it was shut.
    fn show_in_right(&mut self, tab: RightTab, cx: &mut Context<Self>) {
        self.right_open = true;
        self.right_tab = tab;
        cx.notify();
    }

    fn cycle_tabs(&mut self, cx: &mut Context<Self>) {
        if self.tabs.cycle(1) {
            if let Some(note) = self.tabs.active().copied() {
                self.ensure_open(note, cx);
                self.pending_focus = Some(note);
            }
            cx.notify();
        }
    }

    fn find_note(&self, title: &str) -> Option<usize> {
        self.notes.iter().position(|note| note.title == title)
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
        cx.notify();
    }

    fn toggle_right(&mut self, _: &ToggleRightSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.right_open = !self.right_open;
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

    fn toggle_source_action(
        &mut self,
        _: &ToggleSource,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_source(cx);
    }

    fn save(&mut self, _: &SaveNote, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(note) = self.tabs.active().copied() {
            self.commit(note, cx);
            self.dirty.remove(&note);
            cx.notify();
        }
    }

    fn open_search_result(
        &mut self,
        _: &OpenSearchResult,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.filter.trim().is_empty() {
            return;
        }
        if let Some(note) = self.matching_notes().first().copied() {
            self.filter.clear();
            self.search.update(cx, |field, cx| field.set_content("", cx));
            self.show(note, cx);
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

    fn active_note(&self) -> Option<usize> {
        self.tabs.active().copied()
    }

    fn active_open(&self) -> Option<&OpenNote> {
        self.open.get(&self.active_note()?)
    }

    fn window_title_text(&self) -> String {
        match self.active_note() {
            Some(note) => format!("{} — Bezel vault", self.notes[note].title),
            None => "Bezel Notes".into(),
        }
    }

    fn matches(&self, note: &Note, needle: &str) -> bool {
        needle.is_empty()
            || note.title.to_lowercase().contains(needle)
            || note.source.to_lowercase().contains(needle)
    }

    /// Notes matching the search field, in the order the tree paints them.
    fn matching_notes(&self) -> Vec<usize> {
        let needle = self.filter.to_lowercase();
        let mut out = Vec::new();
        for folder in 0..self.folders.len() {
            out.extend(
                self.notes
                    .iter()
                    .enumerate()
                    .filter(|(_, note)| note.folder == Some(folder) && self.matches(note, &needle))
                    .map(|(index, _)| index),
            );
        }
        out.extend(
            self.notes
                .iter()
                .enumerate()
                .filter(|(_, note)| note.folder.is_none() && self.matches(note, &needle))
                .map(|(index, _)| index),
        );
        out
    }

    fn backlinks(&self, note: usize) -> Vec<usize> {
        let title = &self.notes[note].title;
        let plain = format!("[[{title}]]");
        let aliased = format!("[[{title}|");
        self.notes
            .iter()
            .enumerate()
            .filter(|(index, other)| {
                *index != note
                    && (other.source.contains(&plain) || other.source.contains(&aliased))
            })
            .map(|(index, _)| index)
            .collect()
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
            .filter_map(|(index, block)| match &block.kind {
                markdown::BlockKind::Heading { level, text } => {
                    Some((index, *level, text.text.clone()))
                }
                _ => None,
            })
            .collect()
    }

    // ---- paint -----------------------------------------------------------

    pub(crate) fn apply_theme(&mut self, name: &'static str, cx: &mut Context<Self>) {
        if let Some(def) = crate::themes::all().iter().find(|d| d.name == name) {
            let build = def.build;
            let theme = build();
            let appearance = theme.appearance;
            Theme::install_custom(theme, cx);
            let name = def.name;
            cx.set_palette(move |_| {
                crate::themes::all()
                    .iter()
                    .find(|d| d.name == name)
                    .map(|d| { let f = d.build; f() })
                    .unwrap_or_else(Theme::dark)
            });
            cx.set_appearance_mode(match appearance {
                Appearance::Dark => theme::appearance::AppearanceMode::Dark,
                Appearance::Light => theme::appearance::AppearanceMode::Light,
            });
            self.theme_name = def.name;
            cx.notify();
        }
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
            .border_b_1()
            .border_color(theme.border_faint)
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
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.left_open = !this.left_open;
                            cx.notify();
                        })),
                    )
                    .when(self.left_open, |row| {
                        row.child(
                            view("view-files", glyph::Files, self.left_view == LeftView::Files)
                                .ml(px(12.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_in_left(LeftView::Files, cx)
                                })),
                        )
                        .child(
                            view(
                                "view-search",
                                glyph::Search,
                                self.left_view == LeftView::Search,
                            )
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
                    .child(self.tab_strip(theme, cx))
                    .child(
                        shell::icon(theme, painter, "tab-new-note", glyph::Plus, false)
                            .id("tab-new-note")
                            .on_click(cx.listener(|this, _, _, cx| this.add_note(cx))),
                    )
                    .child(shell::spacer())
                    .child(
                        shell::icon(theme, painter, "tab-list", glyph::ChevronDown, false)
                            .id("tab-list")
                            .on_click(cx.listener(|this, _, _, cx| this.cycle_tabs(cx))),
                    )
                    .child(titlebar::grip("notes-grip", &self.drag, window)),
            )
            .child(self.window_buttons(theme, window))
            .into_any_element()
    }

    /// The three caption buttons at the titlebar's trailing end, in dbdelve's
    /// shape: compact rounded chips, the last one red for close.
    fn window_buttons(&self, theme: &Theme, window: &Window) -> AnyElement {
        let controls = window.window_controls();
        let maximized = window.is_maximized();
        stack::row()
            .flex_none()
            .gap(px(4.0))
            .pr(px(4.0))
            .when(controls.minimize, |row| {
                row.child(
                    shell::caption_button(theme, "window-minimize", glyph::Minus, false)
                        .on_click(|_, window, _| window.minimize_window()),
                )
            })
            .when(controls.maximize, |row| {
                row.child(
                    shell::caption_button(
                        theme,
                        "window-maximize",
                        if maximized { glyph::Copy } else { glyph::Square },
                        false,
                    )
                    .on_click(|_, window, _| window.zoom_window()),
                )
            })
            .child(
                shell::caption_button(theme, "window-close", glyph::X, true)
                    .on_click(|_, window, _| window.remove_window()),
            )
            .into_any_element()
    }

    /// The tabs row, which *is* the window titlebar: it takes the pane's width
    /// and scrolls sideways once the tabs run out of room.
    fn tab_strip(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut items = Vec::new();
        for note in self.tabs.tabs() {
            let note = *note;
            let key = SharedString::from(format!("note-{note}"));
            let state = match self.tabs.active() == Some(&note) {
                true => tabs::State::Focused,
                false => tabs::State::Resting,
            };
            let close = tabs::close(
                theme,
                key.clone(),
                match state {
                    tabs::State::Focused => Close::Always,
                    _ => Close::OnHover,
                },
            )
            .on_click(cx.listener(move |this, _, _, cx| this.close(note, cx)));
            let mut label = Label::new(self.notes[note].title.clone());
            if self.dirty.contains(&note) {
                label = label.mark(Icon::glyph(glyph::Circle).solid());
            }
            let tab = tabs::tab(theme, key, label.with_close(close), state)
                .h(px(39.0))
                .on_click(cx.listener(move |this, _, _, cx| this.show(note, cx)));
            items.push((note, tab));
        }

        let bar = self
            .reorder
            .bar("bezel-note-tabs", &self.tabs, items)
            .on_reorder(cx.listener(|this, step: &tabs::Move, _, cx| {
                this.tabs.reorder(step.from, step.to);
                cx.notify();
            }));

        stack::row()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(7.0))
            .child(bar)
            .into_any_element()
    }

    fn ribbon(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let dark = matches!(theme.appearance, Appearance::Dark);
        let files = self.left_open && self.left_view == LeftView::Files;
        let search = self.left_open && self.left_view == LeftView::Search;
        let bookmarks = self.left_open && self.left_view == LeftView::Bookmarks;
        let outline = self.right_open && self.right_tab == RightTab::Outline;
        let backlinks = self.right_open && self.right_tab == RightTab::Backlinks;
        let painter = self.painter;

        let item = |id: &'static str, icon: &'static [u8], active: bool| {
            shell::icon(theme, painter, id, icon, active)
                .id(id)
                .w(px(34.0))
                .h(px(32.0))
        };

        shell::rail()
            .w(px(RIBBON_WIDTH))
            .h_full()
            .gap(px(3.0))
            .py(px(8.0))
            .bg(theme.sidebar_bg())
            .child(item("ribbon-files", glyph::Files, files).on_click(
                cx.listener(|this, _, _, cx| {
                    if this.left_open && this.left_view == LeftView::Files {
                        this.left_open = false;
                    } else {
                        this.left_open = true;
                        this.left_view = LeftView::Files;
                    }
                    cx.notify();
                }),
            ))
            .child(
                item("ribbon-search", glyph::Search, search)
                    .on_click(cx.listener(|this, _, window, cx| this.focus_search(window, cx))),
            )
            .child(
                item("ribbon-bookmarks", glyph::Bookmark, bookmarks).on_click(
                    cx.listener(|this, _, _, cx| this.show_in_left(LeftView::Bookmarks, cx)),
                ),
            )
            .child(
                item("ribbon-graph", glyph::GitGraph, false)
                    .on_click(cx.listener(|this, _, _, cx| this.show(0, cx))),
            )
            .child(
                item("ribbon-canvas", glyph::SquareDashed, false)
                    .on_click(cx.listener(|this, _, _, cx| this.show(2, cx))),
            )
            .child(item("ribbon-daily", glyph::CalendarDays, false).on_click(
                cx.listener(|this, _, _, cx| {
                    if let Some(note) = this.find_note("Daily note") {
                        this.show(note, cx);
                    }
                }),
            ))
            .child(
                item("ribbon-command", glyph::Command, false)
                    .on_click(cx.listener(|this, _, window, cx| this.focus_search(window, cx))),
            )
            .child(item("ribbon-outline", glyph::ListTree, outline).on_click(
                cx.listener(|this, _, _, cx| {
                    if this.right_open && this.right_tab == RightTab::Outline {
                        this.right_open = false;
                    } else {
                        this.show_in_right(RightTab::Outline, cx);
                    }
                    cx.notify();
                }),
            ))
            .child(item("ribbon-backlinks", glyph::Link2, backlinks).on_click(
                cx.listener(|this, _, _, cx| {
                    if this.right_open && this.right_tab == RightTab::Backlinks {
                        this.right_open = false;
                    } else {
                        this.show_in_right(RightTab::Backlinks, cx);
                    }
                    cx.notify();
                }),
            ))
            .child(
                item("ribbon-tags", glyph::Tag, false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_in_right(RightTab::Backlinks, cx)
                    })),
            )
            .child(shell::spacer())
            .child(
                item("ribbon-settings", glyph::Settings, false)
                    .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
            )
            .child(
                item("ribbon-help", glyph::CircleQuestionMark, false)
                    .on_click(cx.listener(|this, _, _, cx| this.show(0, cx))),
            )
            .child(
                item(
                    "ribbon-appearance",
                    if dark { glyph::Sun } else { glyph::Moon },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let next = match Theme::of(cx).appearance {
                        Appearance::Dark => Appearance::Light,
                        _ => Appearance::Dark,
                    };
                    cx.set_appearance_mode(match next {
                        Appearance::Dark => theme::appearance::AppearanceMode::Dark,
                        _ => theme::appearance::AppearanceMode::Light,
                    });
                    cx.notify();
                    let _ = this;
                })),
            )
            .into_any_element()
    }

    fn workspace(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        stack::row()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(0.0))
            .on_drag_move::<LeftDrag>(cx.listener(|this, event: &DragMoveEvent<LeftDrag>, _, cx| {
                let pointer = f32::from(event.event.position.x - event.bounds.origin.x);
                this.left_width = pointer.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                cx.notify();
            }))
            .on_drag_move::<RightDrag>(
                cx.listener(|this, event: &DragMoveEvent<RightDrag>, _, cx| {
                    let right = event.bounds.origin.x + event.bounds.size.width;
                    let pointer = f32::from(right - event.event.position.x);
                    this.right_width = pointer.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                    cx.notify();
                }),
            )
            .when(self.left_open, |row| {
                row.child(self.file_explorer(theme, window, cx)).child(
                    theme
                        .split_handle(
                            gpui::Axis::Horizontal,
                            SplitStyle::Line { dragging: false },
                        )
                        .id("left-divider")
                        .on_drag(LeftDrag, |_, _, _, cx| cx.new(|_| gpui::Empty)),
                )
            })
            .child(self.editor_area(theme, cx))
            .when(self.right_open, |row| {
                row.child(
                    theme
                        .split_handle(
                            gpui::Axis::Horizontal,
                            SplitStyle::Line { dragging: false },
                        )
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
            .px(px(15.0))
            .child(
                shell::icon(theme, painter, "sidebar-new-note", glyph::SquarePen, false)
                    .id("sidebar-new-note")
                    .on_click(cx.listener(|this, _, _, cx| this.add_note(cx))),
            )
            .child(
                shell::icon(theme, painter, "sidebar-new-folder", glyph::FolderPlus, false)
                    .id("sidebar-new-folder")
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
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sort_alpha = !this.sort_alpha;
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
                .on_click(cx.listener(|this, _, _, cx| {
                    this.expanded.clear();
                    cx.notify();
                })),
            )
            .child(
                shell::icon(theme, painter, "sidebar-close", glyph::X, false)
                    .id("sidebar-close")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.left_open = false;
                        cx.notify();
                    })),
            );

        let body = match self.left_view {
            LeftView::Files => self.files_tree(theme, window, cx),
            LeftView::Search => self.search_panel(theme, cx),
            LeftView::Bookmarks => self.bookmarks_panel(theme, cx),
        };

        shell::side_pane(theme)
            .w(px(self.left_width))
            .border_r_1()
            .border_color(theme.border_faint)
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn files_tree(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.tree_rows();
        let focused = self.tree_focus.is_focused(window);
        let active = self.active_note();
        let dirty = &self.dirty;

        stack::column()
            .flex_1()
            .min_h_0()
            .key_context(tree::KEY_CONTEXT)
            .track_focus(&self.tree_focus)
            .on_action(cx.listener(|this, _: &tree::SelectPrevious, _, cx| {
                this.tree_step(Direction::Up, cx)
            }))
            .on_action(cx.listener(|this, _: &tree::SelectNext, _, cx| {
                this.tree_step(Direction::Down, cx)
            }))
            .on_action(cx.listener(|this, _: &tree::Collapse, _, cx| {
                this.tree_step(Direction::Left, cx)
            }))
            .on_action(cx.listener(|this, _: &tree::Expand, _, cx| {
                this.tree_step(Direction::Right, cx)
            }))
            .child(
                scroll::pane("bezel-file-tree", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(
                        tree::tree().p(px(6.0)).children(
                            rows.iter().enumerate().map(|(index, entry)| {
                                let selected = match entry.kind {
                                    TreeKind::Note(note) => active == Some(note),
                                    TreeKind::Folder(_) => false,
                                };
                                let dirty = match entry.kind {
                                    TreeKind::Note(note) => dirty.contains(&note),
                                    TreeKind::Folder(_) => false,
                                };
                                let id = match entry.kind {
                                    TreeKind::Folder(folder) => ("folder", folder),
                                    TreeKind::Note(note) => ("note", note),
                                };
                                tree::tree_row(
                                    theme,
                                    &entry.row,
                                    RowSelection::new(selected, focused),
                                    index == self.tree_cursor,
                                )
                                .id(id)
                                .h(px(shell::TREE_ROW))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.tree_click(index, window, cx)
                                }))
                                .child(shell::line(entry.label.clone()))
                                .when(dirty, |row| {
                                    row.child(
                                        theme
                                            .icon(glyph::Circle)
                                            .size(px(6.0))
                                            .text_color(theme.text_faint),
                                    )
                                })
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn search_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let field = stack::column()
            .flex_none()
            .px(px(10.0))
            .pt(px(8.0))
            .pb(px(6.0))
            .child(self.search.clone());

        let matches = self.matching_notes();
        let body: AnyElement = if self.filter.trim().is_empty() {
            shell::hint(theme, "Search the titles and the text of every note.").into_any_element()
        } else if matches.is_empty() {
            theme
                .empty_state(glyph::Search, "No matches", "Try a different word.")
                .into_any_element()
        } else {
            stack::column()
                .gap(px(1.0))
                .children(matches.into_iter().map(|note| {
                    let folder = self.notes[note]
                        .folder
                        .map(|index| self.folders[index].name.clone())
                        .unwrap_or_else(|| "Vault root".into());
                    shell::item(theme, ("result", note))
                        .flex_col()
                        .gap(px(2.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .child(shell::text(
                            TextStyle::Callout,
                            theme.text_muted,
                            self.notes[note].title.clone(),
                        ))
                        .child(shell::text(TextStyle::Caption2, theme.text_faint, folder))
                        .on_click(cx.listener(move |this, _, _, cx| this.show(note, cx)))
                }))
                .into_any_element()
        };

        stack::column()
            .flex_1()
            .min_h_0()
            .child(field)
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

    fn bookmarks_panel(&self, theme: &Theme, _cx: &mut Context<Self>) -> AnyElement {
        stack::column()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .child(theme.empty_state(
                glyph::Bookmark,
                "No bookmarks",
                "Bookmarked notes and searches collect here.",
            ))
            .into_any_element()
    }

    fn editor_nav(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let back = self.history_at > 0;
        let forward = self.history_at + 1 < self.history.len();
        let source = self
            .active_open()
            .map(|open| open.editor.read(cx).mode() == Mode::Source)
            .unwrap_or(false);
        let painter = self.painter;

        shell::bar()
            .h(px(36.0))
            .gap(px(2.0))
            .px(px(8.0))
            .child(
                shell::icon(theme, painter, "history-back", glyph::ArrowLeft, back)
                    .id("history-back")
                    .when(back, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.back(cx)))
                    }),
            )
            .child(
                shell::icon(theme, painter, "history-forward", glyph::ArrowRight, forward)
                    .id("history-forward")
                    .when(forward, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.forward(cx)))
                    }),
            )
            .child(shell::spacer())
            .child(
                shell::icon(theme, painter, "tab-source", glyph::Code, source)
                    .id("tab-source")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_source(cx))),
            )
            .child(
                shell::icon(
                    theme,
                    painter,
                    "toggle-right",
                    glyph::PanelRight,
                    self.right_open,
                )
                .id("toggle-right")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.right_open = !this.right_open;
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    fn editor_area(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        shell::page(theme)
            .child(self.editor_nav(theme, cx))
            .child(match self.active_note().and_then(|note| self.open.get(&note)) {
                Some(open) => self.document(theme, open, cx),
                None => self.empty_state(theme, cx),
            })
            .into_any_element()
    }

    fn document(&self, theme: &Theme, open: &OpenNote, cx: &mut Context<Self>) -> AnyElement {
        let Some(_note) = self.active_note() else {
            return self.empty_state(theme, cx);
        };
        scroll::pane("bezel-note-body", Axes::Vertical)
            .flex_1()
            .min_h_0()
            .track_scroll(&open.scroll)
            .child(
                stack::column()
                    .w_full()
                    .max_w(px(730.0))
                    .mx_auto()
                    .px(px(34.0))
                    .pt(px(34.0))
                    .pb(px(180.0))
                    .child(open.editor.clone()),
            )
            .into_any_element()
    }

    fn empty_state(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        stack::column()
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(24.0))
            .child(theme.empty_state(
                glyph::FileText,
                "No note is open",
                "Pick a note in the sidebar, or start a new one.",
            ))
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
        let tabs_row = shell::bar()
            .h(px(38.0))
            .px(px(8.0))
            .child(
                theme
                    .tab_bar()
                    .flex_1()
                    .border_b_0()
                    .child(
                        theme
                            .tab("Outline", self.right_tab == RightTab::Outline)
                            .id("inspector-outline")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.right_tab = RightTab::Outline;
                                cx.notify();
                            })),
                    )
                    .child(
                        theme
                            .tab("Backlinks", self.right_tab == RightTab::Backlinks)
                            .id("inspector-backlinks")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.right_tab = RightTab::Backlinks;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                shell::icon(theme, painter, "inspector-close", glyph::X, false)
                    .id("inspector-close")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.right_open = false;
                        cx.notify();
                    })),
            );

        let body = match note {
            None => shell::hint(theme, "Open a note to see its outline.").into_any_element(),
            Some(note) => match self.right_tab {
                RightTab::Outline => self.outline_panel(note, theme, cx),
                RightTab::Backlinks => self.backlinks_panel(note, theme, cx),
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
                theme
                    .nav_row(
                        Some(Icon::glyph(glyph::FileText)),
                        self.notes[link].title.clone(),
                        RowSelection::None,
                        motion::Fade::new(self.painter, format!("backlink-{link}")),
                    )
                    .id(("backlink", link))
                    .h(px(28.0))
                    .on_click(cx.listener(move |this, _, _, cx| this.show(link, cx)))
            }))
            .into_any_element()
    }

    fn status_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.active_open();
        let source = open.map(|open| open.document.read(cx).source());
        let words = source
            .as_deref()
            .map(|source| source.split_whitespace().count())
            .unwrap_or(0);
        let chars = source
            .as_deref()
            .map(|source| source.chars().count())
            .unwrap_or(0);
        let backlinks = self
            .active_note()
            .map(|note| self.backlinks(note).len())
            .unwrap_or(0);
        let source_mode = open
            .map(|open| open.editor.read(cx).mode() == Mode::Source)
            .unwrap_or(false);
        let painter = self.painter;

        theme
            .status_bar()
            .px(px(10.0))
            .child(
                shell::item(theme, "status-vault")
                    .gap(px(5.0))
                    .px(px(3.0))
                    .child(
                        theme
                            .icon(glyph::Vault)
                            .size(px(12.0))
                            .text_color(theme.text_faint),
                    )
                    .child("Bezel vault")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.left_open = !this.left_open;
                        cx.notify();
                    })),
            )
            .child(
                shell::icon(theme, painter, "status-help", glyph::CircleQuestionMark, false)
                    .id("status-help")
                    .h(px(22.0))
                    .w(px(22.0))
                    .on_click(cx.listener(|this, _, _, cx| this.show(0, cx))),
            )
            .child(
                shell::icon(theme, painter, "status-appearance", glyph::Settings, false)
                    .id("status-appearance")
                    .h(px(22.0))
                    .w(px(22.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let next = match Theme::of(cx).appearance {
                            Appearance::Dark => Appearance::Light,
                            _ => Appearance::Dark,
                        };
                        cx.set_appearance_mode(match next {
                            Appearance::Dark => theme::appearance::AppearanceMode::Dark,
                            _ => theme::appearance::AppearanceMode::Light,
                        });
                        cx.notify();
                        let _ = this;
                    })),
            )
            .child(shell::spacer())
            .child(
                shell::item(theme, "status-backlinks")
                    .px(px(3.0))
                    .child(match backlinks {
                        0 => "No backlinks".to_string(),
                        1 => "1 backlink".to_string(),
                        n => format!("{n} backlinks"),
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_in_right(RightTab::Backlinks, cx)
                    })),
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
        if let Some(note) = self.pending_focus.take()
            && let Some(open) = self.open.get(&note)
        {
            let handle = open.editor.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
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
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_close_settings))
            .child(self.title_bar(&theme, window, cx))
            .child(
                stack::row()
                    .flex_1()
                    .min_h_0()
                    .gap(px(0.0))
                    .child(self.ribbon(&theme, cx))
                    .child(self.workspace(&theme, window, cx)),
            )
            .child(self.status_bar(&theme, cx));

        let mut frame = gpui::div().relative().size_full().child(ui::window::frame(root, window, cx));
        if self.settings.open {
            frame = frame.child(crate::settings::render(self, &theme, window, cx));
        }
        frame
    }
}
// ---- the vault -----------------------------------------------------------

fn vault() -> (Vec<Note>, Vec<Folder>) {
    let folders = vec![
        Folder {
            name: "Getting started".into(),
        },
        Folder {
            name: "Projects".into(),
        },
        Folder {
            name: "Daily".into(),
        },
    ];

    let notes = vec![
        Note {
            title: "Welcome".into(),
            folder: None,
            source: WELCOME.into(),
        },
        Note {
            title: "Keyboard shortcuts".into(),
            folder: None,
            source: SHORTCUTS.into(),
        },
        Note {
            title: "Sandbox".into(),
            folder: None,
            source: SANDBOX.into(),
        },
        Note {
            title: "Markdown syntax".into(),
            folder: Some(0),
            source: MARKDOWN.into(),
        },
        Note {
            title: "Linking notes".into(),
            folder: Some(0),
            source: LINKING.into(),
        },
        Note {
            title: "Roadmap".into(),
            folder: Some(1),
            source: ROADMAP.into(),
        },
        Note {
            title: "Meeting notes".into(),
            folder: Some(1),
            source: MEETING.into(),
        },
        Note {
            title: "Daily note".into(),
            folder: Some(2),
            source: DAILY.into(),
        },
    ];
    (notes, folders)
}

const WELCOME: &str = r#"# Welcome to Bezel Notes

A quiet place to think. This vault is the Obsidian-shaped shell around the
bezel markdown editor: the ribbon, the file explorer, the tabs and the
outline are the app's; everything inside the page is the editor's.

## Start here

- [[Markdown syntax]] — the block vocabulary this editor understands
- [[Linking notes]] — how a vault of notes hangs together
- [[Daily note]] — today's page, ready to fill

> [!TIP]
> Type `/` on an empty line for the block menu: headings, lists, tables,
> callouts and code fences are all one keystroke away.

## What is in this vault

| Folder | What it holds |
| --- | --- |
| Getting started | The two notes above |
| Projects | A roadmap and a meeting note |
| Daily | A page per day |

## Try this

- [x] Open a note from the sidebar
- [x] Drag a divider to resize a panel
- [ ] Type `/` and insert a callout
- [ ] Press `Ctrl+Shift+E` to see the markdown behind this page
"#;

const SHORTCUTS: &str = r#"# Keyboard shortcuts

| Chord | What it does |
| --- | --- |
| `Ctrl+Shift+N` | New note |
| `Ctrl+W` | Close the current tab |
| `Ctrl+O` | Quick switcher |
| `Ctrl+S` | Write the editor back to the vault |
| `Ctrl+Shift+E` | Live preview / source |
| `Ctrl+Shift+B` | Toggle the left sidebar |
| `Ctrl+Shift+R` | Toggle the right sidebar |

The editor keeps its own chords too — `Ctrl+B` for bold, `Ctrl+I` for italic
and `Ctrl+E` for inline code, while the caret is in the page.
"#;

const SANDBOX: &str = r#"# Sandbox

Somewhere to type without meaning to keep it.

## A heading

A paragraph with **bold**, _italic_, ~~struck~~ and `inline code`. A [link](https://crabtalk.ai)
works too.

1. First
2. Second
3. Third

- [ ] A task
- [x] A finished task

> A quote, and a paragraph under it.

```rust
fn main() {
    println!("hello from a fence");
}
```
"#;

const MARKDOWN: &str = r#"# Markdown syntax

The editor reads the same GFM a save would write, so nothing on this page is a
preview of something else.

## Blocks

- Headings, one through six
- Bullets and ordered lists
- Task lists with a checkbox
- Quotes, and GitHub's five alerts
- Tables, rules, pictures and fences

## Marks

Select a word and the toolbar appears. **Bold**, _italic_, ~~strike~~ and
`code` are one press each, and the chord does the same call underneath.

## Fences

A fence the app knows how to paint is a block of its own; put the caret in it
to get the source back.

```chart
write: 24
think: 31
edit: 18
```

## Alerts

> [!NOTE]
> A note is the quiet one.

> [!WARNING]
> A warning says what happens if you keep going.
"#;

const LINKING: &str = r#"# Linking notes

A vault is a graph, and a link is an edge. Writing `[[Welcome]]` is enough for
the backlinks panel to find this note from there.

## Backlinks

Open [[Welcome]] and the right sidebar should list this note under
**Backlinks**. The panel reads the vault, not a separate index.

## Folders

Folders are only a way to find a note in the sidebar. A link works across
folders without a path.

## Tags

A `#tag` is just text here — Obsidian's tag pane would be the app's next
panel, not the editor's.
"#;

const ROADMAP: &str = r#"# Roadmap

## Now

- [x] Window chrome the app paints itself
- [x] File explorer with folders
- [x] Tabs that reorder and close
- [x] Outline and backlinks
- [ ] Settings, and a real vault on disk

## Next

- [ ] A command palette
- [ ] Graph view
- [ ] Search across the vault

See [[Welcome]] for the tour.
"#;

const MEETING: &str = r#"# Meeting notes

**Attendees:** everyone who opened the vault.

## Agenda

1. The shell: ribbon, explorer, tabs, inspector
2. The page: the markdown editor itself
3. What a save means

## Decisions

- The sidebar is the app's; the document stays the editor's.
- Panels resize from their dividers.
- Nothing is written to disk until the vault learns how.

## Actions

- [ ] Try the quick switcher
- [ ] Resize both sidebars
- [ ] Close every tab and start again
"#;

const DAILY: &str = r#"# Daily note

## Morning

- [ ] Read the [[Welcome]] note
- [ ] Pick one thing to finish

## Notes

The day is a page like any other. Delete what does not matter.

## Evening

What actually happened?
"#;
