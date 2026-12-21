# Bookmarks

MindVault's bookmarks follow Obsidian's Bookmarks core plugin: a
bookmark can point at more than a note, and bookmarks can be grouped.

## What can be bookmarked

- **Files / notes** — right-click a note or attachment in the explorer
  and choose **Bookmark** (checked when bookmarked; choosing again
  removes it), the editor menu's **Bookmark**, the bookmarks panel's
  bookmark button, or the **Toggle bookmark** command.
- **Headings** — the bookmark button beside a heading in the Outline,
  or **Bookmark current heading** (the heading at or above the caret).
- **Blocks** — **Bookmark current block** bookmarks the block at the
  caret. If the block already carries a `^block-id` (or a lone `^id`
  line anchors it), that id is used; otherwise a fresh `^id` is
  appended to the paragraph/heading/list item as one undoable edit,
  like Obsidian.
- **Searches** — the bookmark button in the search pane header, the
  bookmarks panel toolbar, or **Bookmark current search** saves the
  current query (operators included). Opening it reopens the search
  pane with that query.
- **Folders** — right-click a folder in the explorer and choose
  **Bookmark folder** (checked when bookmarked; choosing again removes
  it), or **Bookmark current folder** for the active note's folder.
  Opening it reveals the folder in the explorer.
- **All open tabs** — **Bookmark N tabs** in the tab-list dropdown
  (top right), or **Bookmark all tabs** in the command palette.
  Already-bookmarked tabs are skipped.

## Groups, rename, reorder

The bookmarks panel toolbar creates a **group** (named inline right
away). Groups collapse/expand on click and persist folded state.
Every row's `…` menu (or right-click) offers **Rename…** (empty name
restores the default title), **Move up / Move down**, **Move to
group** (root, any group, or a new group), and **Remove bookmark**.
Deleting a group keeps its bookmarks: they move to the root where the
group stood.

## Clicking, broken targets

Clicking a bookmark jumps: files open, headings/blocks scroll into
view, searches reopen in the search pane, folders reveal in the
explorer. If the target has gone away (file/folder deleted, heading
renamed, block id removed) the row stays, marked **File/Heading/Block/
Folder missing** with a warning icon, and clicking explains instead
of failing silently. Renaming or moving a note/folder inside
MindVault (or externally, via the watcher) rewrites bookmark paths
so they follow.

## Storage and migration

Bookmarks live per vault in `<vault>/.mindvault/state.json` under
`bookmarks`, written through on every change; paths are
vault-relative so they travel with the vault folder. Older builds
stored only `bookmarked` (note paths): on load those migrate into
the store losslessly, in order, and file bookmarks keep being
mirrored back into `bookmarked` so a downgrade still sees them.

All bookmark commands are in the command palette and can be given
hotkeys in Settings → Hotkeys (none ship bound, like Obsidian).
