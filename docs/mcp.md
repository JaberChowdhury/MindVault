# MindVault MCP server

MindVault ships a [Model Context Protocol](https://modelcontextprotocol.io)
server so MCP clients — Claude Desktop, Claude Code, and other agents —
can search, read, and (if you allow it) write notes in a vault.

The server is the separate **`mindvault-mcp`** binary, launched by the
client over stdio. It is deliberately not a flag on the GUI app: the
app CLI owns `mindvault …` subcommands, and an MCP client gets a
process whose stdout carries the protocol and nothing else.

```sh
mindvault-mcp /path/to/your/vault
# or: mindvault-mcp --vault /path/to/your/vault
```

## Enable it (off by default, per vault)

Nothing is exposed until you switch it on for a specific vault:

1. Open the vault in MindVault.
2. **Settings → General → MCP server → Enable MCP server for this vault.**
3. Optionally also enable **Allow MCP clients to write** if clients
   should create/update notes. Without it the server is read-only and
   write tools are not even listed.

Both toggles persist immediately in `<vault>/.mindvault/state.json`
(under `mcp`), so they travel with the vault and survive restarts.
Enabling one vault never exposes another — the server only ever sees
the folder it was launched with.

Turning the master switch off revokes access immediately: a running
server re-reads the toggles on every request, lists no tools, and
refuses calls, without needing a client restart. If the server is
launched while disabled it exits with an explanation on stderr (which
your client will show in its MCP logs).

There is intentionally **no command-line flag** to enable access or
grant writes. A client configuration file must not be able to give
itself access you did not switch on in the app.

## Client configuration

Build/install `mindvault-mcp` first (`cargo build -p markdown-editor
--bin mindvault-mcp`), then point your client at it. Use the absolute
path to the binary if it is not on your `PATH`.

### Claude Desktop

In `claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "mindvault": {
      "command": "/absolute/path/to/mindvault-mcp",
      "args": ["/absolute/path/to/your/vault"]
    }
  }
}
```

### Claude Code

```sh
claude mcp add mindvault -- /absolute/path/to/mindvault-mcp /absolute/path/to/your/vault
```

### Other clients

Any MCP client with stdio transport works the same way: command
`mindvault-mcp`, one argument, the vault folder. One server process
serves one vault; add another entry (with a different name) per vault
you want to expose, and enable each vault in its own settings.

## Tools

| Tool | Access | What it does |
| --- | --- | --- |
| `search_notes` | read | Full-text search (title, aliases, tags, headings, frontmatter, body), ranked, with snippets. |
| `read_note` | read | Full markdown including frontmatter, plus tags, aliases, headings. |
| `backlinks` | read | Notes linking to a note via `[[wikilinks]]` or markdown links. |
| `tags` | read | All tags with note counts, or the notes carrying one tag (nested children included). |
| `daily_note` | read (+write to create) | Today's (or a given date's) daily note, following the vault's folder/format/template settings; creates it from the template when missing and write access is on. |
| `list_tasks` | read | Checkbox tasks across the vault with status, dates, priority, tags; filter by status/tag/due date/note. |
| `create_note` | write | Create a note (parent folders are created); fails if it already exists. |
| `update_note` | write | `append` markdown to a note, or `replace` its whole content. |

Note paths are vault-relative (`Projects/Plan.md`); a bare title or
frontmatter alias also resolves when it is unique, Obsidian-style.

## Safety model

- **Capability-gated, off by default** (above). Read and write are
  separate toggles.
- **Vault-relative paths only.** Absolute paths, `..`, hidden
  files/folders (`.mindvault/`, `.git/`, …), excluded directories
  (`node_modules`, `target`, …), non-`.md` files, and symlinks that
  resolve outside the vault are refused for both reading and writing.
  A daily-notes or templates folder configured outside the vault is
  likewise not served over MCP.
- **Atomic writes.** Creates/updates go through the same
  temp-file-and-rename write as the app's saves, so a crashed client
  cannot truncate a note.
- **Size caps.** Reads return at most 2 MiB (flagged `truncated`);
  writes accept at most 8 MiB.
- **Live view.** The server indexes the vault with the same index the
  app searches and rebuilds it when files change on disk, so notes
  you edit in the app are visible to the next tool call.

## Protocol notes

- MCP over stdio: newline-delimited JSON-RPC 2.0. Implements
  `initialize` (protocol versions `2024-11-05`, `2025-03-26`,
  `2025-06-18`), `ping`, `tools/list`, and `tools/call`. No resources
  or prompts yet.
- Tool results carry both `structuredContent` and the same payload as
  JSON text. Tool-level failures (bad path, capability off, …) return
  `isError: true` with a message the model can act on.
- Stdout is the protocol; diagnostics go to stderr.

## Troubleshooting

- **“the MCP server is disabled for vault …”** — enable it in
  Settings → General for that exact vault folder, then restart the
  client connection.
- **Write tools missing** — enable “Allow MCP clients to write” (and
  reconnect, or just retry: capabilities are re-read per request, but
  some clients cache the tool list).
- **Note not found / ambiguous** — use the vault-relative path from
  `search_notes` results instead of a bare title.
