# Obsidian default bindings audit (Wave 5)

Compared MindVault's command-registry defaults (`app/src/commands.rs`)
against Obsidian's shipped defaults (help.obsidian.md hotkeys +
editing shortcuts; `primary` = Ctrl on Windows/Linux, Cmd on macOS).
Every chord below is rebindable in Settings → Hotkeys; this audit is
only about what ships.

## Fixed in this wave

| Command | Was | Now (Obsidian) |
| --- | --- | --- |
| Next tab | Ctrl+PageDown | **Ctrl+Tab** |
| Previous tab | Ctrl+PageUp | **Ctrl+Shift+Tab** |
| Show tags | Ctrl+Shift+T | unbound (Obsidian: tags pane has no default; Ctrl+Shift+T is reopen-closed-tab) |
| Toggle bookmark | Ctrl+D | unbound (Obsidian: no default; Ctrl+D was also shadowed by the editor's Delete on macOS) |
| Reopen closed tab | — (missing) | **Ctrl+Shift+T**, new command + closed-tab stack |
| New tab | — (missing) | **Ctrl+T**, new command (opens an untitled note — MindVault tabs are always notes, there is no empty-tab state) |
| Toggle terminal | — (new feature) | **Ctrl+`** (the terminal-plugin convention; Obsidian core has no terminal) |

## Already matching Obsidian

Ctrl+P command palette · Ctrl+O quick switcher · Ctrl+N new note ·
Ctrl+W close tab · Ctrl+Shift+F search in vault · Ctrl+G graph view ·
Ctrl+F find in note · Ctrl+H replace (Windows/Linux; macOS Obsidian
uses Cmd+Option+F — ours is Cmd+H there, still open) ·
Ctrl+, settings · Ctrl+Alt+←/→ back/forward.
Editor level (Bezel editor crate): Ctrl+B/I bold/italic, Ctrl+Z /
Ctrl+Shift+Z / Ctrl+Y undo/redo, Tab/Shift+Tab indent, Ctrl+Backspace
delete word, Ctrl+Home/End document ends.

## Deliberate deviations (kept, with reasons)

- **Toggle source mode: Ctrl+Shift+E, not Ctrl+E.** Obsidian's Ctrl+E
  toggles reading/editing. In MindVault the editor crate claims
  primary+E for ToggleCode (and Ctrl+E for End on macOS), and our two
  modes are Live Preview vs Source rather than reading vs editing —
  binding Ctrl+E at app level would be shadowed inside the editor and
  would steal inline-code. Revisit if a true reading mode lands.
- **Find next/previous: F3 / Shift+F3.** Obsidian steps with
  Enter/Shift+Enter inside its find bar (ours does too, while the
  find field is focused); F3 additionally works from the editor.
- **Extras Obsidian ships unbound, we bind** (all rebindable, none
  collide with an Obsidian default): Ctrl+Shift+D daily note,
  Ctrl+Shift+B/R toggle sidebars, Ctrl+Shift+S save all,
  Ctrl+Shift+Q quick capture, Ctrl+Shift+U unique note, Alt+T insert
  template, F1 help. Daily-note/templates are core-plugin commands
  Obsidian leaves unassigned; binding them is a product choice, noted
  here so "Obsidian-identical" claims stay honest.

## Still missing vs Obsidian (documented, not fixed here)

- Ctrl+1…Ctrl+8 jump to tab, Ctrl+9 last tab (needs nine registry
  entries or a chord-family mechanism; palette pollution vs benefit).
- Ctrl+Shift+N new window (new-window exists via menus only).
- Ctrl+K insert link, Ctrl+/ toggle comment, Ctrl+; add property,
  Ctrl+Enter toggle checkbox, Ctrl+Shift+K delete line — editor-level
  commands that do not exist yet in the editor crate; binding chords
  to nothing would be fake UI.
- Replace on macOS: Cmd+Option+F (see above).
- Quick switcher: Ctrl+Enter opens in new tab, Shift+Enter creates
  exact-name note — switcher-local keys, not registry chords.
