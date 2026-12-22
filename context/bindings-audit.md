# Obsidian default bindings audit (Wave 5, finalised Wave 11)

Compared MindVault's command-registry defaults (`app/src/commands.rs`)
against Obsidian's shipped defaults (help.obsidian.md hotkeys +
editing shortcuts; `primary` = Ctrl on Windows/Linux, Cmd on macOS).
Every chord below is rebindable in Settings → Hotkeys; this audit is
only about what ships. The table is pinned by the
`obsidian_default_binding_table` test in `app/src/commands.rs`, which
also asserts no default chord is shadowed by an editor-level binding.

## Fixed in Wave 5

| Command | Was | Now (Obsidian) |
| --- | --- | --- |
| Next tab | Ctrl+PageDown | **Ctrl+Tab** |
| Previous tab | Ctrl+PageUp | **Ctrl+Shift+Tab** |
| Show tags | Ctrl+Shift+T | unbound (Obsidian: tags pane has no default; Ctrl+Shift+T is reopen-closed-tab) |
| Toggle bookmark | Ctrl+D | unbound (Obsidian: no default; Ctrl+D was also shadowed by the editor's Delete on macOS) |
| Reopen closed tab | — (missing) | **Ctrl+Shift+T**, new command + closed-tab stack |
| New tab | — (missing) | **Ctrl+T**, new command (opens an untitled note — MindVault tabs are always notes, there is no empty-tab state) |
| Toggle terminal | — (new feature) | **Ctrl+`** (the terminal-plugin convention; Obsidian core has no terminal) |

## Fixed in Wave 11 (keyboard & focus, final audit)

| Command | Was | Now (Obsidian) |
| --- | --- | --- |
| Go to tab 1–8 / last tab | — (missing) | **Ctrl+1…Ctrl+8 / Ctrl+9**, nine registry commands |
| Create new note in new tab | — (missing) | **Ctrl+Shift+N** (the Wave 5 audit mislabelled this "new window"; Obsidian's chord creates a note in a new tab. "Open new window" is a separate, unbound command) |
| Insert markdown link | — (missing) | **Ctrl+K**, wraps the selection, url placeholder selected |
| Toggle comment | — (missing) | **Ctrl+/**, `%%…%%` wrap/unwrap |
| Add file property | — (missing) | **Ctrl+;**, opens the properties add form |
| Toggle checkbox | — (missing) | **Ctrl+L** (not Ctrl+Enter as the Wave 5 audit said — Ctrl+Enter follows/creates links in Obsidian; checkbox is Ctrl+L). Plain/bullet/ordered lines become tasks |
| Delete line | — (missing) | **Ctrl+Shift+K**, deletes the caret's line, children stay |
| Toggle reading view | Ctrl+E bound globally but **shadowed in the editor** by ToggleCode, so unreachable while editing | **Ctrl+E** everywhere; the editor no longer binds primary+E. Toggle inline code is a rebindable, unbound command (Obsidian ships it unbound) |
| Indent / unindent | Tab/Shift+Tab only | **Ctrl+] / Ctrl+[** added at editor level |
| Replace in vault | Ctrl+Shift+H, shadowed in the editor by ToggleHighlight | unbound (Obsidian ships it unbound); rebindable |
| Replace on macOS | Cmd+H only | **Cmd+Option+F** alias while replace keeps its default (registry chord stays primary+H so overrides mean the same cross-platform) |

## Already matching Obsidian

Ctrl+P command palette · Ctrl+O quick switcher (Ctrl+Enter new tab,
Ctrl+Alt+Enter split, Shift+Enter create — switcher-local) ·
Ctrl+N new note · Ctrl+W close tab · Ctrl+Shift+F search in vault ·
Ctrl+G graph view · Ctrl+F find in note · Ctrl+H replace
(Windows/Linux) · Ctrl+, settings · Ctrl+Alt+←/→ back/forward.
Editor level (Bezel editor crate): Ctrl+B/I bold/italic, Ctrl+Z /
Ctrl+Shift+Z / Ctrl+Y undo/redo, Tab/Shift+Tab indent, Ctrl+Backspace
delete word, Ctrl+Home/End document ends.

## Deliberate deviations (kept, with reasons)

- **Toggle source mode: Ctrl+Shift+E.** Ctrl+E is Obsidian's
  reading/editing toggle and now does exactly that; Live Preview vs
  Source is a second axis Obsidian folds into the same chord, so it
  keeps the shifted variant.
- **Find next/previous: F3 / Shift+F3.** Obsidian steps with
  Enter/Shift+Enter inside its find bar (ours does too, while the
  find field is focused); F3 additionally works from the editor.
- **Extras Obsidian ships unbound, we bind** (all rebindable, none
  collide with an Obsidian default or an editor chord):
  Ctrl+Shift+D daily note, Ctrl+Shift+B/R toggle sidebars,
  Ctrl+Shift+S save all, Ctrl+Shift+Q quick capture, Ctrl+Shift+U
  unique note, Alt+T insert template, F1 help, Ctrl+` terminal,
  Ctrl+Shift+O web viewer, Ctrl+Shift+Y focus mode. Binding them is
  a product choice, noted here so "Obsidian-identical" claims stay
  honest.
- **New note (Ctrl+N) always opens a new tab**, so it and
  Ctrl+Shift+N currently do the same thing; Obsidian's Ctrl+N
  replaces the current tab when "always focus new tabs" is off.
  Behaviour change deferred past the UI-only wave.

## Keyboard/focus surfaces (Wave 11)

- Tab/Shift+Tab traversal (`ui::focus`) is mounted on the root
  frame — before, the globally bound FocusNext/FocusPrev dispatched
  to nobody. Settings nav/close, hotkey filter chips and rows,
  delete-dialog and help buttons are Tab stops with `theme.ring`
  focus rings; the ring is contrast-floored at 3:1 in every theme
  (`themes::ensure_ring_contrast`).
- Modal Tab traps: Settings, delete dialog and help cycle their own
  controls; palette/switcher Tab steps the list. Esc dismisses the
  topmost overlay in reverse paint order (every overlay listed).
  Closing palette/switcher/settings/help/capture/picker/delete
  returns focus to the editor; opening Settings lands on its nav,
  the delete dialog on Cancel.
- Palette and switcher gained PgUp/PgDn/Home/End (clamped) and the
  palette a footer hint bar like the switcher's.
- Which-key: holding Ctrl/Cmd alone for ~450 ms shows a hint panel
  of bound chords (registry truth, overrides included);
  `ui::pending` is mounted for future multi-stroke sequences.
- Settings → Hotkeys gained Obsidian's filter chips (Conflicts with
  live count, All, Assigned, Assigned by me, Unassigned) and Blank
  pills for unbound commands.

Still deferred: settings content controls (toggles/sliders outside
Hotkeys) are not all Tab stops yet — that rides the settings
completeness worker's control pass; explorer/ribbon/tab-strip
keyboard order beyond the tree's own navigation.
