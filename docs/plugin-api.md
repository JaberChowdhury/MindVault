# MindVault plugin API reference

The complete `mindvault.*` surface available to plugins. For
installing/enabling plugins and the safety model in brief, see
`docs/plugins.md`; for design rationale, `context/plugin-api.md`
and `context/plugin-system-spike.md`. The worked example is
`app/examples/plugins/word-count/` in the repo (installable from
Settings → Community plugins → Install example plugin).

## Plugin shape

```
<vault>/.mindvault/plugins/<plugin-id>/
  manifest.json
  main.js
```

`manifest.json`:

```json
{
  "id": "my-plugin",
  "name": "My Plugin",
  "version": "1.0.0",
  "description": "What it does.",
  "author": "You",
  "main": "main.js",
  "permissions": ["read-notes", "editor-write", "commands"]
}
```

- `id` is a slug (`[a-z0-9][a-z0-9-_]*`, ≤64 chars) and must equal
  the folder name. `version` is `x.y.z` (optional `-pre` suffix).
  `main` is a plain `.js` file name in the plugin folder.
  `manifest.json` ≤ 64 KiB, `main.js` ≤ 1 MiB. Unknown permission
  strings are an error, not silently ignored.
- Plugins are **disabled by default**. Enabling grants the declared
  permissions except `network` and `secrets`, which always need
  their own toggle. Every grant is individually revocable in
  Settings → Community plugins, effective immediately (the host
  reloads; no app restart). Safe mode stops all plugin code.
- `main.js` runs in its own QuickJS sandbox at load: ECMAScript
  intrinsics plus the `mindvault`, `console`, and
  `module`/`exports` globals. No `require`, no `fetch`, no
  filesystem, no timers. Limits: 32 MiB memory, bounded stack,
  2 s to load, 1 s per host-initiated call (command, fence,
  post-processor); an infinite loop is interrupted and reported.
- Define `onload`/`onunload` globals, or
  `module.exports = { onload, onunload }`. Registrations normally
  happen in `onload` (async `onload` works; promise continuations
  are pumped by the host). A plugin that throws during load is
  marked failed and its partial registrations are discarded.
- Every API call checks **effective = declared ∩ granted** at call
  time and throws `permission denied: …` when the grant is absent.
  Declare only what you use: Settings shows the declared set to
  the user before they enable you.

## Permissions

| Permission | Gates |
|---|---|
| `read-notes` | `vault.listNotes()`, `vault.readNote()`, `workspace.activeNote()`, `editor.getSelection()`, `editor.getValue()`, `editor.getCursor()` |
| `write-notes` | `vault.writeNote()`, `vault.createNote()`, `vault.appendNote()` |
| `editor-write` | `editor.insertAtCursor()`, `editor.replaceSelection()`, `editor.setCursor()`, `editor.setSelection()` |
| `commands` | `commands.register()`, `markdown.registerPostProcessor()`, `markdown.registerFence()` |
| `ribbon` | `ribbon.add()` |
| `settings` | `settings.register()`, `settings.get()`, `settings.set()` |
| `network` | Reserved; no network API exists yet, never auto-granted |
| `secrets` | `secrets.get/set/delete/has()`; OS keychain, never auto-granted |

`mindvault.notice()` and `console.*` need no permission.

## API

### `mindvault.notice(message)`

Status-bar notice (truncated to 300 chars). No permission.

### `mindvault.vault` — notes on disk

Paths are vault-relative `.md` paths with `/` separators: no
absolute paths, no `..`, no hidden components (`.mindvault/` is
unreachable), symlink escapes refused. Note content ≤ 4 MiB.

- `listNotes()` → `[{path, title}]`, sorted, hidden folders
  skipped (≤10,000 entries). `read-notes`.
- `readNote(path)` → string, or `null` if it does not exist.
  `read-notes`.
- `writeNote(path, content)` — create or overwrite; parent
  folders are created inside the vault. `write-notes`.
- `createNote(path, content)` — like `writeNote`, fails if the
  note exists. `write-notes`.
- `appendNote(path, content)` — appends, creating if needed.
  `write-notes`.

Writes are atomic and refresh the explorer/index. An open note
with unsaved edits is never silently overwritten: the write lands
on disk and the conflict is surfaced, like an external edit.

### `mindvault.workspace.activeNote()`

→ `{path, title, content}` or `null`. `path` is vault-relative
(`null` for an untitled buffer); `content` is the live buffer,
unsaved edits and frontmatter included. `read-notes`.

### `mindvault.editor` — the active editor

Available during command dispatch (palette or ribbon) when a note
is open. The editor value is the note **body** — frontmatter is
excluded, so an editor edit can never rewrite properties.
Offsets are byte offsets into the body. Mutations apply to a
working copy immediately (reads after a write in the same command
see the write) and reach the live buffer as **one undo step** when
the command returns; a command that throws applies no edit.
Nothing is saved to disk until the note saves, exactly like
typing. One insert/replace payload ≤ 256 KiB; the note as a whole
≤ 4 MiB.

- `getSelection()` → selected text (`""` for a bare caret), or
  `null` when no note is open. `read-notes`.
- `getValue()` → the whole body, or `null`. `read-notes`.
- `getCursor()` → `{offset, line, ch}` at the selection's end
  (`line`/`ch` 0-based, `ch` in characters), or `null`.
  `read-notes`.
- `insertAtCursor(text)` — splice `text` at the cursor (the
  selection's end), keeping any selected text; caret lands after
  the inserted text. Throws when no note is open. `editor-write`.
- `replaceSelection(text)` — splice `text` over the whole
  selection (inserts at the caret when nothing is selected);
  caret lands after the inserted text. `editor-write`.
- `setCursor(offset)` / `setSelection(start, end)` — move the
  caret/selection (clamped to the body and to character
  boundaries). `editor-write`.

### `mindvault.commands.register({id, title, callback})`

Palette command, shown as `<Plugin name>: <title>`; full id
`plugin:<plugin-id>:<id>`. `id` is a slug, `title` 1–120 chars,
≤64 commands per plugin. `commands`.

### `mindvault.ribbon.add({id, icon, title, command})`

Ribbon button; click runs `command` (one of this plugin's command
ids — items naming an unregistered command are dropped and
logged). `icon` is a host icon name: `zap`, `check`, `calendar`,
`book`, `bookmark`, `clock`, `code`, `file`, `graph`, `search`,
`settings`, `tag`, `command`, `sparkles` (unknown names fall back
to `sparkles`). ≤8 per plugin. `ribbon`.

### `mindvault.settings`

- `register({key, title, description?, type, default})` with
  `type: "toggle" | "text"`; rendered by the host in
  Settings → Community plugins under your plugin. `key` is a slug,
  ≤32 settings. `settings`.
- `get(key)` → stored value, else the registered default, else
  `null`. `settings`.
- `set(key, value)` — registered keys only, type-checked, written
  through to the vault immediately. `settings`.

### `mindvault.markdown`

Text in, text out. Note-embedded JavaScript is never evaluated;
your handlers receive note text as data and return text.

- `registerPostProcessor(fn)` — `fn(markdown, path)` returns
  replacement markdown, or `null`/`undefined` to leave it
  unchanged. Applied to host-driven renders (e.g. PDF export),
  chained across plugins in load order; the stored note is never
  touched. ≤8 per plugin. `commands`.
- `registerFence(language, fn)` — claim a fenced-code language
  (`tasks`, `dataview`, `dataviewjs`, `mermaid` are refused; they
  are rendered by MindVault itself). `fn(code)` returns plain text
  painted in a card in place of the fence. ≤16 per plugin.
  `commands`.

### `mindvault.secrets`

`get(key)` → string | `null`, `set(key, value)`, `delete(key)`,
`has(key)` → boolean. Values (≤8 KiB) live in the OS keychain
(macOS Keychain, Windows Credential Manager, Linux Secret
Service), namespaced to your plugin and this vault by the host —
you supply only a slug key and cannot reach another plugin's or
vault's secrets. Never in the vault; if no OS keychain is
available, calls fail rather than falling back to a file.
`secrets` (never auto-granted).

### `console.log/info/warn/error(...)`

Captured into your plugin's log in Settings → Community plugins
(≤200 lines). No permission.

## Obsidian compatibility shim

A bundle that does `require("obsidian")` (the compiled shape of an
Obsidian plugin) runs against a compatibility shim instead of the
native API. An Obsidian manifest (`minAppVersion`, no
`permissions`) gets a synthesized declared set — `read-notes`,
`write-notes`, `editor-write`, `commands`, `ribbon`, `settings` —
shown in Settings before enabling, each grant revocable; network
and secrets are never synthesized.

Supported: `Plugin` (`addCommand` with `callback`,
`editorCallback`, `editorCheckCallback`, or `checkCallback`;
`addRibbonIcon`; `addSettingTab`; `registerMarkdownCodeBlockProcessor`;
`registerMarkdownPostProcessor` for string-returning processors;
`loadData`/`saveData`), `Notice`, `Setting` toggle/text rows,
`PluginSettingTab`, `TFile`/`TFolder`, `normalizePath`,
`app.vault` (markdown file list/read/create/modify/append),
`app.workspace.getActiveFile()`,
`getActiveViewOfType(MarkdownView)`, `activeEditor`, and an
`Editor` with `getValue`, `getSelection`, `somethingSelected`,
`replaceSelection`, `getCursor`, `setCursor`, `setSelection`,
`getLine`, `lineCount`, `lastLine`, `getRange`, `replaceRange`.

Honest limits: there is no DOM, Electron, Node, or network;
`Modal`/`registerView`/`registerEditorExtension`/`requestUrl` and
friends throw a named error; vault/workspace events never fire
(and say so in the log); `checkCallback` cannot gate palette
visibility — it is invoked with `checking=false` when the command
runs; editor commands run with no note open show "Open a note
first"; `editor.getValue()` is the note body without frontmatter;
dropdown/slider/colour settings are not rendered.

## Deliberately absent

Timers, DOM/panels, events (file-opened etc.), network,
clipboard, shell, hot reload (Rescan or re-enable reloads).
Callbacks are synchronous; promises resolve through the host's
microtask pump, but there is no event loop to wait on.
