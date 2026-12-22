# Keyboard shortcuts

MindVault is keyboard-first: every command lives in the command palette
(`Ctrl+P`), and the ones below ship with a default shortcut. Defaults match
Obsidian's where Obsidian has one, so muscle memory carries over.

`Ctrl` means `Cmd` on macOS (the one exception is tab cycling, which is
`Ctrl+Tab` everywhere). **Every shortcut is rebindable** in
**Settings → Hotkeys** — filter by All / Assigned / Assigned by me /
Unassigned / Conflicts, click a chord, press the new one. Named hotkey
profiles (including an imported Obsidian profile) live in
Settings → Migration; see [Migrating from Obsidian](migration-from-obsidian.md).

Two helpers worth knowing:

- **Hold `Ctrl`/`Cmd`** for a moment and a which-key hint panel shows the
  chords currently bound (your overrides included).
- **`F1`** (or the ribbon **Help** button) opens the in-app shortcut list,
  which is generated from the same command registry as this page — if the
  two ever disagree, the in-app list is right, because it also reflects
  your rebindings.

## Default shortcuts

Generated from the command registry in `app/src/commands.rs`
(224 commands; 50 bound by default, the rest are palette-only until you
bind them).

### App

| Shortcut | Command | What it does |
| --- | --- | --- |
| `Ctrl+P` | Open command palette | Search and run any command |
| `Ctrl+,` | Open settings | Open the settings dialog |
| `F1` | Open help | Keyboard shortcuts and help |
| `Ctrl+Shift+W` | Close window | Close this window (unsaved notes are guarded) |

### File

| Shortcut | Command | What it does |
| --- | --- | --- |
| `Ctrl+N` | New note | Create a new note |
| `Ctrl+Shift+N` | Create new note in new tab | Create a new note and open it in a new tab |
| `Ctrl+Shift+D` | Open daily note | Open (or create) today's daily note |
| `Ctrl+S` | Save note | Save the active note |
| `Ctrl+Shift+S` | Save all notes | Save every note with unsaved changes |
| `Ctrl+W` | Close tab | Close the active tab |
| `Ctrl+T` | New tab | Open a new tab with an untitled note |
| `Ctrl+Shift+T` | Reopen closed tab | Reopen the most recently closed tab |

### Navigate

| Shortcut | Command | What it does |
| --- | --- | --- |
| `Ctrl+Tab` | Next tab | Switch to the next open tab |
| `Ctrl+Shift+Tab` | Previous tab | Switch to the previous open tab |
| `Ctrl+1`–`Ctrl+8` | Go to tab 1–8 | Switch to that tab in this pane |
| `Ctrl+9` | Go to last tab | Switch to the last tab in this pane |
| `Ctrl+O` | Quick switcher | Find or create a note, jump to a heading |
| `Ctrl+Alt+←` | Go back | Back to the previously visited note |
| `Ctrl+Alt+→` | Go forward | Forward to the next visited note |

### Editor

| Shortcut | Command | What it does |
| --- | --- | --- |
| `Ctrl+E` | Toggle reading view | Switch between reading view and editing (live preview or source) |
| `Ctrl+Shift+E` | Toggle source mode | Switch between live preview and source mode |
| `Ctrl+Shift+Y` | Toggle typewriter / focus mode | Keep the caret line centred and dim unfocused paragraphs |
| `Ctrl+F` | Find in note | Search the active note |
| `Ctrl+H` | Find and replace in note | Replace text in the active note |
| `F3` | Find next match | Jump to the next find match |
| `Shift+F3` | Find previous match | Jump to the previous find match |
| `Ctrl+K` | Insert markdown link | Wrap the selection in a markdown link |
| `Ctrl+/` | Toggle comment | Wrap or unwrap the selection in %%comment%% markers |
| `Ctrl+;` | Add file property | Add a frontmatter property to the active note |
| `Ctrl+L` | Toggle checkbox | Check or uncheck the task at the caret (plain lines become tasks) |
| `Ctrl+Shift+K` | Delete line | Delete the line at the caret |

### View

| Shortcut | Command | What it does |
| --- | --- | --- |
| `Ctrl+Shift+F` | Search in vault | Search titles and text across the vault |
| `Ctrl+Shift+O` | Open web viewer | Read a web page in the reader-mode web viewer (Ctrl+click a web link too) |
| `Ctrl+G` | Open graph view | Graph of every note and link in the vault |
| `Ctrl+Shift+B` | Toggle left sidebar | Show or hide the left sidebar |
| `Ctrl+Shift+R` | Toggle right sidebar | Show or hide the right sidebar |
| `Ctrl+=` | Zoom in | Increase the document font size by one point (persisted) |
| `Ctrl+-` | Zoom out | Decrease the document font size by one point (persisted) |
| `Ctrl+0` | Reset zoom | Return to the configured font sizes |
| ``Ctrl+` `` | Toggle terminal | Show or hide the integrated terminal panel |

### Capture

| Shortcut | Command | What it does |
| --- | --- | --- |
| `Ctrl+Shift+Q` | Quick capture | Capture text into a note without leaving this one |
| `Ctrl+Shift+U` | New unique note | Create a note with a timestamp ID |

### Templates

| Shortcut | Command | What it does |
| --- | --- | --- |
| `Alt+T` | Insert template | Insert a template into the active note |

## Editor shortcuts

These are handled by the editor itself rather than the command registry:

| Shortcut | Action |
| --- | --- |
| `Ctrl+B` / `Ctrl+I` | Bold / italic |
| `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` | Undo / redo |
| `Tab` / `Shift+Tab` | Indent / unindent |
| `Ctrl+]` / `Ctrl+[` | Indent / unindent |
| `Ctrl+Backspace` | Delete word before caret |
| `Ctrl+Home` / `Ctrl+End` | Start / end of document |
| `Enter` / `Shift+Enter` (in find bar) | Next / previous match |

Vim mode (Settings → Editor, off by default) has its own key set —
see [Vim mode](vim.md).

## Quick switcher keys

Inside the quick switcher (`Ctrl+O`):

| Key | Action |
| --- | --- |
| `Enter` | Open the selected note |
| `Ctrl+Enter` | Open in a new tab |
| `Ctrl+Alt+Enter` | Open in a split |
| `Shift+Enter` | Create a note with the typed name |
| `↑` / `↓`, `PgUp` / `PgDn`, `Home` / `End` | Move in the list |

The command palette (`Ctrl+P`) and vault search (`Ctrl+Shift+F`) use the
same list-navigation keys. `Esc` dismisses the topmost dialog, palette, or
panel, and focus returns to the editor.

## Deliberate differences from Obsidian

- **Source mode is `Ctrl+Shift+E`.** `Ctrl+E` is Obsidian's
  reading/editing toggle and does exactly that here; live-preview vs
  source is a second axis, so it gets the shifted chord.
- **Some extras are bound** that Obsidian ships unbound (daily note,
  sidebars, save-all, quick capture, unique note, insert template,
  terminal, web viewer, focus mode, `F1` help). None of them collide with
  an Obsidian default, and all are rebindable.
- **Replace in note is `Ctrl+H`** on Windows/Linux and `Cmd+Option+F` on
  macOS (where `Cmd+H` hides the app).

The full audit against Obsidian's defaults is in
[`context/bindings-audit.md`](../context/bindings-audit.md).
