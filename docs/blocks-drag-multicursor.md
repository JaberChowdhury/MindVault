# Drag-and-drop blocks and multi-cursor (Wave 8)

## Block reorder by handle

Hovering a block (or putting the caret in it) shows the gutter grip.
Drag it up or down: a line marks where the block lands, children of a
list item travel with it, and releasing commits the move as **one undo
step** however many siblings it crossed (`Doc::move_block_to` steps one
sibling at a time, so a block can only land where a keyboard move could
put it; a target inside another subtree or across a quote boundary
stops at the last legal sibling). A plain click on the grip still opens
the block menu. Releasing outside the editor cancels — the block stays
put and the handle does not stick.

The drag is the editor's own pointer tracking, not Bezel's `ui::drag`
`Domain`: blocks are painted by one renderer, not laid out as elements,
so there are no per-block handles for a `Domain` region to measure.
`ui::drag` is used where rows are elements — the explorer drag below
paints its floating copy with `ui::drag::ghost_label`, and kanban cards
use a full `Domain`.

## Dragging files from the explorer into the editor

Drag a note or attachment row into the document. The drop indicator
lights the block under the pointer and the markdown lands at the caret
under the pointer, as one undo step:

- note → `[[Title]]` (`[[folder/Title]]` when another note shares the
  title, the `[[` menu's disambiguation)
- image / PDF / audio / video / canvas / base → `![[name]]` embed
- anything else → `[[name]]`

Folders do not drag. Duplicate attachment names resolve by name, the
same ambiguity a hand-typed `![[name]]` has. Files dragged in from
outside the app still insert pictures only; other external files are
ignored. The payload is `editor::FileDrop` — finished markdown, because
what a file is called is the host's knowledge.

## Multi-cursor / column selection

The editor crate had one selection; it now carries secondary carets
beside the primary:

- **Alt+click** adds a caret; **Alt+drag** sweeps a second range.
- **Alt+Shift+drag** lays a column of carets down the blocks crossed,
  at the press's column (clamped into each block; blocks with no body,
  like a rule, get none). This is a block column, not a wrapped-row
  column.
- **Ctrl+Alt+Up/Down** (Cmd+Alt on macOS) adds a caret in the block
  above/below at the same column.

Typing, Backspace and Delete apply at every caret as **one undo step**
(`Doc::replace_all`: overlapping selections merge, then replacements
apply back-to-front). A collapsed caret at a block edge has nothing of
its own to delete and stays put — multi-caret block merging is not
attempted. Everything else collapses to the primary caret rather than
guessing: motion keys, a plain click, Enter, paste, formatting, block
operations, undo — and Escape, on purpose. Secondary carets paint as
caret bars with selection washes over the document.
