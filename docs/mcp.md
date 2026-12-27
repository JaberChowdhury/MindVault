# MindVault MCP server — full app control

MindVault ships a [Model Context Protocol](https://modelcontextprotocol.io)
server so MCP clients — Claude Code, Claude Desktop, and other agents —
can control the whole app: search/read/write the vault, manage tasks and
`.todo` boards, canvas/base/kanban files, settings, and (at the admin
tier) execute any app command and drive the UI of the running GUI.

The server is the separate **`mindvault-mcp`** binary, launched by the
client over stdio, one process per vault:

```sh
mindvault-mcp /path/to/your/vault
# or: mindvault-mcp --vault /path/to/your/vault
```

## Enable it (off by default, per vault, tiered)

Nothing is exposed until you switch it on for a specific vault:
**Settings → General → MCP server**. Four independent tiers, each off
by default; tools above your granted tier are not even listed, and a
running server re-reads the toggles on every request, so turning a tier
off revokes it immediately without restarting the client.

| Tier | Toggle | Grants |
| --- | --- | --- |
| read | Enable MCP server for this vault | search/read/list/graph/stats, settings read, commands list, git status/history, diagnostics, resources, prompts |
| write | Allow MCP clients to write | create/update notes, folders, properties, tasks, templates, todo/canvas/base/kanban edits, exports, open notes in the GUI |
| destructive | Allow destructive MCP actions | delete (to the OS trash, never permanent), rename/move with link rewriting, todo card delete, git commit |
| admin | Allow MCP admin control | write any setting, execute any app command in the running GUI, drive its UI (`ui_open`/`ui_theme`/`ui_state`/`ui_screenshot`), update check |

Toggles persist in `<vault>/.mindvault/state.json` (under `mcp`) and
travel with the vault. Enabling one vault never exposes another. There
is deliberately **no command-line flag** to widen access, and
`settings_set` refuses `mcp.*` keys at every tier — no client can grant
itself more access than you switched on.

### Optional access token

Settings → MCP server → **Generate token** creates a token (shown once,
copied to the clipboard; only its SHA-256 is stored). Clients must then
present it via the `MINDVAULT_MCP_TOKEN` environment variable in their
server config (see examples). Rotate or clear it in the same place.

### Live activity log

Every request is appended to `<vault>/.mindvault/mcp-log.jsonl`
(time, tool, client, duration, status, tier, redacted/truncated
arguments and result; rotates at 2 MiB). Watch it live in the app:
**Settings → General → MCP server → View log**, the **Open MCP log**
command, or the **MCP** indicator in the status bar (shown while the
server is enabled). The modal filters by text/errors, expands entries
to pretty JSON, and can pause, clear, copy, and export.

## Client configuration

Build/install `mindvault-mcp` first (`cargo build -p markdown-editor
--bin mindvault-mcp`), then point your client at it.

### Claude Code

```sh
claude mcp add mindvault -- /absolute/path/to/mindvault-mcp /absolute/path/to/your/vault
# with a token:
claude mcp add mindvault -e MINDVAULT_MCP_TOKEN=mv-… -- /absolute/path/to/mindvault-mcp /absolute/path/to/your/vault
```

### Claude Desktop

In `claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "mindvault": {
      "command": "/absolute/path/to/mindvault-mcp",
      "args": ["/absolute/path/to/your/vault"],
      "env": { "MINDVAULT_MCP_TOKEN": "mv-…" }
    }
  }
}
```

(Omit `env` when no token is set.) Any stdio MCP client works the same
way; add one entry per vault you want to expose.

## Tools (59)

Arguments marked `!` are required. Note paths are vault-relative
(`Projects/Plan.md`); a bare title or frontmatter alias also resolves
when unique, Obsidian-style.

| Tool | Tier | Arguments | What it does |
| --- | --- | --- | --- |
| `vault_info` | read | — | Vault name/path, note/folder/tag/link counts, MCP tiers granted, app version, whether the GUI is running. |
| `list_files` | read | `folder`, `extension`, `limit` | List vault files/folders (all kinds: notes, canvas, base, todo, attachments). Optional folder prefix and extension filter. |
| `list_notes` | read | `folder`, `limit` | List notes with title, tags, aliases, heading count; sorted by path. Optional folder prefix. |
| `search_notes` | read | `query!`, `limit` | Ranked full-text search (BM25) over notes + extracted PDF text. Obsidian operators: path:, file:, tag:, line:, section:, task:, /regex/, -negation, OR, \"phrase\", [property:value]. |
| `read_note` | read | `path!` | Full markdown (frontmatter included) + tags, aliases, headings, properties. Path vault-relative or unique title/alias. |
| `outgoing_links` | read | `path!` | Links from a note (wikilinks/markdown, embeds, fragments), resolved to vault paths where possible. |
| `backlinks` | read | `path!` | Notes linking to a note via [[wikilinks]] or markdown links. |
| `tags` | read | `tag` | All tags with counts, or with `tag`: notes carrying it (nested children included). |
| `properties_get` | read | `path` | Frontmatter properties of a note as typed key/value pairs; or with no path, every property key in the vault with counts. |
| `graph` | read | `path`, `depth`, `limit` | Link graph: nodes (path/title/degree/tags) and edges. Optional center+depth for a local graph, limit caps nodes by degree. |
| `stats` | read | — | Vault statistics: notes, words, characters, links, tags, tasks open/done, orphans, largest notes. |
| `daily_note` | read | `date`, `create` | Daily note for a date (default today) per vault folder/format/template settings; creates it when missing and write tier is on (create=false to only look). |
| `periodic_note` | read | `period!`, `date`, `create` | Weekly/monthly/quarterly/yearly note for a date, same rules as daily_note. |
| `list_templates` | read | — | Templates in the configured templates folder (name + relative path). |
| `list_tasks` | read | `status`, `path`, `tag`, `due_before`, `due_after`, `limit` | Checkbox tasks across the vault with status/dates/priority/tags, due-date sorted. Filters: status, path, tag, due_before/after. |
| `todo_list` | read | — | List .todo boards in the vault with column/card counts. |
| `todo_read` | read | `path!` | Read a .todo board: columns and cards (title, markdown description, priority, due, labels, checklist progress). |
| `canvas_read` | read | `path!` | Read a .canvas board: nodes (text/file/link/group) and edges as JSON Canvas. |
| `base_read` | read | `path!` | Read a .base file: views, filters, formulas, properties, raw YAML. |
| `base_query` | read | `path!`, `view`, `limit` | Run a .base view query over vault notes and return result rows. |
| `kanban_read` | read | `path!` | Read a kanban board note: lanes and cards. |
| `settings_get` | read | `scope`, `key` | Read app settings: scope=global (theme, editor, fonts/zoom, plugins, hotkeys…) or vault (periodic, templates, graph, ribbon/plugin state…). Optional key for one value. MCP token hash is never returned. |
| `commands_list` | read | `query` | Every app command (id, title, category, description, default hotkey). Optional query filter. Execute with command_execute (admin). |
| `git_status` | read | — | Git status of the vault repo: branch, ahead/behind, changed files by section. |
| `git_history` | read | `path`, `limit` | Recent commits, optionally for one file. |
| `diagnostics` | read | — | Diagnostics report (version, platform, log tail, last error) + MCP log summary + index size. No note contents. |
| `mcp_log` | read | `limit`, `errors_only` | Recent MCP activity log entries (the same log the GUI modal shows). |
| `app_status` | read | — | Whether the MindVault GUI is running (single-instance IPC reachable), app version, granted MCP tiers. |
| `create_note` | write | `path!`, `content` | Create a note (parent folders created); fails if it exists. Content defaults to a title heading. |
| `update_note` | write | `path!`, `mode!`, `content!` | Append markdown to a note, or replace its whole content (read first if frontmatter matters). |
| `create_folder` | write | `path!` | Create a folder in the vault. |
| `properties_set` | write | `path!`, `key!`, `value!` | Set/add a frontmatter property (string, number, boolean, list, or null to clear). Other properties and body preserved byte-for-byte. |
| `properties_remove` | write | `path!`, `key!` | Remove a frontmatter property. |
| `task_add` | write | `path!`, `description!`, `due`, `priority`, `heading` | Add a checkbox task to a note (appended, or under a heading). Optional due date, priority, tags. |
| `task_toggle` | write | `path!`, `line!` | Toggle a task's checkbox by note path + line (from list_tasks). Recurring tasks spawn the next occurrence, like the app. |
| `create_from_template` | write | `template!`, `path!` | Create a note from a template ({{title}}/{{date}}/{{time}} expanded). |
| `todo_create` | write | `path!`, `title`, `columns` | Create a .todo board with Todo/In Progress/Finished columns (or custom column titles). |
| `todo_add_card` | write | `path!`, `title!`, `column`, `description`, `priority`, `due`, `labels`, `color` | Add a card to a .todo board column (by column id or title; default first column). |
| `todo_update_card` | write | `path!`, `card_id!`, `title`, `description`, `priority`, `due`, `labels`, `color` | Update a .todo card's fields by card id. |
| `todo_move_card` | write | `path!`, `card_id!`, `column!`, `index` | Move a .todo card to another column (by id or title), optionally at an index. |
| `canvas_create` | write | `path!`, `nodes`, `edges` | Create an empty .canvas board, optionally with initial nodes/edges JSON. |
| `canvas_add_node` | write | `path!`, `kind!`, `text`, `file`, `url`, `x`, `y` | Add a text/file/link node to a .canvas board. |
| `base_create` | write | `path!`, `content` | Create a .base file (default table view, or supplied YAML). |
| `kanban_add_card` | write | `path!`, `lane!`, `text!` | Add a card to a kanban lane (lane created if missing). |
| `kanban_move_card` | write | `path!`, `text!`, `lane!` | Move a kanban card (exact text match) to another lane. |
| `export_note` | write | `path!`, `format!`, `output` | Export a note to html, pdf, or text inside the vault (output path vault-relative; defaults beside the note). |
| `open_note` | write | `path!`, `new_tab`, `split`, `mode`, `heading` | Open a note in the running GUI: new tab, split right/down, editor mode (block/live-preview/source/reading), heading jump. Fails honestly if the GUI is not running. |
| `rename_note` | destructive | `path!`, `new_path!` | Rename/move a note or file; wikilinks/markdown links across the vault are rewritten to the new name (like the app). |
| `delete_note` | destructive | `path!` | Move a note to the OS trash (recoverable; never permanent). |
| `delete_file` | destructive | `path!` | Move any vault file/folder to the OS trash (recoverable). |
| `todo_delete_card` | destructive | `path!`, `card_id!` | Delete a card from a .todo board by card id. |
| `git_commit` | destructive | `message!` | Stage vault changes and commit with a message. Only files inside the vault are staged. |
| `settings_set` | admin | `scope`, `key!`, `value!` | Write app settings: scope=global|vault, key (dotted for nested, e.g. fonts.zoom, periodic.daily.folder), value (any JSON). Covers theme, editor mode/alignment, zoom, icon size, dev overlay, plugin order/on-off, ribbon, hotkeys… Refuses mcp.* capability keys. Running GUI picks changes up on next launch/vault reload; use command_execute for live actions. |
| `command_execute` | admin | `command!` | Execute any app command by id (see commands_list) in the running GUI via single-instance IPC. Fails honestly if the GUI is not running. |
| `update_check` | admin | — | Check for a MindVault update (network). Reports current/latest; never installs. |
| `ui_open` | admin | `target!`, `path`, `tab` | Open/stage a surface in the running GUI and confirm with its live UI state. Targets: left views `files`/`search`/`bookmarks`/`tags`/`calendar`/`git`/`reports`/`ai`, right panes `outline`/`backlinks`/`links`/`related`/`properties`/`tasks`, `graph`/`graph-local`, `statistics`, `flashcards`, `study`, `terminal`, `daily`, modals `settings` (optional `tab`), `command-palette`, `quick-switcher`, `help`, `mcp-log`, `export`, `pdf-export`, `publish`, `vault-switcher`, `quick-capture`, and files `note`/`todo`/`canvas`/`base` (vault-relative `path` required). Idempotent: an already-open surface stays open. |
| `ui_theme` | admin | `theme`, `appearance` | Set the running GUI's theme and/or appearance live (persisted like a Settings pick), confirmed with its UI state. `theme` is an exact bundled name (`"Coral Dark"`, `"MindVault Default Light Glass"`) or a family name (`"Coral"`) with `appearance` `dark`/`light`; appearance alone switches the current family to its counterpart. |
| `ui_state` | admin | — | Whether the GUI is running and, when it answers, its live UI state (vault, theme/appearance, window size, active note, panels, open modals, settings tab). Never activates the window; no GUI is reported structurally (`gui_running: false`, `state: null`), not as an error. |
| `ui_screenshot` | admin | `path!` | Capture the running GUI window to a `.png` path (absolute or vault-relative). **Currently always fails honestly** — see below. The path is validated first. |

Notes on specific tools:

- **`settings_get` / `settings_set`** read/write the app's state files
  directly (`scope: "global"` = `~/.config/mindvault/state.json`,
  `scope: "vault"` = `<vault>/.mindvault/state.json`), with dotted keys
  (`fonts.zoom`, `periodic.daily.folder`, `theme_name`,
  `default_editing_mode`, plugin/ribbon state, hotkey overrides, …).
  Unknown keys are preserved; a known key with a wrong-typed value is
  refused. A running GUI picks changes up on next launch/vault reload —
  use `command_execute`/`open_note` for live actions. The MCP token
  hash is never returned.
- **`command_execute`** runs any command id from `commands_list`
  (including `plugin:<id>:<command>` and `macro:<name>`) in the running
  GUI through the single-instance IPC. **`open_note`** opens a note
  there (new tab / split right/down / block, live-preview, source or
  reading mode / heading jump). Both fail honestly when the GUI is not
  running; check with `app_status`.
- **`export_note`** writes html/pdf/text inside the vault.
- **`.todo` tools** operate on the plain-JSON board format
  (`docs/todo-format.md`), preserving unknown fields.
- **`ui_open` / `ui_theme` / `ui_state`** talk to the running GUI
  over the single-instance IPC with a reply channel: the GUI
  confirms with its live UI state (`confirmed: true`), so a caller
  staging a surface can verify what is actually up before
  capturing it. Validation (target, settings tab, theme name,
  file existence) happens before forwarding, so bad arguments fail
  identically with or without a GUI. `ui_open` switches the GUI to
  this server's vault first when needed, and is idempotent where
  the underlying app action toggles (graph, quick switcher,
  terminal, vault switcher). Settings tabs are the ids
  `general`, `appearance`, `editor`, `files-links`, `hotkeys`,
  `migration`, `core-plugins`, `templates`, `canvas`, `linter`,
  `ai`, `plugins`, `updates`, `sync`, `about` (also accepted as
  `target: "settings/<tab>"`). If the GUI does not answer within
  8 s the call reports the timeout and the request may still
  apply; a GUI build too old to understand UI requests drops them
  without acking, which is indistinguishable from not running and
  reported as such.
- **`ui_screenshot` cannot capture the live window (yet).** The
  GUI platform layer exposes no window-capture API: bezel-gpui's
  `Window::render_to_image` is test/`test-support`-only and the
  platform default bails ("render_to_image not implemented for
  this platform") — only the headless renderer implements it, and
  shipping `test-support` in the production GUI for one tool (or
  shelling out to OS screenshot tools that need compositor
  permission) was not a trade worth making silently. The tool
  exists so the refusal is explicit and discoverable: it
  validates the `.png` path, asks the GUI, and returns its honest
  error. To photograph the app: stage the surface with
  `ui_open`/`ui_theme`, verify with `ui_state`, then capture with
  an OS screenshot tool — or render headlessly with the `shot`
  example (`cargo run -p markdown-editor --example shot --
  /tmp/shot.png`, `SHOT_*` env seeds). Use `export_note`
  (pdf/html) for rendered note output.

## Resources

| URI | Contents |
| --- | --- |
| `mindvault://vault` | Vault info + counts + granted tiers |
| `mindvault://note/{path}` | A note's markdown (URL-encoded vault-relative path) |
| `mindvault://todo/{path}` | A `.todo` board as JSON |
| `mindvault://tags` | All tags with counts |
| `mindvault://graph` | Link graph nodes/edges |
| `mindvault://stats` | Vault statistics |
| `mindvault://daily` | Today's daily note |
| `mindvault://settings` | Global + vault settings (token hash removed) |
| `mindvault://commands` | Every app command |
| `mindvault://mcp-log` | Recent MCP activity |

## Prompts

`summarize_note` (path), `find_related` (path), `daily_review`,
`triage_tasks`, `weekly_review` — ready-made prompts pre-filled with
the relevant vault data.

## Safety model

- **Tiered, off by default, per vault** (above), optional token.
- **Vault-relative paths only.** Absolute paths, `..`, hidden
  files/folders (`.mindvault/`, `.git/`, …), excluded directories
  (`node_modules`, `target`, …), and symlinks resolving outside the
  vault are refused. Non-note tools accept only their own extensions
  (`.todo`, `.canvas`, `.base`, export formats).
- **Deletes go to the OS trash**, never permanent.
- **Atomic writes** (temp file + rename) everywhere, including
  settings and boards.
- **Size caps:** reads ≤ 2 MiB (flagged `truncated`), writes ≤ 8 MiB,
  log fields truncated and secret-looking values redacted.
- **Live view:** the index rebuilds when files change on disk, so
  notes you edit in the app are visible to the next tool call.
- **Git commit** stages only the vault subtree (`.mindvault/`
  excluded).

## Protocol notes

MCP over stdio: newline-delimited JSON-RPC 2.0. Implements
`initialize` (protocol versions `2024-11-05`, `2025-03-26`,
`2025-06-18`), `ping`, `tools/list`, `tools/call`, `resources/list`,
`resources/templates/list`, `resources/read`, `prompts/list`,
`prompts/get`. Tool results carry both `structuredContent` and the
same payload as JSON text; tool-level failures return `isError: true`
with a message the model can act on. Stdout is the protocol;
diagnostics go to stderr.

## Troubleshooting

- **“the MCP server is disabled for vault …”** — enable it in
  Settings → General for that exact vault folder.
- **Tools missing** — the tier they need is off (see the table), or a
  token is set and `MINDVAULT_MCP_TOKEN` is missing/wrong. Some clients
  cache the tool list; reconnect after changing tiers.
- **“the MindVault GUI is not running”** — `open_note` /
  `command_execute` / `ui_open` / `ui_theme` need the app open
  (for the `ui_*` tools, a GUI build too old to understand UI
  requests looks the same). `ui_state` reports it instead of
  failing.
- **Note not found / ambiguous** — use the vault-relative path from
  `search_notes`/`list_notes`.
