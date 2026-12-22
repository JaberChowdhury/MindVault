# Obsidian compatibility — config import + plugin shim (Wave 12)

Status: **config import shipped** (Settings → Migration,
`app/src/obsidian_import.rs` + `app/src/app/obsidian_pane.rs`);
**plugin compatibility subset shipped** as a shim in the QuickJS
host (`app/src/obsidian_shim.js`, wired in `app/src/plugins.rs`).
This doc is the feasibility record: what maps, what does not, and
why the line sits where it does. The user-facing version of the
mapping tables is the migration report itself — every import
produces one, per item, and it can be saved as markdown.

## 1. Config import (`.obsidian/` → MindVault)

The import is a dry run first. Planning reads the source folder
and produces a report with four verdicts per item — **Mapped**,
**Partial**, **Not imported**, **Unreadable** — and every file in
`.obsidian/` is accounted for by name, including files MindVault
does not read. Applying mutates live settings through the same
paths the settings tabs use and persists write-through. The source
folder is never written to.

### What maps

| Source | Carries over |
|---|---|
| `app.json` | readable line length, line numbers, fold heading/indent, indent guides, vim, spellcheck, indent tabs + tab size, strict line breaks, inline title, editing-mode status, auto-update links, focus new tabs, confirm delete, show unsupported files, default view/editing mode, properties in document, wikilink-vs-markdown + link path style, new-note location/folder, attachments folder (named folders), excluded files (`userIgnoreFilters`) |
| `appearance.json` | light/dark base theme (as the current family's counterpart), accent colour (custom-theme override), base font size, text + monospace font families, ribbon and tab-title-bar visibility |
| `hotkeys.json` | every binding whose Obsidian command has a genuine MindVault counterpart (`COMMAND_MAP`, ~100 pairs incl. built-in equivalents of Calendar/Periodic Notes/Templater/Kanban/Excalidraw/Linter/Git commands), imported as a **named hotkey profile**; the outgoing bindings are saved as a profile first |
| `core-plugins.json` | on/off for the 20 modules MindVault has toggles for (both the legacy list form and the current object form) |
| `daily-notes.json`, `plugins/periodic-notes/data.json` | folder/format/template per period, into the built-in periodic notes |
| `templates.json`, `plugins/templater-obsidian/data.json` | templates folder, date/time formats |
| `bookmarks.json` | files, folders, headings, blocks, searches, URLs, and one level of groups; merged with dedupe |
| `community-plugins.json` + `plugins/*` | **inventory + classification only** (see §2); nothing is copied or enabled |

### What is partial, and why

- **Auto-pair**: two Obsidian switches, one MindVault switch;
  either-on imports as on.
- **Attachment folder `./` or `/`**: MindVault attachments always
  live in a named folder.
- **Trash option**: MindVault always uses the system trash.
- **Multi-chord hotkeys**: MindVault binds one chord per command;
  the first is kept, the rest are named in the report. Bare-key
  chords (no Ctrl/Cmd/Alt, not a function key) are refused — they
  would block typing. Two Obsidian commands landing on one chord:
  first wins, second is reported.
- **Daily-note autorun**: no auto-open equivalent.
- **Interface font**: MindVault's chrome font is fixed; editor,
  reading and monospace fonts do import.

### What does not import, and why

- **Community themes and CSS snippets** (`cssTheme`,
  `enabledCssSnippets`, `themes/`, `snippets/`): CSS for Obsidian's
  DOM. MindVault is native GPUI; there is no CSS layer to apply
  them to and faking one would be a second rendering engine. The
  accent colour and light/dark choice do carry over, and the
  custom-theme editor is the native equivalent.
- **Workspaces** (`workspaces.json`, `workspace.json`): layouts
  describe Obsidian's pane tree; MindVault workspaces are its own
  shape. Names are reported; layouts and open tabs do not
  translate.
- **Graph/canvas/search/types/command-palette state**: each is
  named in the report with the MindVault surface that owns the
  equivalent setting.
- **Publish/Sync state**: services MindVault does not have.
- **Core plugins without a toggle** (file explorer, word count,
  editor status, note composer, slash command, ZK prefixer,
  markdown importer, workspaces): always-on surfaces here, so
  there is no switch to move. Their state is reported, not
  silently dropped.

### Hotkey profiles

Profiles are named override sets in the global state
(`hotkey_profiles` + `active_hotkey_profile`), managed in
Settings → Migration: save current bindings under a name, switch
(live edits are saved back into the outgoing profile first),
delete, export as MindVault profile JSON or as Obsidian
`hotkeys.json` (bindings with no Obsidian counterpart are listed,
not dropped), and import either format back. Cap: 32 profiles,
64-char names; unknown commands/chords are cleaned on load, same
as live overrides.

## 2. Community plugins: feasibility

### The question

Can Obsidian's JS plugins run unmodified? Obsidian plugins are
CommonJS bundles that `require("obsidian")` and subclass `Plugin`,
with full access to Electron, Node (`fs`, `child_process`), the
DOM, CodeMirror 6 editor extensions, custom views, and the
network (`requestUrl`). MindVault's host is deliberately the
opposite shape: per-plugin QuickJS, no DOM/Node/network, and a
capability-gated declarative API (commands/ribbon/settings/fences
are data the host renders). Running plugins *unmodified* in the
general case would mean shipping a DOM + Electron + CM6 emulation
— a second app inside the app, and a sandbox escape by design.
That is not viable, and pretending otherwise would be dishonest.

### What is viable: a subset shim

A large class of small plugins only touches the declarative
surface: `addCommand`, `addRibbonIcon`, `Notice`,
`registerMarkdownCodeBlockProcessor`, `loadData`/`saveData`, a
settings tab with toggles/text, and vault reads/writes of
markdown. That surface maps onto `mindvault.*` almost one-to-one,
so the host now wraps Obsidian-shaped bundles (manifest with
`minAppVersion`, or code containing `require("obsidian")`) in
`obsidian_shim.js`:

- `require("obsidian")` returns shim classes (`Plugin`,
  `PluginSettingTab`, `Setting`, `Notice`, `TFile`/`TFolder`,
  `Modal`, `normalizePath`, `Platform`, …); any other `require`
  throws a named error.
- The exported `Plugin` subclass is instantiated with a shim
  `app` (`vault.getMarkdownFiles/read/create/modify/append`,
  `workspace.getActiveFile`, `metadataCache` returning nulls) and
  its `onload`/`onunload` run through the host lifecycle. Async
  `onload` works: the host now pumps the QuickJS microtask queue
  under the same interrupt deadline after every call, so
  `await this.loadData()` continuations register their commands.
- Commands need a plain `callback` (`editorCallback`/
  `checkCallback` are skipped with a log line — there is no
  editor object to hand them). Ribbon icons register a backing
  command, as the host requires. Code-block processors receive a
  text-collecting element stub; only text survives. Markdown
  post-processors are text-in/text-out here, so DOM-mutating ones
  leave the note unchanged and log once. Settings tabs are
  rendered once against capture stubs: toggle/text rows become
  host settings (dropdown/slider/colour rows log and skip), and
  value changes apply on next load via `loadData`, not live
  `onChange`. `loadData`/`saveData` ride the host settings store
  under a visible `obsidian-data` text row.
- **Permissions are synthesized, not assumed.** An Obsidian
  manifest declares none, so the host declares exactly the shim's
  surface — read-notes, write-notes, commands, ribbon, settings —
  shown in Settings → Plugins before enabling, each grant
  individually revocable, plugin disabled by default, safe mode
  still stops everything. Network and secrets are never
  synthesized: the shim has no network API, and Obsidian plugins
  have no keychain contract. Settings labels the card as an
  Obsidian plugin running through the shim.
- Everything outside the subset throws or logs by name:
  `registerView`, `registerEditorExtension`, `addStatusBarItem`,
  modals, `requestUrl`, vault delete/rename, adapter access,
  events (registered handlers simply never fire, with a warning).

### Classification at import time

The migration report classifies every installed community plugin
before the user copies anything:

1. **Built in** — the feature already ships natively (Dataview,
   Templater, Calendar, Periodic Notes, Kanban, Tasks, Excalidraw,
   Linter, Commander, Iconize, Git, Advanced Tables, QuickAdd,
   Recent Files, Outliner, …). The report names the native
   surface; plugin settings generally do not import (Periodic
   Notes/Templater config does, above). DataviewJS stays refused:
   note-embedded JavaScript never runs.
2. **Shim candidate** — static scan of `main.js` finds
   `require("obsidian")` and none of the known blockers. Copying
   the folder into `.mindvault/plugins/` and enabling it *may*
   work; the import never does this for the user.
3. **Not compatible** — blockers named (DOM, Electron/Node,
   editor extensions, custom views, network, status-bar items…),
   or `main.js` over the host's 1 MiB bundle cap, which many
   real-world bundles exceed — that cap is the single most common
   hard blocker and raising it is a deliberate future decision
   (memory limit is 32 MiB per runtime), not a drive-by.

The scan is static and conservative: "shim candidate" is a
likelihood, not a promise, and the report says so. A plugin that
loads through the shim can still fail at runtime on an unshimmed
call; it fails as a listed plugin error with a log, never as an
app crash, because the sandbox boundaries did not move.

### What would change the verdict

- A declarative panel/view protocol in the host (already the
  plugin API's v2 direction) would let `registerView` map onto
  host-rendered element trees for simple views.
- An editor-extension protocol (decorations/widgets as data)
  would cover the CM6 class; that is a large design, not a shim.
- A network capability with per-plugin consent would unblock
  `requestUrl` plugins; it waits on the same consent UX as the
  reserved `network` permission.
- Raising the bundle cap (with a matching memory review) would
  move several popular plugins from "not compatible" to "shim
  candidate" without any API work.

None of those require weakening the sandbox, which is the point:
compatibility grows by adding host-rendered surfaces, never by
handing plugins the DOM.
