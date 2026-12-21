# Tabs: pinned, stacked, groups

Wave 9. State is per pane (the same note can be pinned in one
split pane and not the other) and persists per vault in the
auto-saved layout (`.mindvault/state.json`, also in named
workspaces), write-through on every change.

## Pinned tabs

Pin/unpin from the tab's right-click menu, the tabs dropdown,
the editor `…` menu, or the **Pin/unpin tab** command
(unbound by default, like Obsidian; rebind in Settings →
Hotkeys). A pinned tab shows a pin and has no close button;
closing it (command, menu, close-all, close-others,
close-to-right, closing its pane) is refused until unpinned,
and close-all reports how many pinned tabs it kept. Opening a
note never replaces the tab in front, pinned or not — it joins
the strip.

## Stacked tabs

**Stacked tabs** (tabs dropdown, tab menu, editor menu, the
layers button beside `+`, or the **Toggle stacked tabs**
command) turns the pane into Obsidian-style sliding columns:
each visible tab is a 440px column with a spine (group colour,
pin, dirty mark), a header (title, pin toggle, close), and its
document, in a horizontally scrolling row. Clicking a spine or
header activates that tab; activation reveals the active
column. GPUI has no rotated text, so titles live in headers
rather than on spines.

## Tab groups

Right-click a tab → **Add to new group** / **Add to group**, or
the **Add tab to new group** command. A group has a name, one
of eight colours, and a chip in the strip (name, colour,
member count) before its first member; members carry the
colour as a dot and underline. Click the chip to
collapse/expand (collapsed members hide, except the active
and pinned tabs, which always stay visible); right-click the chip or use
**Edit tab group** to rename/recolour/delete (colour applies
immediately; deleting ungroups, tabs stay open). Dragging a
chip moves the whole group; dragging a tab moves just it.
Assigning a tab slides it next to the group's members.

## Overflow

Unchanged from Wave 6: tabs shrink to an 80px floor, then the
strip scrolls with the active tab kept visible — verified with
32 tabs including pinned, grouped (one collapsed) and stacked
(`SHOT_TAB_FEATURES=1` headless seed).
