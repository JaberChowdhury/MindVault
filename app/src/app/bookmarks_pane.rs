//! `NotesApp` methods: Bookmarks++ panel and actions.
//!
//! The store itself (targets, groups, migration, reorder) is pure
//! logic in `crate::bookmarks`; this module is the host half: creating
//! bookmarks from the editor/search/explorer/tabs, painting the panel
//! with Bezel primitives, context menus (rename / move / remove), and
//! click-to-jump for every target kind. Every mutation persists
//! write-through via `persist_state` (per-vault `.mindvault/state.json`).

use super::*;
use crate::bookmarks::{Bookmark, BookmarkNode, BookmarkTarget};

/// Key context for the inline bookmark rename field (Enter commits,
/// Escape cancels — see `NotesApp::init` bindings).
pub(super) const BOOKMARK_RENAME_CONTEXT: &str = "MindVaultBookmarkRename";

/// Which bookmark row a context menu is open for, plus the move-to
/// submenu's group ids snapshotted when the menu was built (so a
/// choice still names the group the user saw).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BookmarkMenuKey {
    pub(super) id: String,
    pub(super) move_targets: Vec<Option<String>>,
}

/// Inline rename in progress for one bookmark or group.
pub(super) struct BookmarkRename {
    pub(super) id: String,
    pub(super) field: Entity<TextField>,
}

impl NotesApp {
    // ---- store plumbing ---------------------------------------------------

    /// Rebuild the legacy note-id bookmark set from the store, so the
    /// explorer/editor "bookmarked" marks always match it. Broken
    /// file bookmarks (note deleted) stay in the store, unmarked.
    pub(super) fn sync_bookmarked_set(&mut self) {
        let paths: HashSet<PathBuf> = self
            .bookmarks
            .file_paths()
            .iter()
            .map(|path| self.bookmark_abs_path(path))
            .collect();
        self.bookmarked = self
            .notes
            .iter()
            .filter(|note| note.path.as_ref().is_some_and(|path| paths.contains(path)))
            .map(|note| note.id)
            .collect();
    }

    /// After any store mutation: sync marks, persist write-through.
    pub(super) fn bookmarks_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_bookmarked_set();
        self.persist_state(cx);
        cx.notify();
    }

    /// Vault-relative spelling of an absolute vault path, for storage.
    pub(super) fn bookmark_rel_path(&self, path: &Path) -> String {
        match self.vault_path.as_deref() {
            Some(vault) => crate::vault_config::relativize(vault, path),
            None => path.to_string_lossy().to_string(),
        }
    }

    fn bookmark_abs_path(&self, stored: &str) -> PathBuf {
        match self.vault_path.as_deref() {
            Some(vault) => crate::vault_config::resolve_stored_path(vault, stored),
            None => PathBuf::from(stored),
        }
    }

    /// A note/folder was renamed or moved: bookmarks naming it (or
    /// anything under it) follow instead of breaking.
    pub(super) fn bookmarks_rewritten(&mut self, from: &Path, to: &Path) {
        let from = self.bookmark_rel_path(from);
        let to = self.bookmark_rel_path(to);
        self.bookmarks.rewrite_path(&from, &to);
        self.sync_bookmarked_set();
    }

    fn add_bookmark(&mut self, target: BookmarkTarget, cx: &mut Context<Self>) {
        let label = target.default_title();
        let already = self
            .bookmarks
            .iter()
            .any(|bookmark| bookmark.target == target);
        match self.bookmarks.add(target) {
            Some(_) if already => {
                self.show_notice(format!("Already bookmarked: {label}"), cx);
            }
            Some(_) => {
                self.bookmarks_changed(cx);
                self.show_notice(format!("Bookmarked {label}"), cx);
            }
            None => self.show_notice("Nothing to bookmark there", cx),
        }
    }

    // ---- creating bookmarks ------------------------------------------------

    /// Toggle the file bookmark for a note (explorer/editor menus and
    /// the `toggle-bookmark` command). Notes without a file yet cannot
    /// be bookmarked — the store names paths, honestly.
    pub(super) fn toggle_bookmark(&mut self, note: usize, cx: &mut Context<Self>) {
        let Some(path) = self.note_path(note) else {
            self.show_notice("Save the note to a file before bookmarking it", cx);
            return;
        };
        let rel = self.bookmark_rel_path(&path);
        let now = self.bookmarks.toggle_file(&rel);
        let title = self.note_title(note);
        self.bookmarks_changed(cx);
        self.show_notice(
            if now {
                format!("Bookmarked {title}")
            } else {
                format!("Removed bookmark for {title}")
            },
            cx,
        );
    }

    pub(super) fn bookmark_attachment(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(path) = self.attachments.get(index).map(|a| a.path.clone()) else {
            return;
        };
        let rel = self.bookmark_rel_path(&path);
        if self.bookmarks.contains_file(&rel) {
            let existing = self
                .bookmarks
                .iter()
                .find(|b| b.target == BookmarkTarget::File { path: rel.clone() })
                .map(|b| b.id);
            if let Some(existing) = existing {
                self.bookmarks.remove(&existing);
            }
            self.bookmarks_changed(cx);
            self.show_notice("Removed bookmark", cx);
        } else {
            self.add_bookmark(BookmarkTarget::File { path: rel }, cx);
        }
    }

    pub(super) fn bookmark_folder(&mut self, folder: usize, cx: &mut Context<Self>) {
        let Some(path) = self.folders.get(folder).and_then(|f| f.path.clone()) else {
            self.show_notice("That folder has no path to bookmark", cx);
            return;
        };
        let rel = self.bookmark_rel_path(&path);
        let label = BookmarkTarget::Folder { path: rel.clone() }.default_title();
        let now = self
            .bookmarks
            .toggle_target(BookmarkTarget::Folder { path: rel });
        self.bookmarks_changed(cx);
        self.show_notice(
            if now {
                format!("Bookmarked folder {label}")
            } else {
                format!("Removed bookmark for folder {label}")
            },
            cx,
        );
    }

    /// Bookmark the active note's folder (command; explorer folders
    /// bookmark themselves from their context menu).
    pub(super) fn bookmark_active_folder(&mut self, cx: &mut Context<Self>) {
        let folder = self
            .active_note()
            .and_then(|note| self.notes.get(note))
            .and_then(|note| note.folder);
        match folder {
            Some(folder) => self.bookmark_folder(folder, cx),
            None => self.show_notice("The active note is at the vault root", cx),
        }
    }

    /// Bookmark the heading at or above the caret in the active note.
    pub(super) fn bookmark_active_heading(&mut self, cx: &mut Context<Self>) {
        let Some((note, path, heading)) = self.active_heading_target(cx) else {
            self.show_notice("Put the caret under a heading first", cx);
            return;
        };
        let _ = note;
        self.add_bookmark(BookmarkTarget::Heading { path, heading }, cx);
    }

    /// The block the caret is in, in either editor mode (source mode
    /// parks the caret at a byte offset in one big text).
    fn caret_block(open: &OpenNote, cx: &App) -> usize {
        let editor = open.editor.read(cx);
        let head = editor.selection().head;
        match editor.mode() {
            Mode::Blocks => head.block,
            Mode::Source | Mode::LivePreview => {
                let source = open.document.read(cx).source();
                let marks = <App as markdown::AppExt>::marks(cx);
                markdown::parse_at(&source, head.offset.min(source.len()), &marks)
                    .1
                    .block
            }
        }
    }

    fn active_heading_target(&self, cx: &App) -> Option<(usize, String, String)> {
        let note = self.active_note()?;
        let path = self.bookmark_rel_path(&self.note_path(note)?);
        let open = self.open.get(&note)?;
        let caret_block = Self::caret_block(open, cx);
        let heading = self
            .outline(note, cx)
            .into_iter()
            .rfind(|(block, _, _)| *block <= caret_block)
            .map(|(_, _, text)| text)?;
        Some((note, path, heading))
    }

    /// Bookmark a specific heading (outline row button).
    pub(super) fn bookmark_heading(&mut self, note: usize, heading: &str, cx: &mut Context<Self>) {
        let Some(path) = self.note_path(note) else {
            self.show_notice("Save the note to a file before bookmarking it", cx);
            return;
        };
        let path = self.bookmark_rel_path(&path);
        self.add_bookmark(
            BookmarkTarget::Heading {
                path,
                heading: heading.to_string(),
            },
            cx,
        );
    }

    /// Bookmark the block at the caret. A block that already carries a
    /// `^id` (or is anchored by a lone `^id` after it) bookmarks that
    /// id; otherwise a fresh id is appended to the block — Obsidian's
    /// behaviour — as one undoable edit, then bookmarked.
    pub(super) fn bookmark_active_block(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let Some(path) = self.note_path(note) else {
            self.show_notice("Save the note to a file before bookmarking it", cx);
            return;
        };
        let rel = self.bookmark_rel_path(&path);
        let Some(open) = self.open.get(&note) else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let caret_block = Self::caret_block(open, cx);
        let (existing_id, block_text, all_ids) = {
            let document = open.document.read(cx);
            let doc = document.doc();
            let Some(block) = doc.blocks.get(caret_block) else {
                self.show_notice("Put the caret in a block first", cx);
                return;
            };
            let anchored = block.block_id().map(str::to_string).or_else(|| {
                doc.blocks
                    .get(caret_block + 1)
                    .and_then(|next| next.block_id())
                    .filter(|_| {
                        matches!(
                            doc.blocks.get(caret_block + 1).map(|b| &b.kind),
                            Some(markdown::BlockKind::Paragraph(text))
                                if text.text.trim().starts_with('^')
                        )
                    })
                    .map(str::to_string)
            });
            let text = block.text_at(Part::Body).map(|text| {
                (
                    text.text.clone(),
                    matches!(
                        block.kind,
                        markdown::BlockKind::Paragraph(_)
                            | markdown::BlockKind::Heading { .. }
                            | markdown::BlockKind::Bullet(_)
                            | markdown::BlockKind::Ordered { .. }
                            | markdown::BlockKind::Task { .. }
                    ),
                )
            });
            let all_ids: Vec<String> = doc
                .blocks
                .iter()
                .filter_map(|block| block.block_id().map(str::to_string))
                .collect();
            (anchored, text, all_ids)
        };
        if let Some(block_id) = existing_id {
            self.add_bookmark(
                BookmarkTarget::Block {
                    path: rel,
                    block_id,
                },
                cx,
            );
            return;
        }
        let Some((text, anchorable)) = block_text else {
            self.show_notice(
                "Put the caret in a paragraph, heading or list item to bookmark its block",
                cx,
            );
            return;
        };
        if !anchorable || text.trim().is_empty() {
            self.show_notice(
                "Put the caret in a paragraph, heading or list item to bookmark its block",
                cx,
            );
            return;
        }
        let block_id = crate::bookmarks::generate_block_id(&text, &all_ids);
        // Append ` ^id` at the end of the block through the normal
        // insert path: one undo step, note marked dirty like a typed
        // edit. The caret is restored to where it was.
        let editor = open.editor.clone();
        let selection = editor.read(cx).selection();
        let end = text.trim_end().len();
        if editor.read(cx).mode().is_text_buffer() {
            // Source mode: append at the end of the caret's line.
            let source = open.document.read(cx).source();
            let offset = selection.head.offset.min(source.len());
            let line_end = source[offset..]
                .find('\n')
                .map(|at| offset + at)
                .unwrap_or(source.len());
            editor.update(cx, |editor, cx| {
                editor.select(Selection::at(Cursor::new(0, Part::Code, line_end)), cx);
            });
        } else {
            editor.update(cx, |editor, cx| {
                editor.select(Selection::at(Cursor::new(caret_block, Part::Body, end)), cx);
            });
        }
        let insert = format!(" ^{block_id}");
        let insert_len = insert.len();
        self.insert_text_at_caret(&insert, insert_len..insert_len, cx);
        editor.update(cx, |editor, cx| editor.select(selection, cx));
        self.add_bookmark(
            BookmarkTarget::Block {
                path: rel,
                block_id,
            },
            cx,
        );
    }

    /// Bookmark the current search query (search pane button/command).
    pub(super) fn bookmark_current_search(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.trim().to_string();
        if query.is_empty() {
            self.show_notice("Type a search first, then bookmark it", cx);
            return;
        }
        self.add_bookmark(BookmarkTarget::Search { query }, cx);
    }

    /// "Bookmark N tabs": every open tab in the focused pane, in tab
    /// order, skipping notes already bookmarked.
    pub(super) fn bookmark_all_tabs(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<String> = self
            .tabs
            .tabs()
            .iter()
            .filter_map(|id| self.note_index(*id))
            .filter_map(|note| self.note_path(note))
            .map(|path| self.bookmark_rel_path(&path))
            .collect();
        if paths.is_empty() {
            self.show_notice("No open tabs to bookmark", cx);
            return;
        }
        let mut added = 0usize;
        for path in &paths {
            if !self.bookmarks.contains_file(path)
                && self
                    .bookmarks
                    .add(BookmarkTarget::File { path: path.clone() })
                    .is_some()
            {
                added += 1;
            }
        }
        self.bookmarks_changed(cx);
        self.show_notice(
            match added {
                0 => "All open tabs are already bookmarked".to_string(),
                1 => "Bookmarked 1 tab".to_string(),
                n => format!("Bookmarked {n} tabs"),
            },
            cx,
        );
    }

    pub(super) fn new_bookmark_group(&mut self, cx: &mut Context<Self>) {
        let id = self.bookmarks.create_group(None);
        self.left_open = true;
        self.left_view = LeftView::Bookmarks;
        self.bookmarks_changed(cx);
        self.start_bookmark_rename(&id, cx);
    }

    // ---- opening ------------------------------------------------------------

    /// Why a target cannot be opened right now, if it cannot. `None`
    /// means it resolves (or cannot be proven broken yet, e.g. the
    /// index is still building — never claim broken on a guess).
    pub(super) fn bookmark_broken_reason(&self, target: &BookmarkTarget) -> Option<&'static str> {
        match target {
            BookmarkTarget::Search { .. } | BookmarkTarget::Url { .. } => None,
            BookmarkTarget::Folder { path } => {
                let abs = self.bookmark_abs_path(path);
                let known = self
                    .folders
                    .iter()
                    .any(|folder| folder.path.as_deref() == Some(abs.as_path()));
                (!known && !abs.is_dir()).then_some("Folder missing")
            }
            BookmarkTarget::File { path } => {
                let abs = self.bookmark_abs_path(path);
                let known = self.note_index_for_path(&abs).is_some()
                    || self.attachments.iter().any(|a| a.path == abs);
                (!known && !abs.is_file()).then_some("File missing")
            }
            BookmarkTarget::Heading { path, heading } => {
                let abs = self.bookmark_abs_path(path);
                let Some(note) = self.note_index_for_path(&abs) else {
                    return Some("File missing");
                };
                let _ = note;
                match self.index.get(&abs) {
                    Some(entry)
                        if !entry.headings.iter().any(|(_, text)| {
                            text.eq_ignore_ascii_case(heading)
                                || markdown::doc::slug(text) == markdown::doc::slug(heading)
                        }) =>
                    {
                        Some("Heading missing")
                    }
                    _ => None,
                }
            }
            BookmarkTarget::Block { path, block_id } => {
                let abs = self.bookmark_abs_path(path);
                if self.note_index_for_path(&abs).is_none() {
                    return Some("File missing");
                }
                match self.index.get(&abs) {
                    Some(entry) if !entry.block_ids.iter().any(|id| id == block_id) => {
                        Some("Block missing")
                    }
                    _ => None,
                }
            }
        }
    }

    /// Click a bookmark: jump to its target, or say honestly why not.
    pub(super) fn open_bookmark(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bookmark) = self.bookmarks.find(id) else {
            return;
        };
        if let Some(reason) = self.bookmark_broken_reason(&bookmark.target) {
            self.show_notice(
                format!(
                    "{}: {} ({})",
                    reason,
                    bookmark.display_title(),
                    bookmark.target.subtitle()
                ),
                cx,
            );
            return;
        }
        match &bookmark.target {
            BookmarkTarget::File { path } => {
                let abs = self.bookmark_abs_path(path);
                if let Some(note) = self.note_index_for_path(&abs) {
                    self.show(note, cx);
                } else if let Some(index) = self.attachments.iter().position(|a| a.path == abs) {
                    self.open_attachment(index, cx);
                } else if abs.is_file() {
                    self.open_path_in_default_app(&abs, cx);
                } else {
                    self.show_notice(format!("File missing: {path}"), cx);
                }
            }
            BookmarkTarget::Heading { path, heading } => {
                let abs = self.bookmark_abs_path(path);
                if let Some(note) = self.note_index_for_path(&abs) {
                    self.show(note, cx);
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
                }
            }
            BookmarkTarget::Block { path, block_id } => {
                let abs = self.bookmark_abs_path(path);
                if let Some(note) = self.note_index_for_path(&abs) {
                    self.show(note, cx);
                    let found = self
                        .open
                        .get(&note)
                        .and_then(|open| open.document.read(cx).doc().block_index_for_id(block_id));
                    match found {
                        Some(block) => self.jump_to(block, window, cx),
                        None => self.show_notice(
                            format!("No block ^{block_id} in {}", self.note_title(note)),
                            cx,
                        ),
                    }
                }
            }
            BookmarkTarget::Search { query } => {
                let query = query.clone();
                self.filter = query.clone();
                self.search_cursor = 0;
                self.search
                    .update(cx, |field, cx| field.set_content(query, cx));
                self.focus_search(window, cx);
            }
            BookmarkTarget::Url { url } => {
                let url = url.clone();
                self.open_web_viewer(Some(url), window, cx);
            }
            BookmarkTarget::Folder { path } => {
                let abs = self.bookmark_abs_path(path);
                self.left_open = true;
                self.left_view = LeftView::Files;
                if let Some(folder) = self
                    .folders
                    .iter()
                    .position(|f| f.path.as_deref() == Some(abs.as_path()))
                {
                    // Expand ancestors and the folder itself, then put
                    // the explorer cursor on it.
                    let mut current = Some(folder);
                    while let Some(f) = current {
                        self.expanded.insert(f);
                        current = self.folders.get(f).and_then(|f| f.parent);
                    }
                    let rows = self.tree_rows();
                    if let Some(index) = rows
                        .iter()
                        .position(|r| matches!(r.kind, TreeKind::Folder(f) if f == folder))
                    {
                        self.tree_cursor = index;
                    }
                }
                self.persist_state(cx);
                cx.notify();
            }
        }
    }

    // ---- rename -------------------------------------------------------------

    pub(super) fn start_bookmark_rename(&mut self, id: &str, cx: &mut Context<Self>) {
        let current = match self.bookmarks.find_node(id) {
            Some(node) => node.display_title(),
            None => match self.bookmarks.find(id) {
                Some(bookmark) => bookmark.display_title(),
                None => return,
            },
        };
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx)
                .with_placeholder("Bookmark name")
                .with_key_context(BOOKMARK_RENAME_CONTEXT);
            field.set_content(current, cx);
            field
        });
        self.bookmark_rename = Some(BookmarkRename {
            id: id.to_string(),
            field,
        });
        self.bookmark_focus_next = true;
        cx.notify();
    }

    pub(super) fn commit_bookmark_rename(&mut self, cx: &mut Context<Self>) {
        let Some(rename) = self.bookmark_rename.take() else {
            return;
        };
        let title = rename.field.read(cx).content().to_string();
        if self.bookmarks.rename(&rename.id, &title) {
            self.bookmarks_changed(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn cancel_bookmark_rename(&mut self, cx: &mut Context<Self>) {
        if self.bookmark_rename.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn commit_bookmark_rename_action(
        &mut self,
        _: &CommitBookmarkRename,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_bookmark_rename(cx);
    }

    pub(super) fn cancel_bookmark_rename_action(
        &mut self,
        _: &CancelBookmarkRename,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_bookmark_rename(cx);
    }

    // ---- context menus --------------------------------------------------------

    fn bookmark_menu_key(&self, id: &str) -> BookmarkMenuKey {
        let mut move_targets: Vec<Option<String>> = vec![None];
        move_targets.extend(self.bookmarks.groups().into_iter().map(|(id, _)| Some(id)));
        move_targets.push(None); // trailing "New group…" sentinel row
        BookmarkMenuKey {
            id: id.to_string(),
            move_targets,
        }
    }

    pub(super) fn bookmark_menu_items(&self, key: &BookmarkMenuKey) -> Vec<menu::Item> {
        let is_group = self
            .bookmarks
            .find_node(&key.id)
            .is_some_and(BookmarkNode::is_group);
        if is_group {
            let collapsed = self
                .bookmarks
                .find_node(&key.id)
                .is_some_and(|node| node.collapsed);
            return vec![
                menu::Item::action("Rename group…").with_icon(glyph::Pencil),
                menu::Item::action(if collapsed { "Expand" } else { "Collapse" }).with_icon(
                    if collapsed {
                        glyph::ChevronRight
                    } else {
                        glyph::ChevronDown
                    },
                ),
                menu::Item::Separator,
                menu::Item::action("Move up").with_icon(glyph::ArrowUp),
                menu::Item::action("Move down").with_icon(glyph::ArrowDown),
                menu::Item::Separator,
                menu::Item::action("Delete group (keep bookmarks)")
                    .with_icon(glyph::Trash)
                    .danger(),
            ];
        }
        let current_group = self.bookmarks.group_of(&key.id);
        let mut move_items: Vec<menu::Item> = Vec::new();
        for target in &key.move_targets {
            match target {
                None if move_items.is_empty() => {
                    move_items.push(
                        menu::Item::action("Bookmarks (root)")
                            .with_icon(glyph::Bookmark)
                            .checked(current_group.is_none()),
                    );
                }
                None => {
                    move_items.push(menu::Item::Separator);
                    move_items.push(menu::Item::action("New group…").with_icon(glyph::FolderPlus));
                }
                Some(group_id) => {
                    let title = self
                        .bookmarks
                        .find_node(group_id)
                        .map(BookmarkNode::display_title)
                        .unwrap_or_else(|| "Group".to_string());
                    move_items.push(
                        menu::Item::action(title)
                            .with_icon(glyph::Folder)
                            .checked(current_group.as_deref() == Some(group_id.as_str())),
                    );
                }
            }
        }
        vec![
            menu::Item::action("Open").with_icon(glyph::ArrowRight),
            menu::Item::action("Rename…").with_icon(glyph::Pencil),
            menu::Item::Separator,
            menu::Item::action("Move up").with_icon(glyph::ArrowUp),
            menu::Item::action("Move down").with_icon(glyph::ArrowDown),
            menu::Item::submenu("Move to group", move_items).with_icon(glyph::FolderInput),
            menu::Item::Separator,
            menu::Item::action("Remove bookmark")
                .with_icon(glyph::Trash)
                .danger(),
        ]
    }

    pub(super) fn handle_bookmark_menu(
        &mut self,
        key: &BookmarkMenuKey,
        path: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(&index) = path.first() else {
            return;
        };
        let id = key.id.clone();
        let is_group = self
            .bookmarks
            .find_node(&id)
            .is_some_and(BookmarkNode::is_group);
        if is_group {
            match index {
                0 => self.start_bookmark_rename(&id, cx),
                1 => {
                    self.bookmarks.toggle_collapsed(&id);
                    self.bookmarks_changed(cx);
                }
                3 => {
                    self.bookmarks.move_step(&id, true);
                    self.bookmarks_changed(cx);
                }
                4 => {
                    self.bookmarks.move_step(&id, false);
                    self.bookmarks_changed(cx);
                }
                6 => {
                    self.bookmarks.remove(&id);
                    self.bookmarks_changed(cx);
                    self.show_notice("Group deleted; its bookmarks moved to the root", cx);
                }
                _ => {}
            }
            return;
        }
        match index {
            0 => self.open_bookmark(&id, window, cx),
            1 => self.start_bookmark_rename(&id, cx),
            3 => {
                self.bookmarks.move_step(&id, true);
                self.bookmarks_changed(cx);
            }
            4 => {
                self.bookmarks.move_step(&id, false);
                self.bookmarks_changed(cx);
            }
            5 => {
                // Submenu rows: root, groups…, separator, New group…
                // (the separator is not choosable, so the last row's
                // index is move_targets.len()).
                let Some(&child) = path.get(1) else {
                    return;
                };
                if child >= key.move_targets.len() {
                    let group = self.bookmarks.create_group(None);
                    self.bookmarks.move_to_group(&id, Some(&group));
                    self.bookmarks_changed(cx);
                    self.start_bookmark_rename(&group, cx);
                } else if let Some(target) = key.move_targets.get(child) {
                    self.bookmarks.move_to_group(&id, target.as_deref());
                    self.bookmarks_changed(cx);
                }
            }
            7 => {
                self.bookmarks.remove(&id);
                self.bookmarks_changed(cx);
                self.show_notice("Bookmark removed", cx);
            }
            _ => {}
        }
    }

    fn open_bookmark_menu(
        &mut self,
        id: &str,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = self.bookmark_menu_key(id);
        let items = self.bookmark_menu_items(&key);
        let handler_key = key.clone();
        self.bookmarks_menu.open(
            key,
            place,
            items,
            move |this, path, window, cx| {
                this.handle_bookmark_menu(&handler_key, path, window, cx);
            },
            window,
            cx,
        );
    }

    // ---- panel ----------------------------------------------------------------

    fn bookmark_icon(target: &BookmarkTarget) -> &'static [u8] {
        match target {
            BookmarkTarget::File { .. } => glyph::FileText,
            BookmarkTarget::Heading { .. } => glyph::ListTree,
            BookmarkTarget::Block { .. } => glyph::Link2,
            BookmarkTarget::Search { .. } => glyph::Search,
            BookmarkTarget::Folder { .. } => glyph::Folder,
            BookmarkTarget::Url { .. } => glyph::Globe,
        }
    }

    fn bookmark_row(
        &self,
        theme: &Theme,
        bookmark: &Bookmark,
        grouped: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(rename) = &self.bookmark_rename
            && rename.id == bookmark.id
        {
            return stack::row()
                .gap(px(theme::layout::space_6()))
                .px(px(theme::layout::space_8()))
                .py(px(theme::layout::space_4()))
                .when(grouped, |row| row.pl(px(theme::layout::space_26())))
                .child(rename.field.clone())
                .into_any_element();
        }
        let broken = self.bookmark_broken_reason(&bookmark.target);
        let id = bookmark.id.clone();
        let menu_id = id.clone();
        // A web bookmark shows its fetched page title once the
        // preview cache has it (the host until then); a user rename
        // still wins.
        let title = match &bookmark.target {
            BookmarkTarget::Url { url } if bookmark.title.is_none() => self
                .web_bookmark_title(url)
                .unwrap_or_else(|| bookmark.display_title()),
            BookmarkTarget::File { .. }
            | BookmarkTarget::Heading { .. }
            | BookmarkTarget::Block { .. }
            | BookmarkTarget::Search { .. }
            | BookmarkTarget::Folder { .. }
            | BookmarkTarget::Url { .. } => bookmark.display_title(),
        };
        let subtitle = match broken {
            Some(reason) => format!("{reason} · {}", bookmark.target.subtitle()),
            None => format!(
                "{} · {}",
                bookmark.target.kind_label(),
                bookmark.target.subtitle()
            ),
        };
        let row = shell::item(theme, SharedString::from(format!("bookmark-{id}")))
            .h(px(theme::layout::HEIGHT_42))
            .gap(px(theme::layout::space_8()))
            .px(px(theme::layout::space_8()))
            .when(grouped, |row| row.pl(px(theme::layout::space_26())))
            .tooltip({
                let tip = format!("{title}\n{subtitle}");
                move |window, cx| Tooltip::text(tip.clone(), window, cx)
            })
            .on_secondary_press(cx.listener(
                move |this, position: &Point<gpui::Pixels>, window, cx| {
                    this.open_bookmark_menu(&menu_id, Place::At(*position), window, cx);
                },
            ))
            .on_click(cx.listener(move |this, _, window, cx| this.open_bookmark(&id, window, cx)))
            .child(
                theme
                    .icon(Self::bookmark_icon(&bookmark.target))
                    .size(crate::ui_tokens::icon_15())
                    .text_color(if broken.is_some() {
                        theme.warning
                    } else {
                        theme.text_muted
                    }),
            )
            .child(
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(theme::layout::space_1()))
                    .child(
                        gpui::div()
                            .truncate()
                            .text_color(if broken.is_some() {
                                theme.text_faint
                            } else {
                                theme.text
                            })
                            .child(title),
                    )
                    .child(
                        gpui::div()
                            .truncate()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(if broken.is_some() {
                                theme.warning
                            } else {
                                theme.text_faint
                            })
                            .child(subtitle),
                    ),
            )
            .when(broken.is_some(), |row| {
                row.child(
                    theme
                        .icon(glyph::TriangleAlert)
                        .size(crate::ui_tokens::icon_13())
                        .text_color(theme.warning),
                )
            })
            .child(self.bookmark_row_menu_button(theme, &bookmark.id, cx));
        let key = self.bookmark_menu_key(&bookmark.id);
        row.children(self.bookmarks_menu.render_for(
            &key,
            SharedString::from(format!("bookmark-menu-{}", bookmark.id)),
            |this| &mut this.bookmarks_menu,
            window,
            cx,
        ))
        .into_any_element()
    }

    fn bookmark_row_menu_button(
        &self,
        theme: &Theme,
        id: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = id.to_string();
        shell::icon(
            theme,
            self.painter,
            SharedString::from(format!("bookmark-menu-btn-{id}")),
            glyph::Ellipsis,
            false,
        )
        .id(SharedString::from(format!("bookmark-menu-btn-{id}")))
        .w(px(theme::layout::WIDTH_24))
        .h(px(theme::layout::HEIGHT_24))
        .tooltip(|window, cx| Tooltip::text("Bookmark actions", window, cx))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.open_bookmark_menu(&id, Place::BelowEnd, window, cx);
        }))
        .into_any_element()
    }

    pub(super) fn bookmarks_panel(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let painter = self.painter;
        let toolbar = shell::bar()
            .h(px(theme::layout::HEIGHT_36))
            .gap(px(theme::layout::space_2()))
            .px(px(theme::layout::space_10()))
            .child(
                shell::text(
                    TextStyle::Callout,
                    theme.text_muted,
                    format!("{} bookmarks", self.bookmarks.count()),
                )
                .flex_1(),
            )
            .child(
                shell::icon(
                    theme,
                    painter,
                    "bookmarks-new-group",
                    glyph::FolderPlus,
                    false,
                )
                .id("bookmarks-new-group")
                .tooltip(shell::command_tip(
                    "New bookmark group",
                    "new-bookmark-group",
                    &self.hotkey_overrides,
                ))
                .on_click(cx.listener(|this, _, _, cx| this.new_bookmark_group(cx))),
            )
            .child(
                shell::icon(theme, painter, "bookmarks-add-file", glyph::Bookmark, false)
                    .id("bookmarks-add-file")
                    .tooltip(shell::command_tip(
                        "Bookmark active file",
                        "toggle-bookmark",
                        &self.hotkey_overrides,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_active_note(cx, |this, note, cx| this.toggle_bookmark(note, cx))
                    })),
            )
            .child(
                shell::icon(theme, painter, "bookmarks-add-search", glyph::Search, false)
                    .id("bookmarks-add-search")
                    .tooltip(shell::command_tip(
                        "Bookmark current search",
                        "bookmark-search",
                        &self.hotkey_overrides,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.bookmark_current_search(cx))),
            );

        if self.bookmarks.is_empty() {
            return stack::column()
                .flex_1()
                .min_h_0()
                .child(toolbar)
                .child(
                    stack::column()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .child(theme.empty_state(
                            glyph::Bookmark,
                            "No bookmarks",
                            "Right-click a note, folder or file and choose Bookmark, \
                             or bookmark a heading, block or search from the command palette.",
                        )),
                )
                .into_any_element();
        }

        let mut rows: Vec<AnyElement> = Vec::new();
        for node in &self.bookmarks.nodes {
            if node.is_group() {
                rows.push(self.bookmark_group_row(theme, node, window, cx));
                if !node.collapsed {
                    if node.items.is_empty() {
                        rows.push(
                            shell::hint(
                                theme,
                                "Empty group — move bookmarks here from their menu.",
                            )
                            .pl(px(theme::layout::space_26()))
                            .into_any_element(),
                        );
                    }
                    for item in &node.items {
                        rows.push(self.bookmark_row(theme, item, true, window, cx));
                    }
                }
            } else if let Some(bookmark) = node.as_bookmark() {
                rows.push(self.bookmark_row(theme, &bookmark, false, window, cx));
            }
        }

        stack::column()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .child(
                scroll::pane("bezel-bookmarks", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .p(px(theme::layout::space_6()))
                    .child(
                        stack::column()
                            .gap(px(theme::layout::space_1()))
                            .children(rows),
                    ),
            )
            .into_any_element()
    }

    fn bookmark_group_row(
        &self,
        theme: &Theme,
        node: &BookmarkNode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(rename) = &self.bookmark_rename
            && rename.id == node.id
        {
            return stack::row()
                .gap(px(theme::layout::space_6()))
                .px(px(theme::layout::space_8()))
                .py(px(theme::layout::space_4()))
                .child(rename.field.clone())
                .into_any_element();
        }
        let id = node.id.clone();
        let menu_id = id.clone();
        let click_id = id.clone();
        let row = shell::item(theme, SharedString::from(format!("bookmark-group-{id}")))
            .h(px(theme::layout::HEIGHT_32))
            .gap(px(theme::layout::space_6()))
            .px(px(theme::layout::space_8()))
            .tooltip(|window, cx| Tooltip::text("Bookmark group — click to collapse", window, cx))
            .on_secondary_press(cx.listener(
                move |this, position: &Point<gpui::Pixels>, window, cx| {
                    this.open_bookmark_menu(&menu_id, Place::At(*position), window, cx);
                },
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.bookmarks.toggle_collapsed(&click_id);
                this.bookmarks_changed(cx);
            }))
            .child(
                theme
                    .icon(if node.collapsed {
                        glyph::ChevronRight
                    } else {
                        glyph::ChevronDown
                    })
                    .size(crate::ui_tokens::icon_14())
                    .text_color(theme.text_muted),
            )
            .child(
                theme
                    .icon(glyph::Folder)
                    .size(crate::ui_tokens::icon_15())
                    .text_color(theme.text_muted),
            )
            .child(
                gpui::div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(node.display_title()),
            )
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_faint)
                    .child(format!("{}", node.items.len())),
            )
            .child(self.bookmark_row_menu_button(theme, &node.id, cx));
        let key = self.bookmark_menu_key(&node.id);
        row.children(self.bookmarks_menu.render_for(
            &key,
            SharedString::from(format!("bookmark-menu-{}", node.id)),
            |this| &mut this.bookmarks_menu,
            window,
            cx,
        ))
        .into_any_element()
    }
}
