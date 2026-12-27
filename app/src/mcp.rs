//! Model Context Protocol (MCP) server for one MindVault vault.
//!
//! Transport is the MCP stdio transport: newline-delimited JSON-RPC 2.0
//! on stdin/stdout, diagnostics on stderr only. The entry point is the
//! separate `mindvault-mcp` binary (`app/src/bin/mindvault-mcp.rs`), not
//! a flag on the GUI binary, so the app CLI can own `mindvault …`
//! subcommands without either surface constraining the other, and so an
//! MCP client launches a small dedicated process whose stdout is the
//! protocol and nothing else. See `docs/mcp.md` for client setup.
//!
//! Capability tiers (per vault, all off by default): the toggles live
//! in Settings → General → MCP server and persist in
//! `<vault>/.mindvault/state.json` under `mcp` (see
//! `vault_config::McpSettings`).
//!
//! * `enabled` — the *read* tier: search/read/list/graph/stats/settings
//!   read/commands list/git status/diagnostics, resources and prompts.
//!   Off: the binary refuses to start, and a running server stops
//!   listing or answering as soon as the toggle goes off (settings are
//!   re-read on every request, so revocation is immediate).
//! * `allow_write` — create/update notes, folders, properties, tasks,
//!   templates, `.todo` cards, canvas/base/kanban edits, exports, and
//!   opening notes in the running GUI.
//! * `allow_destructive` — delete (to the OS trash, never permanent),
//!   rename/move, todo card delete, git commit.
//! * `allow_admin` — write settings (theme/editor/plugins/zoom/…),
//!   execute any app command in the running GUI, drive its UI
//!   (`ui_open` / `ui_theme` / `ui_state` / `ui_screenshot`), update
//!   check. This is
//!   the "control the entire app" tier; `settings_set` still refuses to
//!   touch the `mcp.*` capability keys themselves, so no tier can widen
//!   its own access.
//! * Optional access token: Settings can generate one (only its
//!   SHA-256 is stored); the client presents it via the
//!   `MINDVAULT_MCP_TOKEN` environment variable in its server config.
//!
//! Tools above the granted tier are not even listed. Every request is
//! appended to `<vault>/.mindvault/mcp-log.jsonl` (see `mcp_log.rs`),
//! which the GUI's live MCP log modal tails.
//!
//! There is deliberately no command-line flag to widen these
//! capabilities: a client configuration file must not be able to grant
//! itself access the user did not switch on in the app.
//!
//! Safety: every path argument is vault-relative (a bare note title or
//! alias also resolves, Obsidian-style). Absolute paths, `..`, hidden
//! components (`.mindvault/…`, `.git/…`), skipped directories
//! (`node_modules`, `target`, …), non-`.md` files, and symlinks that
//! resolve outside the vault are all refused. Writes go through
//! `save::atomic_write`, so a crashed client cannot truncate a note.
//!
//! The server holds a `VaultIndex` (the same index the app searches)
//! and rebuilds it when a cheap path/size/mtime fingerprint of the
//! vault's `.md` files changes, so notes edited in the app — or by any
//! other tool — are visible to the next tool call without a restart.
//!
//! Bezel note: nothing here is reused from the vendored Bezel crates
//! because none of them speak MCP — `bezel-agent` is chat-client
//! cosmetics (orbs/avatars) and `ui::automation` exposes a window's
//! accessibility tree, which is the right tool for UI automation but
//! not for vault access from an external client process.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, Write as _};
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use crate::vault_config::{self, McpSettings};
use crate::vault_index::{IndexedNote, VaultIndex};

/// The MCP protocol revision this server implements. A client asking
/// for one of [`SUPPORTED_PROTOCOL_VERSIONS`] gets its own version
/// echoed back; anything else is answered with this one, per spec.
pub const PROTOCOL_VERSION: &str = "2025-03-26";
const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2024-11-05", "2025-03-26", "2025-06-18"];

/// Cap on note content returned by `read_note` / `daily_note`.
const MAX_READ_BYTES: usize = 2 * 1024 * 1024;
/// Cap on content accepted by `create_note` / `update_note`.
const MAX_WRITE_BYTES: usize = 8 * 1024 * 1024;

/// Capability tier a tool needs. Ordered: each tier is a separate
/// Settings toggle; a higher tier does not imply the lower ones
/// (write without destructive is the common agent setup).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tier {
    Read,
    Write,
    Destructive,
    Admin,
}

impl Tier {
    fn label(self) -> &'static str {
        match self {
            Tier::Read => "read",
            Tier::Write => "write",
            Tier::Destructive => "destructive",
            Tier::Admin => "admin",
        }
    }

    fn allowed(self, settings: &McpSettings) -> bool {
        match self {
            Tier::Read => settings.enabled,
            Tier::Write => settings.can_write(),
            Tier::Destructive => settings.can_destructive(),
            Tier::Admin => settings.can_admin(),
        }
    }

    /// The Settings toggle that grants this tier, for error messages.
    fn toggle(self) -> &'static str {
        match self {
            Tier::Read => "Enable MCP server for this vault",
            Tier::Write => "Allow MCP clients to write",
            Tier::Destructive => "Allow destructive MCP actions",
            Tier::Admin => "Allow MCP admin control",
        }
    }
}

/// One tool: name, tier, description, argument names (`!` = required).
/// Argument schemas come from [`arg_schema`], shared by name.
struct ToolSpec {
    name: &'static str,
    tier: Tier,
    description: &'static str,
    args: &'static [&'static str],
}

const fn tool(
    name: &'static str,
    tier: Tier,
    description: &'static str,
    args: &'static [&'static str],
) -> ToolSpec {
    ToolSpec {
        name,
        tier,
        description,
        args,
    }
}

use Tier::{Admin, Destructive, Read, Write};

const TOOLS: &[ToolSpec] = &[
    // ---- read: vault ----
    tool(
        "vault_info",
        Read,
        "Vault name/path, note/folder/tag/link counts, MCP tiers granted, app version, whether the GUI is running.",
        &[],
    ),
    tool(
        "list_files",
        Read,
        "List vault files/folders (all kinds: notes, canvas, base, todo, attachments). Optional folder prefix and extension filter.",
        &["folder", "extension", "limit"],
    ),
    tool(
        "list_notes",
        Read,
        "List notes with title, tags, aliases, heading count; sorted by path. Optional folder prefix.",
        &["folder", "limit"],
    ),
    tool(
        "search_notes",
        Read,
        "Ranked full-text search (BM25) over notes + extracted PDF text. Obsidian operators: path:, file:, tag:, line:, section:, task:, /regex/, -negation, OR, \"phrase\", [property:value].",
        &["query!", "limit"],
    ),
    tool(
        "read_note",
        Read,
        "Full markdown (frontmatter included) + tags, aliases, headings, properties. Path vault-relative or unique title/alias.",
        &["path!"],
    ),
    tool(
        "outgoing_links",
        Read,
        "Links from a note (wikilinks/markdown, embeds, fragments), resolved to vault paths where possible.",
        &["path!"],
    ),
    tool(
        "backlinks",
        Read,
        "Notes linking to a note via [[wikilinks]] or markdown links.",
        &["path!"],
    ),
    tool(
        "tags",
        Read,
        "All tags with counts, or with `tag`: notes carrying it (nested children included).",
        &["tag"],
    ),
    tool(
        "properties_get",
        Read,
        "Frontmatter properties of a note as typed key/value pairs; or with no path, every property key in the vault with counts.",
        &["path"],
    ),
    tool(
        "graph",
        Read,
        "Link graph: nodes (path/title/degree/tags) and edges. Optional center+depth for a local graph, limit caps nodes by degree.",
        &["path", "depth", "limit"],
    ),
    tool(
        "stats",
        Read,
        "Vault statistics: notes, words, characters, links, tags, tasks open/done, orphans, largest notes.",
        &[],
    ),
    tool(
        "daily_note",
        Read,
        "Daily note for a date (default today) per vault folder/format/template settings; creates it when missing and write tier is on (create=false to only look).",
        &["date", "create"],
    ),
    tool(
        "periodic_note",
        Read,
        "Weekly/monthly/quarterly/yearly note for a date, same rules as daily_note.",
        &["period!", "date", "create"],
    ),
    tool(
        "list_templates",
        Read,
        "Templates in the configured templates folder (name + relative path).",
        &[],
    ),
    tool(
        "list_tasks",
        Read,
        "Checkbox tasks across the vault with status/dates/priority/tags, due-date sorted. Filters: status, path, tag, due_before/after.",
        &["status", "path", "tag", "due_before", "due_after", "limit"],
    ),
    // ---- read: boards & files ----
    tool(
        "todo_list",
        Read,
        "List .todo boards in the vault with column/card counts.",
        &[],
    ),
    tool(
        "todo_read",
        Read,
        "Read a .todo board: columns and cards (title, markdown description, priority, due, labels, checklist progress).",
        &["path!"],
    ),
    tool(
        "canvas_read",
        Read,
        "Read a .canvas board: nodes (text/file/link/group) and edges as JSON Canvas.",
        &["path!"],
    ),
    tool(
        "base_read",
        Read,
        "Read a .base file: views, filters, formulas, properties, raw YAML.",
        &["path!"],
    ),
    tool(
        "base_query",
        Read,
        "Run a .base view query over vault notes and return result rows.",
        &["path!", "view", "limit"],
    ),
    tool(
        "kanban_read",
        Read,
        "Read a kanban board note: lanes and cards.",
        &["path!"],
    ),
    // ---- read: app ----
    tool(
        "settings_get",
        Read,
        "Read app settings: scope=global (theme, editor, fonts/zoom, plugins, hotkeys…) or vault (periodic, templates, graph, ribbon/plugin state…). Optional key for one value. MCP token hash is never returned.",
        &["scope", "key"],
    ),
    tool(
        "commands_list",
        Read,
        "Every app command (id, title, category, description, default hotkey). Optional query filter. Execute with command_execute (admin).",
        &["query"],
    ),
    tool(
        "git_status",
        Read,
        "Git status of the vault repo: branch, ahead/behind, changed files by section.",
        &[],
    ),
    tool(
        "git_history",
        Read,
        "Recent commits, optionally for one file.",
        &["path", "limit"],
    ),
    tool(
        "diagnostics",
        Read,
        "Diagnostics report (version, platform, log tail, last error) + MCP log summary + index size. No note contents.",
        &[],
    ),
    tool(
        "mcp_log",
        Read,
        "Recent MCP activity log entries (the same log the GUI modal shows).",
        &["limit", "errors_only"],
    ),
    tool(
        "app_status",
        Read,
        "Whether the MindVault GUI is running (single-instance IPC reachable), app version, granted MCP tiers.",
        &[],
    ),
    // ---- write ----
    tool(
        "create_note",
        Write,
        "Create a note (parent folders created); fails if it exists. Content defaults to a title heading.",
        &["path!", "content"],
    ),
    tool(
        "update_note",
        Write,
        "Append markdown to a note, or replace its whole content (read first if frontmatter matters).",
        &["path!", "mode!", "content!"],
    ),
    tool(
        "create_folder",
        Write,
        "Create a folder in the vault.",
        &["path!"],
    ),
    tool(
        "properties_set",
        Write,
        "Set/add a frontmatter property (string, number, boolean, list, or null to clear). Other properties and body preserved byte-for-byte.",
        &["path!", "key!", "value!"],
    ),
    tool(
        "properties_remove",
        Write,
        "Remove a frontmatter property.",
        &["path!", "key!"],
    ),
    tool(
        "task_add",
        Write,
        "Add a checkbox task to a note (appended, or under a heading). Optional due date, priority, tags.",
        &["path!", "description!", "due", "priority", "heading"],
    ),
    tool(
        "task_toggle",
        Write,
        "Toggle a task's checkbox by note path + line (from list_tasks). Recurring tasks spawn the next occurrence, like the app.",
        &["path!", "line!"],
    ),
    tool(
        "create_from_template",
        Write,
        "Create a note from a template ({{title}}/{{date}}/{{time}} expanded).",
        &["template!", "path!"],
    ),
    tool(
        "todo_create",
        Write,
        "Create a .todo board with Todo/In Progress/Finished columns (or custom column titles).",
        &["path!", "title", "columns"],
    ),
    tool(
        "todo_add_card",
        Write,
        "Add a card to a .todo board column (by column id or title; default first column).",
        &[
            "path!",
            "title!",
            "column",
            "description",
            "priority",
            "due",
            "labels",
            "color",
        ],
    ),
    tool(
        "todo_update_card",
        Write,
        "Update a .todo card's fields by card id.",
        &[
            "path!",
            "card_id!",
            "title",
            "description",
            "priority",
            "due",
            "labels",
            "color",
        ],
    ),
    tool(
        "todo_move_card",
        Write,
        "Move a .todo card to another column (by id or title), optionally at an index.",
        &["path!", "card_id!", "column!", "index"],
    ),
    tool(
        "canvas_create",
        Write,
        "Create an empty .canvas board, optionally with initial nodes/edges JSON.",
        &["path!", "nodes", "edges"],
    ),
    tool(
        "canvas_add_node",
        Write,
        "Add a text/file/link node to a .canvas board.",
        &["path!", "kind!", "text", "file", "url", "x", "y"],
    ),
    tool(
        "base_create",
        Write,
        "Create a .base file (default table view, or supplied YAML).",
        &["path!", "content"],
    ),
    tool(
        "kanban_add_card",
        Write,
        "Add a card to a kanban lane (lane created if missing).",
        &["path!", "lane!", "text!"],
    ),
    tool(
        "kanban_move_card",
        Write,
        "Move a kanban card (exact text match) to another lane.",
        &["path!", "text!", "lane!"],
    ),
    tool(
        "export_note",
        Write,
        "Export a note to html, pdf, or text inside the vault (output path vault-relative; defaults beside the note).",
        &["path!", "format!", "output"],
    ),
    tool(
        "open_note",
        Write,
        "Open a note in the running GUI: new tab, split right/down, editor mode (block/live-preview/source/reading), heading jump. Fails honestly if the GUI is not running.",
        &["path!", "new_tab", "split", "mode", "heading"],
    ),
    // ---- destructive ----
    tool(
        "rename_note",
        Destructive,
        "Rename/move a note or file; wikilinks/markdown links across the vault are rewritten to the new name (like the app).",
        &["path!", "new_path!"],
    ),
    tool(
        "delete_note",
        Destructive,
        "Move a note to the OS trash (recoverable; never permanent).",
        &["path!"],
    ),
    tool(
        "delete_file",
        Destructive,
        "Move any vault file/folder to the OS trash (recoverable).",
        &["path!"],
    ),
    tool(
        "todo_delete_card",
        Destructive,
        "Delete a card from a .todo board by card id.",
        &["path!", "card_id!"],
    ),
    tool(
        "git_commit",
        Destructive,
        "Stage vault changes and commit with a message. Only files inside the vault are staged.",
        &["message!"],
    ),
    // ---- admin ----
    tool(
        "settings_set",
        Admin,
        "Write app settings: scope=global|vault, key (dotted for nested, e.g. fonts.zoom, periodic.daily.folder), value (any JSON). Covers theme, editor mode/alignment, zoom, icon size, line height (fonts.line_height), dev overlay, plugin order/on-off, ribbon, hotkeys… Refuses mcp.* capability keys. Running GUI picks changes up on next launch/vault reload; use command_execute for live actions.",
        &["scope", "key!", "value!"],
    ),
    tool(
        "command_execute",
        Admin,
        "Execute any app command by id (see commands_list) in the running GUI via single-instance IPC. Fails honestly if the GUI is not running.",
        &["command!"],
    ),
    tool(
        "update_check",
        Admin,
        "Check for a MindVault update (network). Reports current/latest; never installs.",
        &[],
    ),
    tool(
        "ui_open",
        Admin,
        "Open/stage a surface in the running GUI and confirm with its UI state: target is a sidebar view (files/search/bookmarks/tags/calendar/git/reports/ai), right pane (outline/backlinks/links/related/properties/tasks), graph/graph-local, statistics, flashcards, study, terminal, daily, a modal (settings with optional tab, command-palette, quick-switcher, help, mcp-log, export, pdf-export, publish, vault-switcher, quick-capture), or a file (note/todo/canvas/base with vault-relative path). Idempotent: an already-open surface stays open. Fails honestly if the GUI is not running.",
        &["target!", "path", "tab"],
    ),
    tool(
        "ui_theme",
        Admin,
        "Set the running GUI's theme and/or appearance live (persisted like a Settings pick) and confirm with its UI state. theme is an exact bundled theme name (e.g. \"Coral Dark\", \"MindVault Default Light Glass\") or a family name (\"Coral\") combined with appearance dark/light; appearance alone switches the current family to its dark/light counterpart. Fails honestly if the GUI is not running.",
        &["theme", "appearance"],
    ),
    tool(
        "ui_state",
        Admin,
        "Report whether the GUI is running and, when it answers on the reply channel, its live UI state (vault, theme/appearance, window size, active note, panels, open modals, settings tab). Never activates the window. When no GUI answers, gui_running is false and state is null — that is the honest answer, not an error.",
        &[],
    ),
    tool(
        "ui_screenshot",
        Admin,
        "Capture the running GUI window to a .png path (absolute, or vault-relative). Currently always fails honestly: the live platform window exposes no capture API (render_to_image exists only in the headless/test renderer). Stage with ui_open/ui_theme and capture with an OS screenshot tool, or use the headless shot example. The path is validated first.",
        &["path!"],
    ),
];

/// Canonical `ui_open` targets (the GUI handler in
/// `app/publish_pane.rs` matches the same ids). Aliases a caller
/// might naturally type are folded onto these by
/// [`normalize_ui_target`].
const UI_OPEN_TARGETS: &[&str] = &[
    // Left sidebar views.
    "files",
    "search",
    "bookmarks",
    "tags",
    "calendar",
    "git",
    "reports",
    "ai",
    // Right inspector panes.
    "outline",
    "backlinks",
    "links",
    "related",
    "properties",
    "tasks",
    // Center surfaces.
    "graph",
    "graph-local",
    "statistics",
    "flashcards",
    "study",
    "terminal",
    "daily",
    // Modals / overlays.
    "settings",
    "command-palette",
    "quick-switcher",
    "help",
    "mcp-log",
    "export",
    "pdf-export",
    "publish",
    "vault-switcher",
    "quick-capture",
    // Files (vault-relative `path` required).
    "note",
    "todo",
    "canvas",
    "base",
];

/// Targets that open a vault file and therefore require `path`.
const UI_FILE_TARGETS: &[&str] = &["note", "todo", "canvas", "base"];

fn tool_spec(name: &str) -> Option<&'static ToolSpec> {
    TOOLS.iter().find(|spec| spec.name == name)
}

/// JSON Schema for one argument name, shared across tools.
fn arg_schema(name: &str) -> Value {
    let string = |description: &str| json!({ "type": "string", "description": description });
    match name {
        "path" | "new_path" | "output" => string(
            "Vault-relative path (e.g. \"Projects/Plan.md\"); a bare note title/alias also resolves where a note is meant.",
        ),
        "folder" => string("Vault-relative folder prefix."),
        "content" | "description" | "text" => string("Markdown / text content."),
        "query" => string("Search query or filter text."),
        "title" | "heading" | "lane" | "column" | "template" | "key" | "card_id" | "command"
        | "message" | "view" | "file" | "url" | "color" => string(name),
        "tag" => string("Tag, with or without leading #."),
        "date" | "due" | "due_before" | "due_after" => string("Date as YYYY-MM-DD."),
        "limit" | "depth" | "line" | "index" | "x" | "y" => {
            json!({ "type": "integer", "description": name })
        }
        "create" | "new_tab" | "errors_only" => json!({ "type": "boolean", "description": name }),
        "mode" => {
            json!({ "type": "string", "description": "append|replace for update_note; block|live-preview|source|reading for open_note." })
        }
        "status" => {
            json!({ "type": "string", "enum": ["open", "done", "cancelled", "all"], "default": "open" })
        }
        "period" => {
            json!({ "type": "string", "enum": ["daily", "weekly", "monthly", "quarterly", "yearly"] })
        }
        "priority" => {
            json!({ "type": "string", "enum": ["low", "medium", "high", "urgent", "none"] })
        }
        "format" => json!({ "type": "string", "enum": ["html", "pdf", "text"] }),
        "kind" => json!({ "type": "string", "enum": ["text", "file", "link"] }),
        "split" => json!({ "type": "string", "enum": ["right", "down"] }),
        "scope" => json!({ "type": "string", "enum": ["global", "vault"], "default": "global" }),
        "extension" => string("File extension filter, e.g. \"md\", \"canvas\", \"todo\"."),
        "target" => json!({
            "type": "string",
            "description": "UI surface to open (see ui_open description for the full list).",
            "enum": UI_OPEN_TARGETS,
        }),
        "tab" => json!({
            "type": "string",
            "description": "Settings tab id for ui_open target=settings.",
            "enum": crate::settings::SettingsTab::ALL.iter().map(|tab| tab.id()).collect::<Vec<_>>(),
        }),
        "theme" => {
            string("Exact bundled theme name (e.g. \"Coral Dark\") or family name (\"Coral\").")
        }
        "appearance" => json!({ "type": "string", "enum": ["dark", "light"] }),
        "labels" | "columns" => {
            json!({ "type": "array", "items": { "type": "string" }, "description": name })
        }
        "nodes" | "edges" => {
            json!({ "type": "array", "items": { "type": "object" }, "description": "JSON Canvas nodes/edges." })
        }
        "value" => {
            json!({ "description": "Any JSON value (string, number, boolean, array, object, null)." })
        }
        _ => string(name),
    }
}

/// A fresh access token for Settings to show once (only its SHA-256
/// is stored; the client presents it via `MINDVAULT_MCP_TOKEN`).
pub fn generate_token() -> String {
    format!("mv-{}-{}", new_id("mcp"), new_id("tok"))
}

/// One MCP server bound to one vault. Constructing it does not check
/// the capability toggles (so tests can drive a disabled server);
/// [`run_cli`] refuses to serve a disabled vault, and `tools/list` /
/// `tools/call` re-check on every request.
pub struct McpServer {
    /// Canonical vault root; every resolved path is checked against it.
    vault: PathBuf,
    index: VaultIndex,
    fingerprint: u64,
    /// Ranked-search engine, synced incrementally per fingerprint.
    search_engine: crate::search::SearchEngine,
    /// Client name/version from `initialize`, for the activity log.
    client: Option<String>,
    /// Token presented via `MINDVAULT_MCP_TOKEN` (checked against the
    /// stored hash when the user set one).
    presented_token: Option<String>,
}

impl McpServer {
    /// Open `vault` and build the note index. Blocking file IO.
    pub fn new(vault: &Path) -> Result<Self, String> {
        let vault = std::fs::canonicalize(vault)
            .map_err(|error| format!("cannot open vault {}: {error}", vault.display()))?;
        if !vault.is_dir() {
            return Err(format!("vault {} is not a folder", vault.display()));
        }
        let index = VaultIndex::build(&vault);
        let fingerprint = vault_fingerprint(&vault);
        Ok(Self {
            vault,
            index,
            fingerprint,
            search_engine: crate::search::SearchEngine::default(),
            client: None,
            presented_token: std::env::var("MINDVAULT_MCP_TOKEN")
                .ok()
                .filter(|token| !token.is_empty()),
        })
    }

    /// The vault's current MCP capability toggles, read fresh from
    /// `<vault>/.mindvault/state.json` (defaults: everything off).
    pub(crate) fn settings(&self) -> McpSettings {
        vault_config::load_mcp_settings(&self.vault)
    }

    /// Handle one newline-delimited JSON-RPC message. Returns the
    /// response line to write, or `None` for notifications.
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        let response = match serde_json::from_str::<Value>(line) {
            Ok(request) => self.handle(&request),
            Err(error) => Some(rpc_error(
                Value::Null,
                -32700,
                &format!("parse error: {error}"),
            )),
        };
        response.map(|value| value.to_string())
    }

    /// Handle one parsed JSON-RPC request object.
    pub fn handle(&mut self, request: &Value) -> Option<Value> {
        let Some(object) = request.as_object() else {
            return Some(rpc_error(
                Value::Null,
                -32600,
                "invalid request: expected a JSON-RPC object",
            ));
        };
        let id = object.get("id").cloned();
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return id.map(|id| rpc_error(id, -32600, "invalid request: jsonrpc must be \"2.0\""));
        }
        let Some(method) = object.get("method").and_then(Value::as_str) else {
            return id.map(|id| rpc_error(id, -32600, "invalid request: missing method"));
        };
        let params = object.get("params").cloned().unwrap_or_else(|| json!({}));
        match method {
            "initialize" => id.map(|id| rpc_result(id, self.initialize(&params))),
            "ping" => id.map(|id| rpc_result(id, json!({}))),
            "tools/list" => id.map(|id| rpc_result(id, json!({ "tools": self.tool_list() }))),
            "tools/call" => id.map(|id| self.call_tool(id, &params)),
            "resources/list" => {
                id.map(|id| rpc_result(id, json!({ "resources": self.resource_list() })))
            }
            "resources/templates/list" => {
                id.map(|id| rpc_result(id, json!({ "resourceTemplates": resource_templates() })))
            }
            "resources/read" => id.map(|id| self.read_resource(id, &params)),
            "prompts/list" => {
                id.map(|id| rpc_result(id, json!({ "prompts": prompt_definitions() })))
            }
            "prompts/get" => id.map(|id| self.get_prompt(id, &params)),
            // Notifications (initialized, cancelled, …) take no reply.
            _ if id.is_none() => None,
            _ => id.map(|id| rpc_error(id, -32601, &format!("method not found: {method}"))),
        }
    }

    fn initialize(&mut self, params: &Value) -> Value {
        let asked = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&asked) {
            asked
        } else {
            PROTOCOL_VERSION
        };
        if let Some(info) = params.get("clientInfo") {
            let name = info.get("name").and_then(Value::as_str).unwrap_or("client");
            let version = info.get("version").and_then(Value::as_str).unwrap_or("");
            self.client = Some(format!("{name} {version}").trim().to_string());
        }
        let settings = self.settings();
        let mut tiers = vec!["read"];
        if settings.can_write() {
            tiers.push("write");
        }
        if settings.can_destructive() {
            tiers.push("destructive");
        }
        if settings.can_admin() {
            tiers.push("admin");
        }
        let access = tiers.join("+");
        self.log("initialize", None, None, Ok(json!({ "tiers": access })));
        json!({
            "protocolVersion": version,
            "capabilities": {
                "tools": { "listChanged": false },
                "resources": { "listChanged": false },
                "prompts": { "listChanged": false },
            },
            "serverInfo": {
                "name": "mindvault",
                "title": "MindVault",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "instructions": format!(
                "MindVault vault at {} ({access} access; the user controls these \
                 tiers in MindVault Settings \u{2192} General \u{2192} MCP server, and \
                 tools above the granted tier are not listed). Note paths are \
                 vault-relative like \"Projects/Plan.md\"; a bare title or alias \
                 also resolves. Start with vault_info, search_notes or list_notes; \
                 graph/stats for structure; commands_list + command_execute (admin) \
                 and open_note (write) drive the running GUI; ui_open/ui_theme/\
                 ui_state (admin) stage and verify its surfaces; settings_get/set \
                 cover theme/editor/plugins. Resources: mindvault://vault, \
                 mindvault://note/{{path}}, mindvault://tags, mindvault://graph, \
                 mindvault://stats, mindvault://daily, mindvault://settings, \
                 mindvault://commands. Every call is logged for the user.",
                self.vault.display()
            ),
        })
    }

    /// Token gate: when the user set a token, the presented
    /// `MINDVAULT_MCP_TOKEN` must hash to the stored value.
    fn token_ok(&self, settings: &McpSettings) -> bool {
        match &settings.token_hash {
            None => true,
            Some(hash) => self
                .presented_token
                .as_deref()
                .is_some_and(|token| crate::sync::sha256_hex(token.as_bytes()) == *hash),
        }
    }

    /// Append one activity-log entry (best-effort, redacted).
    fn log(
        &self,
        tool: &str,
        tier: Option<Tier>,
        args: Option<&Value>,
        outcome: Result<Value, String>,
    ) {
        self.log_timed(tool, tier, args, outcome, 0);
    }

    fn log_timed(
        &self,
        tool: &str,
        tier: Option<Tier>,
        args: Option<&Value>,
        outcome: Result<Value, String>,
        duration_ms: u64,
    ) {
        let (status, result) = match &outcome {
            Ok(value) => ("ok", crate::mcp_log::sanitize(value)),
            Err(message) => ("error", crate::mcp_log::truncate(message)),
        };
        crate::mcp_log::append(
            &self.vault,
            &crate::mcp_log::McpLogEntry {
                time: crate::mcp_log::now_stamp(),
                tool: tool.to_string(),
                client: self.client.clone(),
                duration_ms,
                status: status.to_string(),
                tier: tier.map(|tier| tier.label().to_string()),
                args: args.map(crate::mcp_log::sanitize),
                result: Some(result),
            },
        );
    }

    /// The tools this vault's capabilities currently allow. A disabled
    /// vault lists none; write tools appear only with write access.
    fn tool_list(&self) -> Vec<Value> {
        let settings = self.settings();
        if !settings.enabled || !self.token_ok(&settings) {
            return Vec::new();
        }
        TOOLS
            .iter()
            .filter(|spec| spec.tier.allowed(&settings))
            .map(tool_definition)
            .collect()
    }

    fn call_tool(&mut self, id: Value, params: &Value) -> Value {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return rpc_error(id, -32602, "invalid params: tools/call needs a tool name");
        };
        let name = name.to_string();
        let Some(spec) = tool_spec(&name) else {
            return rpc_error(id, -32602, &format!("unknown tool: {name}"));
        };
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return rpc_error(id, -32602, "invalid params: arguments must be an object");
        }
        // Capability gate, re-read per call so toggling a setting in
        // the app revokes (or grants) access for a running server.
        let settings = self.settings();
        let started = std::time::Instant::now();
        let outcome = if !settings.enabled {
            Err("the MCP server is disabled for this vault; enable it in \
                 MindVault Settings \u{2192} General \u{2192} MCP server"
                .to_string())
        } else if !self.token_ok(&settings) {
            Err(
                "MCP access token missing or wrong: set MINDVAULT_MCP_TOKEN \
                 in this server's client configuration to the token shown \
                 in MindVault Settings \u{2192} General \u{2192} MCP server"
                    .to_string(),
            )
        } else if !spec.tier.allowed(&settings) {
            Err(format!(
                "the {} tier is disabled for this vault; enable \"{}\" in \
                 MindVault Settings \u{2192} General \u{2192} MCP server",
                spec.tier.label(),
                spec.tier.toggle()
            ))
        } else {
            self.refresh_if_changed();
            self.dispatch(&name, &arguments, &settings)
        };
        let duration_ms = started.elapsed().as_millis() as u64;
        self.log_timed(
            &name,
            Some(spec.tier),
            Some(&arguments),
            outcome.clone(),
            duration_ms,
        );
        match outcome {
            Ok(structured) => rpc_result(id, tool_ok(structured)),
            Err(message) => rpc_result(id, tool_error(&message)),
        }
    }

    fn dispatch(
        &mut self,
        name: &str,
        args: &Value,
        settings: &McpSettings,
    ) -> Result<Value, String> {
        match name {
            "search_notes" => self.search_notes(args),
            "read_note" => self.read_note(args),
            "create_note" => self.create_note(args),
            "update_note" => self.update_note(args),
            "backlinks" => self.backlinks(args),
            "tags" => self.tags(args),
            "daily_note" => self.daily_note(args, settings),
            "list_tasks" => self.list_tasks(args),
            _ => self.dispatch_full(name, args, settings),
        }
    }

    /// Rebuild the index when the vault's `.md` files changed on disk
    /// (edited in the app, synced, written by another tool, …).
    fn refresh_if_changed(&mut self) {
        let fingerprint = vault_fingerprint(&self.vault);
        if fingerprint != self.fingerprint {
            self.index = VaultIndex::build(&self.vault);
            self.fingerprint = fingerprint;
        }
    }

    fn note_written(&mut self, path: &Path) {
        self.index.index_file(path);
        self.fingerprint = vault_fingerprint(&self.vault);
    }

    // ---- tools ------------------------------------------------------

    fn search_notes(&mut self, args: &Value) -> Result<Value, String> {
        let query = required_str(args, "query")?;
        if query.trim().is_empty() {
            return Err("query must not be empty".to_string());
        }
        let limit = optional_usize(args, "limit", 20, 100)?;
        // Ranked search with Obsidian operators (see `search.rs`):
        // BM25 over notes + extracted PDF text, synced incrementally
        // whenever the vault fingerprint moved.
        let hits = crate::search::search_vault(
            &mut self.search_engine,
            self.fingerprint,
            &self.vault,
            &self.index,
            query,
            usize::MAX,
        )?;
        let total = hits.len();
        let results: Vec<Value> = hits
            .into_iter()
            .take(limit)
            .map(|hit| {
                let entry = self.index.get(&hit.path);
                json!({
                    "path": hit.rel_path,
                    "title": hit.title,
                    "score": hit.score,
                    "kind": match hit.kind {
                        crate::search::DocKind::Pdf => "pdf",
                        crate::search::DocKind::Note => "note",
                    },
                    "snippet": hit
                        .snippets
                        .first()
                        .map(|s| s.text.clone())
                        .unwrap_or_default(),
                    "tags": entry.map(|e| e.tags.clone()).unwrap_or_default(),
                })
            })
            .collect();
        Ok(json!({
            "query": query,
            "total": total,
            "count": results.len(),
            "results": results,
        }))
    }

    fn read_note(&self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let (content, truncated) = read_capped(&path)?;
        let entry = self.index.get(&path);
        let parsed;
        let entry = match entry {
            Some(entry) => entry,
            None => {
                parsed = IndexedNote::parse(path.clone(), title_of(&path), &content);
                &parsed
            }
        };
        Ok(json!({
            "path": self.relative(&path),
            "title": entry.title,
            "content": content,
            "truncated": truncated,
            "tags": entry.tags,
            "aliases": entry.aliases,
            "properties": crate::properties::parse(entry.frontmatter.as_deref())
                .into_iter()
                .map(|property| json!({
                    "key": property.key,
                    "value": prop_value_json(&property.value),
                }))
                .collect::<Vec<_>>(),
            "headings": entry.headings.iter()
                .map(|(level, text)| json!({ "level": level, "text": text }))
                .collect::<Vec<_>>(),
        }))
    }

    fn create_note(&mut self, args: &Value) -> Result<Value, String> {
        // A `.todo` path creates a board (basic JSON, default
        // columns), never a markdown note.
        if crate::todo_format::is_todo_name(required_str(args, "path")?) {
            if matches!(args.get("content"), Some(Value::String(text)) if !text.trim().is_empty()) {
                return Err(
                    "a .todo board is created with the default columns; content does not apply"
                        .to_string(),
                );
            }
            return self.todo_create(args);
        }
        let path = self.validate_relative(required_str(args, "path")?)?;
        if std::fs::symlink_metadata(&path).is_ok() {
            return Err(format!("note already exists: {}", self.relative(&path)));
        }
        let content = match args.get("content") {
            None | Some(Value::Null) => format!("# {}\n\n", title_of(&path)),
            Some(Value::String(text)) => text.clone(),
            Some(_) => return Err("content must be a string".to_string()),
        };
        check_write_size(&content)?;
        ensure_parent_inside(&self.vault, &path)?;
        crate::save::atomic_write(&path, &content)
            .map_err(|error| format!("cannot create {}: {error}", self.relative(&path)))?;
        self.note_written(&path);
        Ok(json!({
            "path": self.relative(&path),
            "title": title_of(&path),
            "created": true,
            "bytes": content.len(),
        }))
    }

    fn update_note(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let mode = required_str(args, "mode")?;
        let content = required_str(args, "content")?;
        check_write_size(content)?;
        let updated = match mode {
            "replace" => content.to_string(),
            "append" => {
                let existing = std::fs::read(&path)
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .map_err(|error| format!("cannot read {}: {error}", self.relative(&path)))?;
                let mut joined = existing;
                if !joined.is_empty() && !joined.ends_with('\n') {
                    joined.push('\n');
                }
                if !joined.is_empty() && !joined.ends_with("\n\n") {
                    joined.push('\n');
                }
                joined.push_str(content);
                if !joined.ends_with('\n') {
                    joined.push('\n');
                }
                joined
            }
            other => {
                return Err(format!(
                    "mode must be \"append\" or \"replace\", got {other:?}"
                ));
            }
        };
        check_write_size(&updated)?;
        crate::save::atomic_write(&path, &updated)
            .map_err(|error| format!("cannot write {}: {error}", self.relative(&path)))?;
        self.note_written(&path);
        Ok(json!({
            "path": self.relative(&path),
            "title": title_of(&path),
            "mode": mode,
            "bytes": updated.len(),
        }))
    }

    fn backlinks(&self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let title = title_of(&path);
        let links: Vec<Value> = self
            .index
            .backlinks(&title, Some(&path))
            .into_iter()
            .map(|from| {
                json!({
                    "path": self.relative(&from),
                    "title": title_of(&from),
                })
            })
            .collect();
        Ok(json!({
            "path": self.relative(&path),
            "title": title,
            "count": links.len(),
            "backlinks": links,
        }))
    }

    fn tags(&self, args: &Value) -> Result<Value, String> {
        match optional_str(args, "tag")? {
            None => {
                // Reuse the Tags pane's aggregation (nested tags fold
                // into ancestors, counts are per note), then flatten.
                let per_note: Vec<&[String]> = self
                    .index
                    .entries()
                    .map(|entry| entry.tags.as_slice())
                    .collect();
                let mut flat: Vec<Value> = Vec::new();
                flatten_tags(&crate::tags::aggregate(per_note), &mut flat);
                flat.sort_by(|a, b| {
                    let count = |v: &Value| v.get("count").and_then(Value::as_u64).unwrap_or(0);
                    let tag = |v: &Value| {
                        v.get("tag")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_lowercase()
                    };
                    count(b).cmp(&count(a)).then_with(|| tag(a).cmp(&tag(b)))
                });
                Ok(json!({ "count": flat.len(), "tags": flat }))
            }
            Some(tag) => {
                let Some(selected) = crate::tags::normalize(tag) else {
                    return Err(format!("not a valid tag: {tag:?}"));
                };
                let mut notes: Vec<Value> = self
                    .index
                    .entries()
                    .filter(|entry| {
                        entry
                            .tags
                            .iter()
                            .any(|candidate| crate::tags::matches(candidate, &selected))
                    })
                    .map(|entry| {
                        json!({
                            "path": self.relative(&entry.path),
                            "title": entry.title,
                            "tags": entry.tags,
                        })
                    })
                    .collect();
                notes.sort_by(|a, b| {
                    a.get("path")
                        .and_then(Value::as_str)
                        .cmp(&b.get("path").and_then(Value::as_str))
                });
                Ok(json!({
                    "tag": selected,
                    "count": notes.len(),
                    "notes": notes,
                }))
            }
        }
    }

    fn daily_note(&mut self, args: &Value, settings: &McpSettings) -> Result<Value, String> {
        let date = match optional_str(args, "date")? {
            Some(text) => chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
                .map_err(|_| format!("date must be YYYY-MM-DD, got {text:?}"))?,
            None => chrono::Local::now().date_naive(),
        };
        let create = optional_bool(args, "create", true)?;
        let config = load_vault_subset(&self.vault);
        let daily = &config.periodic.daily;
        if !daily.enabled {
            return Err(
                "daily notes are disabled for this vault (Settings → Templates)".to_string(),
            );
        }
        let candidates = daily_candidates(&self.vault, daily, date);
        let Some(primary) = candidates.first().cloned() else {
            return Err("the daily-note filename format produces no valid path; \
                 check Settings → Templates"
                .to_string());
        };
        // A configured folder may be absolute (the app allows it); an
        // MCP client must still never be handed a path outside the
        // vault, so an escaping daily folder is refused here.
        if !primary.starts_with(&self.vault) {
            return Err("the configured daily-notes folder is outside this vault; \
                 the MCP server only serves notes inside the vault"
                .to_string());
        }
        if let Some(existing) = candidates.iter().find(|path| path.is_file()) {
            let path = self.ensure_inside(existing)?;
            let (content, truncated) = read_capped(&path)?;
            return Ok(json!({
                "date": date.format("%Y-%m-%d").to_string(),
                "path": self.relative(&path),
                "exists": true,
                "created": false,
                "content": content,
                "truncated": truncated,
            }));
        }
        if !create || !settings.can_write() {
            return Ok(json!({
                "date": date.format("%Y-%m-%d").to_string(),
                "path": self.relative(&primary),
                "exists": false,
                "created": false,
                "message": if create {
                    "daily note does not exist yet and write access is \
                     disabled, so it was not created"
                } else {
                    "daily note does not exist yet"
                },
            }));
        }
        let title = title_of(&primary);
        let content = daily_template_content(&self.vault, &config, daily, &title, date)
            .unwrap_or_else(|| format!("# {title}\n\n"));
        ensure_parent_inside(&self.vault, &primary)?;
        crate::save::atomic_write(&primary, &content)
            .map_err(|error| format!("cannot create {}: {error}", self.relative(&primary)))?;
        self.note_written(&primary);
        Ok(json!({
            "date": date.format("%Y-%m-%d").to_string(),
            "path": self.relative(&primary),
            "exists": true,
            "created": true,
            "content": content,
            "truncated": false,
        }))
    }

    fn list_tasks(&self, args: &Value) -> Result<Value, String> {
        let status_filter = optional_str(args, "status")?.unwrap_or("open");
        if !["open", "done", "cancelled", "all"].contains(&status_filter) {
            return Err(format!(
                "status must be \"open\", \"done\", \"cancelled\" or \"all\", got {status_filter:?}"
            ));
        }
        let limit = optional_usize(args, "limit", 100, 500)?;
        let tag = optional_str(args, "tag")?;
        let due_before = optional_date(args, "due_before")?;
        let due_after = optional_date(args, "due_after")?;
        let only_path = match optional_str(args, "path")? {
            Some(path) => Some(self.resolve_existing(path)?),
            None => None,
        };

        let mut tasks: Vec<(Option<chrono::NaiveDate>, String, usize, Value)> = Vec::new();
        for entry in self.index.entries() {
            if only_path.as_deref().is_some_and(|path| path != entry.path) {
                continue;
            }
            let relative = self.relative(&entry.path);
            // Task lines are body-relative in the index; add the
            // frontmatter back so `line` is the file's 1-based line.
            let frontmatter_lines = entry
                .frontmatter
                .as_deref()
                .map(|raw| raw.lines().count())
                .unwrap_or(0);
            for task in crate::tasks::collect(
                &entry.body,
                Some(entry.path.clone()),
                &relative,
                &entry.title,
            ) {
                let status_matches = match status_filter {
                    "open" => task.status.is_open(),
                    "done" => task.status.is_done(),
                    "cancelled" => task.status == crate::tasks::Status::Cancelled,
                    _ => true,
                };
                if !status_matches {
                    continue;
                }
                if let Some(tag) = tag
                    && !task
                        .tags
                        .iter()
                        .any(|candidate| crate::tags::matches(candidate, tag))
                {
                    continue;
                }
                if due_before.is_some_and(|bound| task.due.is_none_or(|due| due >= bound)) {
                    continue;
                }
                if due_after.is_some_and(|bound| task.due.is_none_or(|due| due <= bound)) {
                    continue;
                }
                let line = frontmatter_lines + task.line + 1;
                let value = json!({
                    "description": task.description,
                    "status": task.status.label().to_lowercase(),
                    "path": relative,
                    "title": entry.title,
                    "line": line,
                    "due": task.due.map(|d| d.format("%Y-%m-%d").to_string()),
                    "scheduled": task.scheduled.map(|d| d.format("%Y-%m-%d").to_string()),
                    "start": task.start.map(|d| d.format("%Y-%m-%d").to_string()),
                    "priority": task.priority.label(),
                    "tags": task.tags,
                });
                tasks.push((task.due, relative.clone(), line, value));
            }
        }
        // Due date first (undated last), then path and line.
        tasks.sort_by(|a, b| {
            match (a.0, b.0) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
        });
        let total = tasks.len();
        let tasks: Vec<Value> = tasks
            .into_iter()
            .take(limit)
            .map(|(_, _, _, v)| v)
            .collect();
        Ok(json!({
            "status": status_filter,
            "total": total,
            "count": tasks.len(),
            "tasks": tasks,
        }))
    }

    // ---- path safety ------------------------------------------------

    /// Vault-relative display path (`Projects/Plan.md`) for a path
    /// already known to be inside the vault.
    fn relative(&self, path: &Path) -> String {
        match path.strip_prefix(&self.vault) {
            Ok(relative) => relative
                .components()
                .filter_map(|component| match component {
                    Component::Normal(name) => name.to_str(),
                    Component::Prefix(_)
                    | Component::RootDir
                    | Component::CurDir
                    | Component::ParentDir => None,
                })
                .collect::<Vec<_>>()
                .join("/"),
            Err(_) => path.to_string_lossy().to_string(),
        }
    }

    /// Validate a client-supplied vault-relative note path and join it
    /// onto the vault. The file need not exist. A missing `.md`
    /// extension is added; any other extension is refused.
    fn validate_relative(&self, input: &str) -> Result<PathBuf, String> {
        let input = input.trim();
        if input.is_empty() {
            return Err("path must not be empty".to_string());
        }
        if input.contains('\\') || input.contains('\0') {
            return Err(format!("path must use forward slashes: {input:?}"));
        }
        if Path::new(input).is_absolute() || input.starts_with('/') {
            return Err(format!(
                "path must be vault-relative, not absolute: {input:?}"
            ));
        }
        let parts: Vec<&str> = input.split('/').collect();
        let mut path = self.vault.clone();
        for (index, part) in parts.iter().enumerate() {
            let part = part.trim();
            let last = index + 1 == parts.len();
            if part.is_empty() || part == "." || part == ".." {
                return Err(format!("path escapes or is malformed: {input:?}"));
            }
            if part.starts_with('.') {
                return Err(format!(
                    "hidden files and folders are not accessible: {input:?}"
                ));
            }
            if part.contains(':') {
                return Err(format!("path component may not contain ':': {input:?}"));
            }
            if !last && crate::watcher::is_skipped_dir(part) {
                return Err(format!(
                    "folder {part:?} is excluded from the vault index and \
                     is not accessible over MCP"
                ));
            }
            if last {
                let lower = part.to_lowercase();
                if lower.ends_with(".md") {
                    if part.len() <= 3 {
                        return Err(format!("note name must not be empty: {input:?}"));
                    }
                    path.push(part);
                } else if part.contains('.') {
                    return Err(format!(
                        "only markdown notes (.md) are accessible: {input:?}"
                    ));
                } else {
                    path.push(format!("{part}.md"));
                }
            } else {
                path.push(part);
            }
        }
        Ok(path)
    }

    /// Canonicalize an existing path and prove it stays in the vault
    /// (this is what refuses symlinks pointing outside).
    fn ensure_inside(&self, path: &Path) -> Result<PathBuf, String> {
        let canonical = std::fs::canonicalize(path)
            .map_err(|_| format!("note not found: {}", self.relative(path)))?;
        if !canonical.starts_with(&self.vault) || !canonical.is_file() {
            return Err(format!(
                "path resolves outside the vault: {}",
                self.relative(path)
            ));
        }
        Ok(canonical)
    }

    /// Resolve a client path argument to an existing note: an exact
    /// vault-relative path, or — for a bare name with no `/` — a
    /// unique title/alias match, Obsidian-style.
    fn resolve_existing(&self, input: &str) -> Result<PathBuf, String> {
        let trimmed = input.trim();
        if trimmed.contains('/') {
            let path = self.validate_relative(trimmed)?;
            return self.ensure_inside(&path);
        }
        let path = self.validate_relative(trimmed)?;
        if path.is_file() {
            return self.ensure_inside(&path);
        }
        let wanted = trimmed.trim_end_matches(".md").trim().to_lowercase();
        let mut matches: Vec<&IndexedNote> = self
            .index
            .entries()
            .filter(|entry| {
                entry.title.to_lowercase() == wanted
                    || entry
                        .aliases
                        .iter()
                        .any(|alias| alias.to_lowercase() == wanted)
            })
            .collect();
        matches.sort_by(|a, b| a.path.cmp(&b.path));
        match matches.as_slice() {
            [] => Err(format!("note not found: {trimmed:?}")),
            [only] => self.ensure_inside(&only.path),
            many => Err(format!(
                "note name {trimmed:?} is ambiguous; use a vault-relative \
                 path, one of: {}",
                many.iter()
                    .map(|entry| self.relative(&entry.path))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

// ---- JSON-RPC / MCP envelopes ---------------------------------------

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

/// A successful tool result: structured content plus the same payload
/// as JSON text, for clients that only read `content`.
fn tool_ok(structured: Value) -> Value {
    let text = serde_json::to_string_pretty(&structured).unwrap_or_else(|_| structured.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": structured,
        "isError": false,
    })
}

/// A tool-level failure (bad path, capability off, …): per MCP this is
/// a result with `isError`, not a JSON-RPC error, so the model sees
/// the message and can correct itself.
fn tool_error(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true,
    })
}

fn tool_definition(spec: &ToolSpec) -> Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for arg in spec.args {
        let (name, is_required) = match arg.strip_suffix('!') {
            Some(name) => (name, true),
            None => (*arg, false),
        };
        properties.insert(name.to_string(), arg_schema(name));
        if is_required {
            required.push(json!(name));
        }
    }
    let title = spec
        .name
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    json!({
        "name": spec.name,
        "title": title,
        "description": format!("{} [tier: {}]", spec.description, spec.tier.label()),
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
        "annotations": {
            "readOnlyHint": spec.tier == Tier::Read,
            "destructiveHint": matches!(spec.tier, Tier::Destructive | Tier::Admin),
            "idempotentHint": spec.tier == Tier::Read,
            "openWorldHint": spec.name == "update_check",
        },
    })
}

// ---- argument helpers -------------------------------------------------

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key} is required and must be a string"))
}

fn optional_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

fn optional_bool(args: &Value, key: &str, default: bool) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("{key} must be a boolean")),
    }
}

fn optional_usize(args: &Value, key: &str, default: usize, max: usize) -> Result<usize, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n >= 1)
            .map(|n| n.min(max))
            .ok_or_else(|| format!("{key} must be a positive integer")),
    }
}

fn optional_date(args: &Value, key: &str) -> Result<Option<chrono::NaiveDate>, String> {
    match optional_str(args, key)? {
        None => Ok(None),
        Some(text) => chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
            .map(Some)
            .map_err(|_| format!("{key} must be YYYY-MM-DD, got {text:?}")),
    }
}

fn check_write_size(content: &str) -> Result<(), String> {
    if content.len() > MAX_WRITE_BYTES {
        return Err(format!(
            "content is {} bytes; the limit is {MAX_WRITE_BYTES}",
            content.len()
        ));
    }
    Ok(())
}

// ---- vault helpers ----------------------------------------------------

fn title_of(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Untitled")
        .to_string()
}

fn read_capped(path: &Path) -> Result<(String, bool), String> {
    let bytes =
        std::fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if text.len() <= MAX_READ_BYTES {
        return Ok((text, false));
    }
    let mut end = MAX_READ_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    Ok((text[..end].to_string(), true))
}

/// Create `path`'s parent folders, refusing if any existing ancestor
/// is a symlink out of the vault (checked before creating anything,
/// so a refused write creates nothing outside either).
fn ensure_parent_inside(vault: &Path, path: &Path) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("path has no parent folder".to_string());
    };
    let mut ancestor = parent;
    while !ancestor.exists() {
        match ancestor.parent() {
            Some(next) => ancestor = next,
            None => break,
        }
    }
    let canonical = std::fs::canonicalize(ancestor)
        .map_err(|error| format!("cannot resolve {}: {error}", ancestor.display()))?;
    if !canonical.starts_with(vault) {
        return Err("path resolves outside the vault".to_string());
    }
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("cannot create folder {}: {error}", parent.display()))?;
    let canonical = std::fs::canonicalize(parent)
        .map_err(|error| format!("cannot resolve {}: {error}", parent.display()))?;
    if !canonical.starts_with(vault) {
        return Err("path resolves outside the vault".to_string());
    }
    Ok(())
}

fn flatten_tags(nodes: &[crate::tags::TagNode], out: &mut Vec<Value>) {
    for node in nodes {
        out.push(json!({ "tag": node.path, "count": node.count }));
        flatten_tags(&node.children, out);
    }
}

/// Order-independent fingerprint of the vault's indexable `.md` files
/// (path, size, mtime), with the index's own skip rules. Cheap next
/// to a rebuild: directory entries and stats, no file reads.
fn vault_fingerprint(vault: &Path) -> u64 {
    let mut combined: u64 = 0;
    let mut count: u64 = 0;
    let mut stack = vec![vault.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_dir() {
                if !meta.file_type().is_symlink() && !crate::watcher::is_skipped_dir(name) {
                    stack.push(path);
                }
            } else if meta.file_type().is_file() && !crate::watcher::is_ignored_path(vault, &path) {
                let mut hasher = DefaultHasher::new();
                path.strip_prefix(vault).unwrap_or(&path).hash(&mut hasher);
                meta.len().hash(&mut hasher);
                if let Ok(modified) = meta.modified()
                    && let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH)
                {
                    since.as_nanos().hash(&mut hasher);
                }
                combined ^= hasher.finish();
                count += 1;
            }
        }
    }
    combined ^ count.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

// ---- daily note --------------------------------------------------------

/// The slice of `<vault>/.mindvault/state.json` the daily-note tool
/// needs. Read directly (not via `load_vault_state`) so the server
/// never migrates, renames or rewrites the user's state file.
#[derive(Default, serde::Deserialize)]
struct VaultSubset {
    #[serde(default)]
    periodic: crate::periodic::PeriodicConfig,
    #[serde(default)]
    templates_folder: Option<String>,
}

fn load_vault_subset(vault: &Path) -> VaultSubset {
    std::fs::read(vault_config::vault_state_file(vault))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Where the daily note for `date` may live, best first — the same
/// candidates the app checks (`NotesApp::period_note_candidates`):
/// the configured folder/format, the legacy `Daily/`-or-root rule
/// when no folder is configured, then the legacy `YYYY-MM-DD` names.
fn daily_candidates(
    vault: &Path,
    config: &crate::periodic::PeriodConfig,
    date: chrono::NaiveDate,
) -> Vec<PathBuf> {
    use crate::periodic::Period;
    let mut candidates = Vec::new();
    if config.folder.trim().is_empty() {
        if let Some(name) = crate::periodic::note_name(Period::Daily, config, date) {
            let base = if vault.join("Daily").is_dir() {
                vault.join("Daily")
            } else {
                vault.to_path_buf()
            };
            let mut path = base;
            for part in name.split('/') {
                path.push(part);
            }
            path.set_extension("md");
            candidates.push(path);
        }
    } else if let Some(path) = crate::periodic::note_path(vault, Period::Daily, config, date) {
        candidates.push(path);
    }
    let title = date.format("%Y-%m-%d").to_string();
    for legacy in [
        vault.join("Daily").join(format!("{title}.md")),
        vault.join(format!("{title}.md")),
    ] {
        if !candidates.contains(&legacy) {
            candidates.push(legacy);
        }
    }
    candidates
}

/// The configured daily template, expanded — or `None` for the plain
/// heading. A template resolving outside the vault is ignored: the
/// app may read a user-configured external templates folder, but an
/// MCP client must not be a route to files outside the vault.
fn daily_template_content(
    vault: &Path,
    subset: &VaultSubset,
    config: &crate::periodic::PeriodConfig,
    title: &str,
    date: chrono::NaiveDate,
) -> Option<String> {
    let name = config.template.trim();
    if name.is_empty() {
        return None;
    }
    let setting = subset
        .templates_folder
        .as_deref()
        .unwrap_or(crate::templates::DEFAULT_FOLDER);
    let template = crate::templates::find_template(vault, setting, name)?;
    let canonical = std::fs::canonicalize(&template.path).ok()?;
    if !canonical.starts_with(vault) {
        return None;
    }
    let raw = std::fs::read_to_string(&canonical).ok()?;
    let when = date.and_time(chrono::Local::now().time());
    Some(crate::templates::expand(&raw, title, when).text)
}

// ---- binary entry ------------------------------------------------------

const USAGE: &str = "\
mindvault-mcp — Model Context Protocol server for a MindVault vault

Usage: mindvault-mcp <vault-folder>
       mindvault-mcp --vault <vault-folder>

Speaks MCP (JSON-RPC 2.0, newline-delimited) over stdio for clients
such as Claude Desktop / Claude Code: 59 tools (vault, tasks, todo
boards, canvas/base/kanban, settings, commands, GUI UI control),
resources and
prompts. The server is off by default: enable it per vault in
MindVault Settings → General → MCP server, where read / write /
destructive / admin are separate tier toggles and an optional access
token can be required (presented via MINDVAULT_MCP_TOKEN). There is
no flag to widen those capabilities from the command line.
See docs/mcp.md.";

/// Entry point for the `mindvault-mcp` binary. Returns the process
/// exit code. Stdout is the protocol; all diagnostics go to stderr.
pub fn run_cli(args: impl Iterator<Item = String>) -> i32 {
    let mut vault: Option<PathBuf> = None;
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                let _ = writeln!(std::io::stdout(), "{USAGE}");
                return 0;
            }
            "--version" | "-V" => {
                let _ = writeln!(
                    std::io::stdout(),
                    "mindvault-mcp {}",
                    env!("CARGO_PKG_VERSION")
                );
                return 0;
            }
            "--vault" => match args.next() {
                Some(path) if vault.is_none() => vault = Some(PathBuf::from(path)),
                _ => return usage_error("--vault needs exactly one vault folder"),
            },
            flag if flag.starts_with('-') => {
                return usage_error(&format!("unknown option: {flag}"));
            }
            path if vault.is_none() => vault = Some(PathBuf::from(path)),
            _ => return usage_error("expected exactly one vault folder"),
        }
    }
    let Some(vault) = vault else {
        return usage_error("missing vault folder");
    };
    let mut server = match McpServer::new(&vault) {
        Ok(server) => server,
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "mindvault-mcp: {message}");
            return 1;
        }
    };
    let settings = server.settings();
    if !settings.enabled {
        let _ = writeln!(
            std::io::stderr(),
            "mindvault-mcp: the MCP server is disabled for vault {} — enable it in \
             MindVault Settings → General → MCP server (it is off by default), \
             then restart this client connection. See docs/mcp.md.",
            vault.display()
        );
        return 1;
    }
    let _ = writeln!(
        std::io::stderr(),
        "mindvault-mcp: serving {} ({}) over stdio",
        vault.display(),
        if settings.can_admin() {
            "read+write+destructive+admin"
        } else if settings.can_write() {
            "read-write"
        } else {
            "read-only"
        }
    );
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if let Some(response) = server.handle_line(&line) {
            if writeln!(stdout, "{response}").is_err() || stdout.flush().is_err() {
                break;
            }
        }
    }
    0
}

fn usage_error(message: &str) -> i32 {
    let _ = writeln!(std::io::stderr(), "mindvault-mcp: {message}\n\n{USAGE}");
    2
}

// ---- full-control tools (tiers above read-only notes) -------------------
//
// Everything below is dispatched from `dispatch_full`. Path safety is
// the same as the note tools: vault-relative, no hidden/skipped
// components, symlinks resolving outside refused. Non-note files
// (.todo/.canvas/.base/exports) go through `validate_file_relative`
// with an explicit extension allow-list per tool.

impl McpServer {
    fn dispatch_full(
        &mut self,
        name: &str,
        args: &Value,
        settings: &McpSettings,
    ) -> Result<Value, String> {
        match name {
            "vault_info" => self.vault_info(settings),
            "list_files" => self.list_files(args),
            "list_notes" => self.list_notes(args),
            "outgoing_links" => self.outgoing_links(args),
            "properties_get" => self.properties_get(args),
            "graph" => self.graph(args),
            "stats" => Ok(self.stats()),
            "periodic_note" => self.periodic_note(args, settings),
            "list_templates" => Ok(self.list_templates()),
            "todo_list" => self.todo_list(),
            "todo_read" => self.todo_read(args),
            "canvas_read" => self.canvas_read(args),
            "base_read" => self.base_read(args),
            "base_query" => self.base_query(args),
            "kanban_read" => self.kanban_read(args),
            "settings_get" => self.settings_get(args),
            "commands_list" => Ok(self.commands_list(args)),
            "git_status" => self.git_status(),
            "git_history" => self.git_history(args),
            "diagnostics" => Ok(self.diagnostics()),
            "mcp_log" => Ok(self.mcp_log_tool(args)),
            "app_status" => Ok(self.app_status(settings)),
            "create_folder" => self.create_folder(args),
            "properties_set" => self.properties_set(args),
            "properties_remove" => self.properties_remove(args),
            "task_add" => self.task_add(args),
            "task_toggle" => self.task_toggle(args),
            "create_from_template" => self.create_from_template(args),
            "todo_create" => self.todo_create(args),
            "todo_add_card" => self.todo_add_card(args),
            "todo_update_card" => self.todo_update_card(args),
            "todo_move_card" => self.todo_move_card(args),
            "canvas_create" => self.canvas_create(args),
            "canvas_add_node" => self.canvas_add_node(args),
            "base_create" => self.base_create(args),
            "kanban_add_card" => self.kanban_add_card(args),
            "kanban_move_card" => self.kanban_move_card(args),
            "export_note" => self.export_note(args),
            "open_note" => self.open_note(args),
            "rename_note" => self.rename_note(args),
            "delete_note" => self.delete_note(args),
            "delete_file" => self.delete_file(args),
            "todo_delete_card" => self.todo_delete_card(args),
            "git_commit" => self.git_commit(args),
            "settings_set" => self.settings_set(args),
            "command_execute" => self.command_execute(args),
            "update_check" => self.update_check(),
            "ui_open" => self.ui_open(args),
            "ui_theme" => self.ui_theme(args),
            "ui_state" => Ok(self.ui_state()),
            "ui_screenshot" => self.ui_screenshot(args),
            _ => Err(format!("unknown tool: {name}")),
        }
    }

    // ---- path helpers for non-note files ----

    /// Validate a vault-relative path for a non-note file with one of
    /// `extensions` (no dot). Missing extension gets the first one.
    fn validate_file_relative(&self, input: &str, extensions: &[&str]) -> Result<PathBuf, String> {
        let input = input.trim();
        if input.is_empty() || input.contains('\\') || input.contains('\0') {
            return Err(format!("path must be a vault-relative path: {input:?}"));
        }
        if Path::new(input).is_absolute() || input.starts_with('/') {
            return Err(format!(
                "path must be vault-relative, not absolute: {input:?}"
            ));
        }
        let parts: Vec<&str> = input.split('/').collect();
        let mut path = self.vault.clone();
        for (index, part) in parts.iter().enumerate() {
            let part = part.trim();
            let last = index + 1 == parts.len();
            if part.is_empty() || part == "." || part == ".." || part.starts_with('.') {
                return Err(format!("path escapes or is hidden/malformed: {input:?}"));
            }
            if part.contains(':') {
                return Err(format!("path component may not contain ':': {input:?}"));
            }
            if !last && crate::watcher::is_skipped_dir(part) {
                return Err(format!("folder {part:?} is excluded from the vault"));
            }
            if last {
                let lower = part.to_lowercase();
                if extensions
                    .iter()
                    .any(|ext| lower.ends_with(&format!(".{ext}")))
                {
                    path.push(part);
                } else if part.contains('.') {
                    return Err(format!(
                        "only {} files are accessible here: {input:?}",
                        extensions
                            .iter()
                            .map(|ext| format!(".{ext}"))
                            .collect::<Vec<_>>()
                            .join("/")
                    ));
                } else {
                    path.push(format!("{part}.{}", extensions[0]));
                }
            } else {
                path.push(part);
            }
        }
        Ok(path)
    }

    fn resolve_file(&self, input: &str, extensions: &[&str]) -> Result<PathBuf, String> {
        let path = self.validate_file_relative(input, extensions)?;
        self.ensure_inside(&path)
    }

    /// Walk the vault (skipping hidden/skipped dirs, symlinked dirs),
    /// returning vault-relative paths of files and folders.
    fn walk_vault(&self, folder: Option<&str>) -> Result<Vec<(String, bool, u64)>, String> {
        let root = match folder {
            Some(folder) if !folder.trim().is_empty() => {
                let path = self.validate_file_relative(folder, &["md"])?;
                // validate appended .md to the last component; folders
                // are given without extension, so strip it back off.
                let path = if folder.trim().to_lowercase().ends_with(".md") {
                    path
                } else {
                    path.with_extension("")
                };
                if !path.is_dir() {
                    return Err(format!("folder not found: {folder:?}"));
                }
                let canonical = std::fs::canonicalize(&path)
                    .map_err(|_| format!("folder not found: {folder:?}"))?;
                if !canonical.starts_with(&self.vault) {
                    return Err("folder resolves outside the vault".to_string());
                }
                canonical
            }
            _ => self.vault.clone(),
        };
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            if out.len() >= 50_000 {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    if !crate::watcher::is_skipped_dir(name) {
                        out.push((self.relative(&path), true, 0));
                        stack.push(path);
                    }
                } else if kind.is_file() {
                    let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
                    out.push((self.relative(&path), false, size));
                }
            }
        }
        out.sort();
        Ok(out)
    }

    fn gui_running(&self) -> bool {
        // Forwarding Focus is a no-op for the user (window comes
        // forward) and proves the IPC endpoint answers. Only used by
        // app_status/vault_info, which say so.
        crate::single_instance::default_config_dir()
            .is_some_and(|dir| crate::single_instance::is_running(&dir))
    }

    // ---- read: vault ----

    fn vault_info(&self, settings: &McpSettings) -> Result<Value, String> {
        let files = self.walk_vault(None)?;
        let folders = files.iter().filter(|(_, is_dir, _)| *is_dir).count();
        Ok(json!({
            "name": self.vault.file_name().map(|n| n.to_string_lossy().to_string()),
            "path": self.vault.display().to_string(),
            "app_version": env!("CARGO_PKG_VERSION"),
            "notes": self.index.len(),
            "folders": folders,
            "files": files.len() - folders,
            "gui_running": self.gui_running(),
            "mcp_tiers": {
                "read": settings.enabled,
                "write": settings.can_write(),
                "destructive": settings.can_destructive(),
                "admin": settings.can_admin(),
                "token_required": settings.token_hash.is_some(),
            },
            "tool_count": TOOLS.len(),
        }))
    }

    fn list_files(&self, args: &Value) -> Result<Value, String> {
        let limit = optional_usize(args, "limit", 500, 5000)?;
        let extension = optional_str(args, "extension")?
            .map(|ext| ext.trim().trim_start_matches('.').to_lowercase());
        let mut files: Vec<Value> = self
            .walk_vault(optional_str(args, "folder")?)?
            .into_iter()
            .filter(|(path, is_dir, _)| {
                extension.as_deref().is_none_or(|ext| {
                    !*is_dir
                        && Path::new(path)
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
                })
            })
            .map(|(path, is_dir, size)| {
                json!({ "path": path, "kind": if is_dir { "folder" } else { "file" }, "bytes": size })
            })
            .collect();
        let total = files.len();
        files.truncate(limit);
        Ok(json!({ "total": total, "count": files.len(), "files": files }))
    }

    fn list_notes(&self, args: &Value) -> Result<Value, String> {
        let limit = optional_usize(args, "limit", 500, 5000)?;
        let folder = optional_str(args, "folder")?
            .map(|folder| format!("{}/", folder.trim().trim_matches('/')));
        let mut notes: Vec<Value> = self
            .index
            .entries()
            .map(|entry| (self.relative(&entry.path), entry))
            .filter(|(path, _)| {
                folder
                    .as_deref()
                    .is_none_or(|prefix| path.starts_with(prefix))
            })
            .map(|(path, entry)| {
                json!({
                    "path": path,
                    "title": entry.title,
                    "tags": entry.tags,
                    "aliases": entry.aliases,
                    "headings": entry.headings.len(),
                    "links": entry.links.len(),
                })
            })
            .collect();
        notes.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
        let total = notes.len();
        notes.truncate(limit);
        Ok(json!({ "total": total, "count": notes.len(), "notes": notes }))
    }

    fn outgoing_links(&self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let entry = self
            .index
            .get(&path)
            .ok_or_else(|| "note is not in the index".to_string())?;
        let links: Vec<Value> = entry
            .links
            .iter()
            .map(|link| {
                let resolved = self.resolve_link_target(&link.target);
                json!({
                    "target": link.target,
                    "alias": link.alias,
                    "fragment": link.fragment,
                    "wikilink": link.wikilink,
                    "embed": link.embed,
                    "resolved_path": resolved,
                })
            })
            .collect();
        Ok(json!({
            "path": self.relative(&path),
            "count": links.len(),
            "links": links,
        }))
    }

    fn resolve_link_target(&self, target: &str) -> Option<String> {
        let wanted = target.trim().trim_end_matches(".md").to_lowercase();
        if wanted.is_empty() || wanted.contains("://") {
            return None;
        }
        self.index
            .entries()
            .find(|entry| {
                self.relative(&entry.path)
                    .trim_end_matches(".md")
                    .to_lowercase()
                    == wanted
                    || entry.title.to_lowercase() == wanted
                    || entry
                        .aliases
                        .iter()
                        .any(|alias| alias.to_lowercase() == wanted)
            })
            .map(|entry| self.relative(&entry.path))
    }

    fn properties_get(&self, args: &Value) -> Result<Value, String> {
        match optional_str(args, "path")? {
            Some(path) => {
                let path = self.resolve_existing(path)?;
                let (content, _) = read_capped(&path)?;
                let (frontmatter, _) = crate::frontmatter::split(&content);
                let properties: Vec<Value> = crate::properties::parse(frontmatter.as_deref())
                    .into_iter()
                    .map(|property| {
                        json!({
                            "key": property.key,
                            "value": prop_value_json(&property.value),
                            "kind": property.value.kind().map(|kind| kind.label()),
                        })
                    })
                    .collect();
                Ok(json!({
                    "path": self.relative(&path),
                    "count": properties.len(),
                    "properties": properties,
                }))
            }
            None => {
                let mut counts: std::collections::BTreeMap<String, usize> =
                    std::collections::BTreeMap::new();
                for entry in self.index.entries() {
                    for property in crate::properties::parse(entry.frontmatter.as_deref()) {
                        *counts.entry(property.key).or_default() += 1;
                    }
                }
                let keys: Vec<Value> = counts
                    .into_iter()
                    .map(|(key, count)| json!({ "key": key, "notes": count }))
                    .collect();
                Ok(json!({ "count": keys.len(), "keys": keys }))
            }
        }
    }

    fn graph(&self, args: &Value) -> Result<Value, String> {
        let limit = optional_usize(args, "limit", 500, 5000)?;
        let depth = optional_usize(args, "depth", 1, 10)?;
        // Resolve every link once: path -> set of target paths.
        let mut edges: Vec<(String, String)> = Vec::new();
        let mut degree: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for entry in self.index.entries() {
            let from = self.relative(&entry.path);
            for link in &entry.links {
                if let Some(to) = self.resolve_link_target(&link.target)
                    && to != from
                {
                    *degree.entry(from.clone()).or_default() += 1;
                    *degree.entry(to.clone()).or_default() += 1;
                    edges.push((from.clone(), to));
                }
            }
        }
        edges.sort();
        edges.dedup();
        let keep: std::collections::HashSet<String> = match optional_str(args, "path")? {
            Some(path) => {
                let center = self.relative(&self.resolve_existing(path)?);
                let mut frontier = vec![center.clone()];
                let mut seen: std::collections::HashSet<String> = [center].into_iter().collect();
                for _ in 0..depth {
                    let mut next = Vec::new();
                    for (from, to) in &edges {
                        for (a, b) in [(from, to), (to, from)] {
                            if frontier.contains(a) && seen.insert(b.clone()) {
                                next.push(b.clone());
                            }
                        }
                    }
                    frontier = next;
                }
                seen
            }
            None => {
                let mut ranked: Vec<(String, usize)> = self
                    .index
                    .entries()
                    .map(|entry| {
                        let path = self.relative(&entry.path);
                        let degree = degree.get(&path).copied().unwrap_or(0);
                        (path, degree)
                    })
                    .collect();
                ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                ranked
                    .into_iter()
                    .take(limit)
                    .map(|(path, _)| path)
                    .collect()
            }
        };
        let nodes: Vec<Value> = self
            .index
            .entries()
            .map(|entry| (self.relative(&entry.path), entry))
            .filter(|(path, _)| keep.contains(path))
            .map(|(path, entry)| {
                json!({
                    "path": path,
                    "title": entry.title,
                    "degree": degree.get(&path).copied().unwrap_or(0),
                    "tags": entry.tags,
                })
            })
            .collect();
        let edges: Vec<Value> = edges
            .into_iter()
            .filter(|(from, to)| keep.contains(from) && keep.contains(to))
            .map(|(from, to)| json!({ "from": from, "to": to }))
            .collect();
        Ok(json!({
            "total_notes": self.index.len(),
            "node_count": nodes.len(),
            "edge_count": edges.len(),
            "nodes": nodes,
            "edges": edges,
        }))
    }

    fn stats(&self) -> Value {
        let mut words = 0usize;
        let mut chars = 0usize;
        let mut links = 0usize;
        let mut tasks_open = 0usize;
        let mut tasks_done = 0usize;
        let mut tag_set = std::collections::HashSet::new();
        let mut linked = std::collections::HashSet::new();
        let mut largest: Vec<(usize, String)> = Vec::new();
        for entry in self.index.entries() {
            let counted = crate::writing::stats(&entry.body);
            words += counted.words;
            chars += counted.chars;
            links += entry.links.len();
            for tag in &entry.tags {
                tag_set.insert(tag.to_lowercase());
            }
            for link in &entry.links {
                if let Some(to) = self.resolve_link_target(&link.target) {
                    linked.insert(to);
                }
            }
            for task in crate::tasks::collect(
                &entry.body,
                Some(entry.path.clone()),
                &self.relative(&entry.path),
                &entry.title,
            ) {
                if task.status.is_open() {
                    tasks_open += 1;
                } else if task.status.is_done() {
                    tasks_done += 1;
                }
            }
            largest.push((counted.words, self.relative(&entry.path)));
        }
        largest.sort_by_key(|a| std::cmp::Reverse(a.0));
        let orphans = self
            .index
            .entries()
            .filter(|entry| !linked.contains(&self.relative(&entry.path)))
            .count();
        json!({
            "notes": self.index.len(),
            "words": words,
            "characters": chars,
            "links": links,
            "tags": tag_set.len(),
            "tasks_open": tasks_open,
            "tasks_done": tasks_done,
            "orphan_notes": orphans,
            "largest_notes": largest.into_iter().take(10)
                .map(|(words, path)| json!({ "path": path, "words": words }))
                .collect::<Vec<_>>(),
        })
    }

    fn periodic_note(&mut self, args: &Value, settings: &McpSettings) -> Result<Value, String> {
        use crate::periodic::Period;
        let period = match required_str(args, "period")? {
            "daily" => return self.daily_note(args, settings),
            "weekly" => Period::Weekly,
            "monthly" => Period::Monthly,
            "quarterly" => Period::Quarterly,
            "yearly" => Period::Yearly,
            other => {
                return Err(format!(
                    "period must be daily/weekly/monthly/quarterly/yearly, got {other:?}"
                ));
            }
        };
        let date = match optional_str(args, "date")? {
            Some(text) => chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
                .map_err(|_| format!("date must be YYYY-MM-DD, got {text:?}"))?,
            None => chrono::Local::now().date_naive(),
        };
        let create = optional_bool(args, "create", true)?;
        let config = load_vault_subset(&self.vault);
        let period_config = config.periodic.get(period);
        if !period_config.enabled {
            return Err(format!(
                "{} notes are disabled for this vault (Settings \u{2192} Templates)",
                period.label()
            ));
        }
        let Some(path) = crate::periodic::note_path(&self.vault, period, period_config, date)
        else {
            return Err("the periodic-note format produces no valid path".to_string());
        };
        if !path.starts_with(&self.vault) {
            return Err("the configured periodic-notes folder is outside this vault".to_string());
        }
        if path.is_file() {
            let path = self.ensure_inside(&path)?;
            let (content, truncated) = read_capped(&path)?;
            return Ok(json!({
                "period": period.noun(),
                "date": date.format("%Y-%m-%d").to_string(),
                "path": self.relative(&path),
                "exists": true,
                "created": false,
                "content": content,
                "truncated": truncated,
            }));
        }
        if !create || !settings.can_write() {
            return Ok(json!({
                "period": period.noun(),
                "date": date.format("%Y-%m-%d").to_string(),
                "path": self.relative(&path),
                "exists": false,
                "created": false,
            }));
        }
        let title = title_of(&path);
        let content = daily_template_content(&self.vault, &config, period_config, &title, date)
            .unwrap_or_else(|| format!("# {title}\n\n"));
        ensure_parent_inside(&self.vault, &path)?;
        crate::save::atomic_write(&path, &content)
            .map_err(|error| format!("cannot create {}: {error}", self.relative(&path)))?;
        self.note_written(&path);
        Ok(json!({
            "period": period.noun(),
            "date": date.format("%Y-%m-%d").to_string(),
            "path": self.relative(&path),
            "exists": true,
            "created": true,
            "content": content,
            "truncated": false,
        }))
    }

    fn list_templates(&self) -> Value {
        let config = load_vault_subset(&self.vault);
        let setting = config
            .templates_folder
            .as_deref()
            .unwrap_or(crate::templates::DEFAULT_FOLDER);
        let templates: Vec<Value> = crate::templates::list_templates(&self.vault, setting)
            .into_iter()
            .filter(|template| template.path.starts_with(&self.vault))
            .map(|template| {
                json!({
                    "name": template.name,
                    "relative": template.relative,
                    "path": self.relative(&template.path),
                })
            })
            .collect();
        json!({ "count": templates.len(), "templates": templates })
    }

    // ---- read: boards & files ----

    fn todo_list(&self) -> Result<Value, String> {
        let mut boards = Vec::new();
        for (path, is_dir, _) in self.walk_vault(None)? {
            if is_dir || !path.to_lowercase().ends_with(".todo") {
                continue;
            }
            let board = self.read_todo_json(&path).unwrap_or_else(|_| json!({}));
            boards.push(json!({
                "path": path,
                "title": board.get("title").and_then(Value::as_str).unwrap_or_default(),
                "columns": board.get("columns").and_then(Value::as_array).map_or(0, Vec::len),
                "cards": board.get("cards").and_then(Value::as_array).map_or(0, Vec::len),
            }));
        }
        Ok(json!({ "count": boards.len(), "boards": boards }))
    }

    /// Parse a `.todo` file as generic JSON (the board format is
    /// plain JSON; unknown fields are preserved on writes).
    fn read_todo_json(&self, input: &str) -> Result<Value, String> {
        let path = self.resolve_file(input, &["todo"])?;
        let (content, _) = read_capped(&path)?;
        // Open validation: empty/whitespace auto-initialises
        // to the basic board JSON; corrupt non-empty errors
        // and is never overwritten.
        let (board, init) = crate::todo_format::TodoBoard::parse_or_init(
            content.as_bytes(),
            crate::todo_format::todo_title_for_path(&path),
        )
        .map_err(|error| {
            format!(
                "{} is not a valid .todo board: {error}",
                self.relative(&path)
            )
        })?;
        if let Some(init) = init {
            crate::save::atomic_write_bytes(&path, &init).map_err(|error| {
                format!("could not initialise {}: {error}", self.relative(&path))
            })?;
        }
        serde_json::from_str(&board.to_json_pretty()).map_err(|error| {
            format!(
                "{} is not a valid .todo board: {error}",
                self.relative(&path)
            )
        })
    }

    fn todo_read(&self, args: &Value) -> Result<Value, String> {
        let input = required_str(args, "path")?;
        let path = self.resolve_file(input, &["todo"])?;
        let board = self.read_todo_json(input)?;
        let columns = board.get("columns").cloned().unwrap_or_else(|| json!([]));
        let mut cards = board
            .get("cards")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for card in &mut cards {
            if let Some(object) = card.as_object_mut() {
                let description = object
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let total = description
                    .lines()
                    .filter(|line| {
                        let line = line.trim_start();
                        line.starts_with("- [ ]")
                            || line.starts_with("- [x]")
                            || line.starts_with("- [X]")
                    })
                    .count();
                let done = description
                    .lines()
                    .filter(|line| {
                        let line = line.trim_start();
                        line.starts_with("- [x]") || line.starts_with("- [X]")
                    })
                    .count();
                object.insert(
                    "checklist".to_string(),
                    json!({ "done": done, "total": total }),
                );
            }
        }
        Ok(json!({
            "path": self.relative(&path),
            "title": board.get("title").cloned().unwrap_or_else(|| json!("")),
            "version": board.get("version").cloned().unwrap_or_else(|| json!(1)),
            "columns": columns,
            "cards": cards,
        }))
    }

    fn canvas_read(&self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_file(required_str(args, "path")?, &["canvas"])?;
        let (content, _) = read_capped(&path)?;
        // Validate through the app's parser, return the JSON Canvas.
        crate::canvas_pane::parse_canvas(&content)?;
        let value: Value = if content.trim().is_empty() {
            json!({ "nodes": [], "edges": [] })
        } else {
            serde_json::from_str(&content)
                .map_err(|error| format!("invalid canvas JSON: {error}"))?
        };
        Ok(json!({
            "path": self.relative(&path),
            "nodes": value.get("nodes").cloned().unwrap_or_else(|| json!([])),
            "edges": value.get("edges").cloned().unwrap_or_else(|| json!([])),
        }))
    }

    fn base_read(&self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_file(required_str(args, "path")?, &["base"])?;
        let (content, _) = read_capped(&path)?;
        let base = crate::bases::BaseFile::parse(&content)?;
        Ok(json!({
            "path": self.relative(&path),
            "views": base.views.iter().map(|view| json!({
                "type": view.kind,
                "name": view.name,
                "order": view.order,
                "limit": view.limit,
            })).collect::<Vec<_>>(),
            "formulas": base.formulas.iter()
                .map(|(name, expr)| json!({ "name": name, "expression": expr }))
                .collect::<Vec<_>>(),
            "properties": base.properties.iter()
                .map(|(name, config)| json!({ "name": name, "display_name": config.display_name }))
                .collect::<Vec<_>>(),
            "yaml": content,
        }))
    }

    fn base_query(&self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_file(required_str(args, "path")?, &["base"])?;
        let (content, _) = read_capped(&path)?;
        let base = crate::bases::BaseFile::parse(&content)?;
        let view = match optional_str(args, "view")? {
            Some(name) => base
                .views
                .iter()
                .find(|view| view.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| format!("no view named {name:?} in this base"))?,
            None => base
                .views
                .first()
                .ok_or_else(|| "this base has no views".to_string())?,
        };
        let limit = optional_usize(args, "limit", 200, 2000)?;
        let rows: Vec<crate::bases::NoteRow> = self
            .index
            .entries()
            .map(|entry| {
                let rel = self.relative(&entry.path);
                let folder = rel
                    .rsplit_once('/')
                    .map(|(folder, _)| folder.to_string())
                    .unwrap_or_default();
                let props = crate::properties::parse(entry.frontmatter.as_deref())
                    .into_iter()
                    .map(|property| (property.key, base_value_from_prop(&property.value)))
                    .collect();
                let metadata = std::fs::metadata(&entry.path).ok();
                let date_of = |time: Option<std::time::SystemTime>| {
                    time.map(|time| chrono::DateTime::<chrono::Local>::from(time).date_naive())
                };
                crate::bases::NoteRow {
                    path: entry.path.clone(),
                    title: entry.title.clone(),
                    rel_path: rel,
                    folder,
                    tags: entry.tags.clone(),
                    links: entry.links.iter().map(|link| link.target.clone()).collect(),
                    aliases: entry.aliases.clone(),
                    props,
                    size: metadata.as_ref().map(|meta| meta.len() as f64),
                    ctime: metadata
                        .as_ref()
                        .and_then(|meta| date_of(meta.created().ok())),
                    mtime: metadata
                        .as_ref()
                        .and_then(|meta| date_of(meta.modified().ok())),
                }
            })
            .collect();
        let result = crate::bases::run_query(&base, view, &rows);
        let mut out_rows = Vec::new();
        for (group, group_rows) in &result.groups {
            for row in group_rows {
                if out_rows.len() >= limit {
                    break;
                }
                let mut cells = serde_json::Map::new();
                for (column, cell) in result.columns.iter().zip(&row.cells) {
                    cells.insert(column.clone(), json!(cell.display()));
                }
                out_rows.push(json!({
                    "path": self.relative(&row.path),
                    "title": row.title,
                    "group": group,
                    "cells": cells,
                }));
            }
        }
        Ok(json!({
            "path": self.relative(&path),
            "view": view.name,
            "columns": result.columns,
            "total": result.total,
            "count": out_rows.len(),
            "rows": out_rows,
            "warnings": result.warnings,
        }))
    }

    fn kanban_read(&self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let (content, _) = read_capped(&path)?;
        let (_, body) = crate::frontmatter::split(&content);
        let lanes = kanban_lanes(&body);
        Ok(json!({
            "path": self.relative(&path),
            "is_kanban": crate::kanban::is_kanban_frontmatter(
                crate::frontmatter::split(&content).0.as_deref()
            ),
            "lanes": lanes.into_iter()
                .map(|(title, cards)| json!({ "title": title, "cards": cards }))
                .collect::<Vec<_>>(),
        }))
    }

    // ---- read: app ----

    fn settings_get(&self, args: &Value) -> Result<Value, String> {
        let scope = optional_str(args, "scope")?.unwrap_or("global");
        let mut value = self.read_settings_json(scope)?;
        // Never hand back the token hash (or anything secret-shaped).
        if let Some(mcp) = value.get_mut("mcp").and_then(Value::as_object_mut) {
            mcp.remove("token_hash");
        }
        match optional_str(args, "key")? {
            Some(key) => {
                let found = dotted_get(&value, key)
                    .cloned()
                    .ok_or_else(|| format!("no {scope} setting named {key:?}"))?;
                Ok(json!({ "scope": scope, "key": key, "value": found }))
            }
            None => Ok(json!({ "scope": scope, "settings": value })),
        }
    }

    fn settings_path(&self, scope: &str) -> Result<PathBuf, String> {
        match scope {
            "global" => vault_config::global_state_file()
                .ok_or_else(|| "no global config directory on this system".to_string()),
            "vault" => Ok(vault_config::vault_state_file(&self.vault)),
            other => Err(format!(
                "scope must be \"global\" or \"vault\", got {other:?}"
            )),
        }
    }

    fn read_settings_json(&self, scope: &str) -> Result<Value, String> {
        let path = self.settings_path(scope)?;
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("{} is not valid JSON: {error}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
            Err(error) => Err(format!("cannot read {}: {error}", path.display())),
        }
    }

    fn commands_list(&self, args: &Value) -> Value {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_lowercase();
        let commands: Vec<Value> = crate::commands::COMMANDS
            .iter()
            .filter(|command| {
                query.is_empty()
                    || command.id.contains(&query)
                    || command.title.to_lowercase().contains(&query)
                    || command.category.to_lowercase().contains(&query)
                    || command.keywords.to_lowercase().contains(&query)
            })
            .map(|command| {
                json!({
                    "id": command.id,
                    "title": command.title,
                    "category": command.category,
                    "description": command.description,
                    "default_hotkey": command.default_chord,
                })
            })
            .collect();
        json!({ "count": commands.len(), "commands": commands })
    }

    fn git_status(&self) -> Result<Value, String> {
        match crate::git::snapshot(&self.vault)? {
            None => Ok(json!({ "is_repo": false })),
            Some(snap) => {
                let entries = |list: &[crate::git::ChangeEntry]| {
                    list.iter()
                        .map(|entry| {
                            json!({
                                "path": entry.display,
                                "code": entry.code.to_string(),
                                "original": entry.original,
                            })
                        })
                        .collect::<Vec<_>>()
                };
                Ok(json!({
                    "is_repo": true,
                    "branch": snap.branch,
                    "detached": snap.detached,
                    "upstream": snap.upstream,
                    "ahead": snap.ahead,
                    "behind": snap.behind,
                    "head": snap.head_summary,
                    "clean": snap.is_clean(),
                    "operation": snap.operation.map(|op| op.label()),
                    "conflicted": entries(&snap.conflicted),
                    "staged": entries(&snap.staged),
                    "unstaged": entries(&snap.unstaged),
                    "untracked": entries(&snap.untracked),
                    "branches": snap.branches,
                    "remotes": snap.remotes,
                }))
            }
        }
    }

    fn git_history(&self, args: &Value) -> Result<Value, String> {
        let limit = optional_usize(args, "limit", 20, 200)?;
        let path = match optional_str(args, "path")? {
            Some(path) => self.resolve_existing(path)?,
            None => self.vault.clone(),
        };
        let commits: Vec<Value> = crate::git::file_history(&path, limit)
            .into_iter()
            .map(|commit| {
                json!({
                    "hash": commit.hash,
                    "short_hash": commit.short_hash,
                    "author": commit.author,
                    "date": commit.date,
                    "summary": commit.summary,
                })
            })
            .collect();
        Ok(json!({ "count": commits.len(), "commits": commits }))
    }

    fn diagnostics(&self) -> Value {
        let log = crate::mcp_log::read_tail(&self.vault, 500);
        json!({
            "report": crate::diagnostics::diagnostics_report(Some(self.index.len())),
            "mcp_log_entries": log.len(),
            "mcp_log_errors": log.iter().filter(|entry| entry.is_error()).count(),
            "index_notes": self.index.len(),
            "gui_running": self.gui_running(),
        })
    }

    fn mcp_log_tool(&self, args: &Value) -> Value {
        let limit = optional_usize(args, "limit", 50, 500).unwrap_or(50);
        let errors_only = optional_bool(args, "errors_only", false).unwrap_or(false);
        let entries: Vec<Value> = crate::mcp_log::read_tail(&self.vault, 500)
            .into_iter()
            .filter(|entry| !errors_only || entry.is_error())
            .rev()
            .take(limit)
            .map(|entry| {
                json!({
                    "time": entry.time,
                    "tool": entry.tool,
                    "client": entry.client,
                    "duration_ms": entry.duration_ms,
                    "status": entry.status,
                    "tier": entry.tier,
                })
            })
            .collect();
        json!({ "count": entries.len(), "entries": entries })
    }

    fn app_status(&self, settings: &McpSettings) -> Value {
        json!({
            "app_version": env!("CARGO_PKG_VERSION"),
            "gui_running": self.gui_running(),
            "vault": self.vault.display().to_string(),
            "mcp_tiers": {
                "read": settings.enabled,
                "write": settings.can_write(),
                "destructive": settings.can_destructive(),
                "admin": settings.can_admin(),
            },
        })
    }

    // ---- write ----

    fn create_folder(&mut self, args: &Value) -> Result<Value, String> {
        let input = required_str(args, "path")?;
        let path = self.validate_file_relative(input, &["md"])?;
        let path = if input.trim().to_lowercase().ends_with(".md") {
            path
        } else {
            path.with_extension("")
        };
        if path.exists() {
            return Err(format!("already exists: {}", self.relative(&path)));
        }
        ensure_parent_inside(&self.vault, &path.join("x"))?;
        std::fs::create_dir_all(&path).map_err(|error| format!("cannot create folder: {error}"))?;
        Ok(json!({ "path": self.relative(&path), "created": true }))
    }

    fn properties_set(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let key = crate::properties::validate_key(required_str(args, "key")?)?;
        let value = args
            .get("value")
            .ok_or_else(|| "value is required (use null to clear)".to_string())?;
        let (content, _) = read_capped(&path)?;
        let (frontmatter, body) = crate::frontmatter::split(&content);
        let existing = crate::properties::parse(frontmatter.as_deref());
        let index = existing.iter().position(|property| property.key == key);
        let new_frontmatter = if value.is_null() {
            match index {
                Some(index) => crate::properties::remove_at(frontmatter.as_deref(), index)?,
                None => frontmatter,
            }
        } else {
            let prop_value = prop_value_from_json(&key, value)?;
            match index {
                Some(index) => {
                    crate::properties::set_at(frontmatter.as_deref(), index, &prop_value)?
                }
                None => crate::properties::add(frontmatter.as_deref(), &key, &prop_value)?,
            }
        };
        let updated = crate::frontmatter::join(new_frontmatter.as_deref(), &body);
        check_write_size(&updated)?;
        crate::save::atomic_write(&path, &updated)
            .map_err(|error| format!("cannot write {}: {error}", self.relative(&path)))?;
        self.note_written(&path);
        Ok(json!({
            "path": self.relative(&path),
            "key": key,
            "value": value,
        }))
    }

    fn properties_remove(&mut self, args: &Value) -> Result<Value, String> {
        let mut args = args.clone();
        if let Some(object) = args.as_object_mut() {
            object.insert("value".to_string(), Value::Null);
        }
        self.properties_set(&args)
    }

    fn task_add(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let description = required_str(args, "description")?.trim();
        if description.is_empty() {
            return Err("description must not be empty".to_string());
        }
        let priority = match optional_str(args, "priority")?.unwrap_or("none") {
            "none" => crate::tasks::Priority::None,
            "urgent" => crate::tasks::Priority::Highest,
            label => crate::tasks::Priority::from_label(label)
                .ok_or_else(|| format!("priority must be low/medium/high/urgent, got {label:?}"))?,
        };
        let due = optional_date(args, "due")?;
        let line = crate::tasks::build_line(
            "",
            crate::tasks::Status::Todo,
            description,
            priority,
            None,
            None,
            None,
            due,
            None,
        );
        let (content, _) = read_capped(&path)?;
        let updated = match optional_str(args, "heading")? {
            Some(heading) => {
                let wanted = heading.trim().trim_start_matches('#').trim().to_lowercase();
                let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
                let at = lines
                    .iter()
                    .position(|line| {
                        line.trim_start().starts_with('#')
                            && line.trim_start_matches('#').trim().to_lowercase() == wanted
                    })
                    .ok_or_else(|| format!("no heading {heading:?} in this note"))?;
                lines.insert(at + 1, line.clone());
                let mut joined = lines.join("\n");
                joined.push('\n');
                joined
            }
            None => {
                let mut joined = content;
                if !joined.is_empty() && !joined.ends_with('\n') {
                    joined.push('\n');
                }
                joined.push_str(&line);
                joined.push('\n');
                joined
            }
        };
        check_write_size(&updated)?;
        crate::save::atomic_write(&path, &updated)
            .map_err(|error| format!("cannot write {}: {error}", self.relative(&path)))?;
        self.note_written(&path);
        Ok(json!({ "path": self.relative(&path), "task": line }))
    }

    fn task_toggle(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let line_number = args
            .get("line")
            .and_then(Value::as_u64)
            .ok_or_else(|| "line is required (1-based, from list_tasks)".to_string())?
            as usize;
        if line_number == 0 {
            return Err("line is 1-based".to_string());
        }
        let (content, _) = read_capped(&path)?;
        let lines: Vec<&str> = content.lines().collect();
        let Some(original) = lines.get(line_number - 1) else {
            return Err(format!("line {line_number} is past the end of the note"));
        };
        let replacement = crate::tasks::toggle_line(original, crate::tasks::today())
            .ok_or_else(|| format!("line {line_number} is not a task: {original:?}"))?;
        let mut out: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        out.splice(line_number - 1..line_number, replacement.iter().cloned());
        let mut updated = out.join("\n");
        updated.push('\n');
        crate::save::atomic_write(&path, &updated)
            .map_err(|error| format!("cannot write {}: {error}", self.relative(&path)))?;
        self.note_written(&path);
        Ok(json!({
            "path": self.relative(&path),
            "line": line_number,
            "now": replacement,
        }))
    }

    fn create_from_template(&mut self, args: &Value) -> Result<Value, String> {
        let template_name = required_str(args, "template")?;
        let config = load_vault_subset(&self.vault);
        let setting = config
            .templates_folder
            .as_deref()
            .unwrap_or(crate::templates::DEFAULT_FOLDER);
        let template = crate::templates::find_template(&self.vault, setting, template_name)
            .ok_or_else(|| format!("template not found: {template_name:?} (see list_templates)"))?;
        let canonical = std::fs::canonicalize(&template.path)
            .map_err(|_| "template file is unreadable".to_string())?;
        if !canonical.starts_with(&self.vault) {
            return Err("the configured templates folder is outside this vault".to_string());
        }
        let raw = std::fs::read_to_string(&canonical)
            .map_err(|error| format!("cannot read template: {error}"))?;
        let path = self.validate_relative(required_str(args, "path")?)?;
        if std::fs::symlink_metadata(&path).is_ok() {
            return Err(format!("note already exists: {}", self.relative(&path)));
        }
        let content =
            crate::templates::expand(&raw, &title_of(&path), chrono::Local::now().naive_local())
                .text;
        check_write_size(&content)?;
        ensure_parent_inside(&self.vault, &path)?;
        crate::save::atomic_write(&path, &content)
            .map_err(|error| format!("cannot create {}: {error}", self.relative(&path)))?;
        self.note_written(&path);
        Ok(json!({
            "path": self.relative(&path),
            "template": template.relative,
            "created": true,
            "bytes": content.len(),
        }))
    }

    // ---- todo boards (generic JSON, unknown fields preserved) ----

    fn write_todo_json(&mut self, path: &Path, board: &Value) -> Result<(), String> {
        let mut text = serde_json::to_string_pretty(board)
            .map_err(|error| format!("cannot serialize board: {error}"))?;
        text.push('\n');
        check_write_size(&text)?;
        ensure_parent_inside(&self.vault, path)?;
        crate::save::atomic_write(path, &text)
            .map_err(|error| format!("cannot write {}: {error}", self.relative(path)))?;
        self.fingerprint = vault_fingerprint(&self.vault);
        Ok(())
    }

    fn todo_create(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.validate_file_relative(required_str(args, "path")?, &["todo"])?;
        if std::fs::symlink_metadata(&path).is_ok() {
            return Err(format!("board already exists: {}", self.relative(&path)));
        }
        let titles: Vec<String> = match args.get("columns") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
            _ => vec![
                "Todo".to_string(),
                "In Progress".to_string(),
                "Finished".to_string(),
            ],
        };
        if titles.is_empty() {
            return Err("columns must not be empty".to_string());
        }
        let columns: Vec<Value> = titles
            .iter()
            .enumerate()
            .map(|(index, title)| {
                let mut column = json!({ "id": new_id("col"), "title": title });
                if index + 1 == titles.len()
                    && title.eq_ignore_ascii_case("finished")
                    && let Some(object) = column.as_object_mut()
                {
                    object.insert("done".to_string(), json!(true));
                }
                column
            })
            .collect();
        let board = json!({
            "version": 1,
            "title": optional_str(args, "title")?.map(str::to_string).unwrap_or_else(|| title_of(&path)),
            "columns": columns,
            "cards": [],
        });
        self.write_todo_json(&path, &board)?;
        Ok(json!({ "path": self.relative(&path), "created": true, "board": board }))
    }

    fn todo_column_id(board: &Value, wanted: Option<&str>) -> Result<String, String> {
        let columns = board
            .get("columns")
            .and_then(Value::as_array)
            .ok_or_else(|| "board has no columns array".to_string())?;
        match wanted {
            None => columns
                .first()
                .and_then(|column| column.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| "board has no columns".to_string()),
            Some(wanted) => columns
                .iter()
                .find(|column| {
                    column.get("id").and_then(Value::as_str) == Some(wanted)
                        || column
                            .get("title")
                            .and_then(Value::as_str)
                            .is_some_and(|title| title.eq_ignore_ascii_case(wanted))
                })
                .and_then(|column| column.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("no column {wanted:?} on this board")),
        }
    }

    fn todo_add_card(&mut self, args: &Value) -> Result<Value, String> {
        let input = required_str(args, "path")?;
        let path = self.resolve_file(input, &["todo"])?;
        let mut board = self.read_todo_json(input)?;
        let column_id = Self::todo_column_id(&board, optional_str(args, "column")?)?;
        let title = required_str(args, "title")?.trim();
        if title.is_empty() {
            return Err("title must not be empty".to_string());
        }
        let order = board
            .get("cards")
            .and_then(Value::as_array)
            .map(|cards| {
                cards
                    .iter()
                    .filter(|card| {
                        card.get("column_id").and_then(Value::as_str) == Some(column_id.as_str())
                    })
                    .filter_map(|card| card.get("order").and_then(Value::as_f64))
                    .fold(0.0_f64, f64::max)
                    + 1.0
            })
            .unwrap_or(1.0);
        let now = crate::mcp_log::now_stamp();
        let mut card = json!({
            "id": new_id("card"),
            "column_id": column_id,
            "title": title,
            "order": order,
            "created": now,
            "updated": now,
        });
        apply_card_fields(&mut card, args)?;
        let card_id = card["id"].clone();
        board
            .get_mut("cards")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "board has no cards array".to_string())?
            .push(card);
        self.write_todo_json(&path, &board)?;
        Ok(json!({ "path": self.relative(&path), "card_id": card_id, "column_id": column_id }))
    }

    fn todo_update_card(&mut self, args: &Value) -> Result<Value, String> {
        let input = required_str(args, "path")?;
        let path = self.resolve_file(input, &["todo"])?;
        let mut board = self.read_todo_json(input)?;
        let card_id = required_str(args, "card_id")?;
        let card = board
            .get_mut("cards")
            .and_then(Value::as_array_mut)
            .and_then(|cards| {
                cards
                    .iter_mut()
                    .find(|card| card.get("id").and_then(Value::as_str) == Some(card_id))
            })
            .ok_or_else(|| format!("no card {card_id:?} on this board"))?;
        if let Some(title) = optional_str(args, "title")? {
            card["title"] = json!(title);
        }
        apply_card_fields(card, args)?;
        card["updated"] = json!(crate::mcp_log::now_stamp());
        let updated = card.clone();
        self.write_todo_json(&path, &board)?;
        Ok(json!({ "path": self.relative(&path), "card": updated }))
    }

    fn todo_move_card(&mut self, args: &Value) -> Result<Value, String> {
        let input = required_str(args, "path")?;
        let path = self.resolve_file(input, &["todo"])?;
        let mut board = self.read_todo_json(input)?;
        let column_id = Self::todo_column_id(&board, Some(required_str(args, "column")?))?;
        let done_column = board
            .get("columns")
            .and_then(Value::as_array)
            .is_some_and(|columns| {
                columns.iter().any(|column| {
                    column.get("id").and_then(Value::as_str) == Some(column_id.as_str())
                        && column.get("done").and_then(Value::as_bool) == Some(true)
                })
            });
        let card_id = required_str(args, "card_id")?.to_string();
        // Fractional order: place after the current last card in the
        // target column (index is accepted for API compatibility;
        // exact fractional placement is the board UI's drag job).
        let order = board
            .get("cards")
            .and_then(Value::as_array)
            .map(|cards| {
                cards
                    .iter()
                    .filter(|card| {
                        card.get("column_id").and_then(Value::as_str) == Some(column_id.as_str())
                            && card.get("id").and_then(Value::as_str) != Some(card_id.as_str())
                    })
                    .filter_map(|card| card.get("order").and_then(Value::as_f64))
                    .fold(0.0_f64, f64::max)
                    + 1.0
            })
            .unwrap_or(1.0);
        let card = board
            .get_mut("cards")
            .and_then(Value::as_array_mut)
            .and_then(|cards| {
                cards
                    .iter_mut()
                    .find(|card| card.get("id").and_then(Value::as_str) == Some(&card_id))
            })
            .ok_or_else(|| format!("no card {card_id:?} on this board"))?;
        card["column_id"] = json!(column_id);
        card["order"] = json!(order);
        card["updated"] = json!(crate::mcp_log::now_stamp());
        if done_column {
            card["completed"] = json!(crate::mcp_log::now_stamp());
        } else if let Some(object) = card.as_object_mut() {
            object.remove("completed");
        }
        self.write_todo_json(&path, &board)?;
        Ok(json!({
            "path": self.relative(&path),
            "card_id": card_id,
            "column_id": column_id,
        }))
    }

    fn todo_delete_card(&mut self, args: &Value) -> Result<Value, String> {
        let input = required_str(args, "path")?;
        let path = self.resolve_file(input, &["todo"])?;
        let mut board = self.read_todo_json(input)?;
        let card_id = required_str(args, "card_id")?;
        let cards = board
            .get_mut("cards")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "board has no cards array".to_string())?;
        let before = cards.len();
        cards.retain(|card| card.get("id").and_then(Value::as_str) != Some(card_id));
        if cards.len() == before {
            return Err(format!("no card {card_id:?} on this board"));
        }
        self.write_todo_json(&path, &board)?;
        Ok(json!({ "path": self.relative(&path), "deleted_card": card_id }))
    }

    // ---- canvas / base / kanban ----

    fn canvas_create(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.validate_file_relative(required_str(args, "path")?, &["canvas"])?;
        if std::fs::symlink_metadata(&path).is_ok() {
            return Err(format!("canvas already exists: {}", self.relative(&path)));
        }
        let board = json!({
            "nodes": args.get("nodes").cloned().unwrap_or_else(|| json!([])),
            "edges": args.get("edges").cloned().unwrap_or_else(|| json!([])),
        });
        let text = serde_json::to_string_pretty(&board).map_err(|error| error.to_string())?;
        crate::canvas_pane::parse_canvas(&text)?;
        ensure_parent_inside(&self.vault, &path)?;
        crate::save::atomic_write(&path, &format!("{text}\n"))
            .map_err(|error| format!("cannot create {}: {error}", self.relative(&path)))?;
        Ok(json!({ "path": self.relative(&path), "created": true }))
    }

    fn canvas_add_node(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_file(required_str(args, "path")?, &["canvas"])?;
        let (content, _) = read_capped(&path)?;
        let mut board: Value = if content.trim().is_empty() {
            json!({ "nodes": [], "edges": [] })
        } else {
            serde_json::from_str(&content)
                .map_err(|error| format!("invalid canvas JSON: {error}"))?
        };
        let kind = required_str(args, "kind")?;
        if !["text", "file", "link"].contains(&kind) {
            return Err(format!("kind must be text/file/link, got {kind:?}"));
        }
        let x = args.get("x").and_then(Value::as_i64).unwrap_or(0);
        let y = args.get("y").and_then(Value::as_i64).unwrap_or(0);
        let mut node = json!({
            "id": new_id("node"),
            "type": kind,
            "x": x,
            "y": y,
            "width": 320,
            "height": 200,
        });
        match kind {
            "text" => node["text"] = json!(optional_str(args, "text")?.unwrap_or_default()),
            "file" => {
                node["file"] = json!(required_str(args, "file")?);
            }
            _ => {
                node["url"] = json!(required_str(args, "url")?);
            }
        }
        let node_id = node["id"].clone();
        board
            .get_mut("nodes")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "canvas has no nodes array".to_string())?
            .push(node);
        if board.get("edges").is_none() {
            board["edges"] = json!([]);
        }
        let text = serde_json::to_string_pretty(&board).map_err(|error| error.to_string())?;
        crate::canvas_pane::parse_canvas(&text)?;
        crate::save::atomic_write(&path, &format!("{text}\n"))
            .map_err(|error| format!("cannot write {}: {error}", self.relative(&path)))?;
        Ok(json!({ "path": self.relative(&path), "node_id": node_id }))
    }

    fn base_create(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.validate_file_relative(required_str(args, "path")?, &["base"])?;
        if std::fs::symlink_metadata(&path).is_ok() {
            return Err(format!("base already exists: {}", self.relative(&path)));
        }
        let content = match optional_str(args, "content")? {
            Some(content) => {
                crate::bases::BaseFile::parse(content)?;
                content.to_string()
            }
            None => crate::bases::default_base_text(),
        };
        ensure_parent_inside(&self.vault, &path)?;
        crate::save::atomic_write(&path, &content)
            .map_err(|error| format!("cannot create {}: {error}", self.relative(&path)))?;
        Ok(json!({ "path": self.relative(&path), "created": true }))
    }

    fn kanban_add_card(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let lane = required_str(args, "lane")?.trim();
        let text = required_str(args, "text")?.trim();
        if lane.is_empty() || text.is_empty() {
            return Err("lane and text must not be empty".to_string());
        }
        let (content, _) = read_capped(&path)?;
        let card = if text.starts_with("- ") {
            text.to_string()
        } else {
            format!("- [ ] {text}")
        };
        let updated = kanban_insert_card(&content, lane, &card);
        crate::save::atomic_write(&path, &updated)
            .map_err(|error| format!("cannot write {}: {error}", self.relative(&path)))?;
        self.note_written(&path);
        Ok(json!({ "path": self.relative(&path), "lane": lane, "card": card }))
    }

    fn kanban_move_card(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let text = required_str(args, "text")?.trim();
        let lane = required_str(args, "lane")?.trim();
        let (content, _) = read_capped(&path)?;
        let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
        let at = lines
            .iter()
            .position(|line| {
                let line = line.trim();
                line == text
                    || line
                        .strip_prefix("- [ ] ")
                        .or_else(|| line.strip_prefix("- [x] "))
                        .or_else(|| line.strip_prefix("- "))
                        .is_some_and(|card| card.trim() == text)
            })
            .ok_or_else(|| format!("no kanban card matching {text:?}"))?;
        let card = lines.remove(at);
        let joined = lines.join("\n");
        let updated = kanban_insert_card(&joined, lane, card.trim());
        crate::save::atomic_write(&path, &updated)
            .map_err(|error| format!("cannot write {}: {error}", self.relative(&path)))?;
        self.note_written(&path);
        Ok(json!({ "path": self.relative(&path), "lane": lane, "card": card.trim() }))
    }

    fn export_note(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let format = required_str(args, "format")?;
        let extension = match format {
            "html" => "html",
            "pdf" => "pdf",
            "text" => "txt",
            other => {
                return Err(format!("format must be html/pdf/text, got {other:?}"));
            }
        };
        let output = match optional_str(args, "output")? {
            Some(output) => self.validate_file_relative(output, &[extension])?,
            None => path.with_extension(extension),
        };
        if output == path {
            return Err("export output would overwrite the note".to_string());
        }
        let (content, _) = read_capped(&path)?;
        let title = title_of(&path);
        ensure_parent_inside(&self.vault, &output)?;
        let bytes = match format {
            "html" => {
                let opts = crate::export::HtmlOptions {
                    base_dir: path.parent().map(Path::to_path_buf),
                    vault_root: Some(self.vault.clone()),
                    ..Default::default()
                };
                let html = crate::export::note_to_html_document(&title, &content, &opts, None);
                crate::save::atomic_write(&output, &html)
                    .map_err(|error| format!("cannot write export: {error}"))?;
                html.len()
            }
            "text" => {
                let text = crate::export::markdown_to_plain_text(&title, &content, true);
                crate::save::atomic_write(&output, &text)
                    .map_err(|error| format!("cannot write export: {error}"))?;
                text.len()
            }
            _ => {
                let opts = crate::pdf_export::PdfExportOptions {
                    title,
                    base_dir: path.parent().map(Path::to_path_buf),
                    ..Default::default()
                };
                let pdf = crate::pdf_export::export_markdown_to_pdf(&content, &opts)?;
                crate::save::atomic_write_bytes(&output, &pdf)
                    .map_err(|error| format!("cannot write export: {error}"))?;
                pdf.len()
            }
        };
        Ok(json!({
            "path": self.relative(&path),
            "format": format,
            "output": self.relative(&output),
            "bytes": bytes,
        }))
    }

    fn open_note(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        let mode = optional_str(args, "mode")?;
        if let Some(mode) = mode
            && !["block", "live-preview", "source", "reading"].contains(&mode)
        {
            return Err(format!(
                "mode must be block/live-preview/source/reading, got {mode:?}"
            ));
        }
        let split = optional_str(args, "split")?;
        if let Some(split) = split
            && !["right", "down"].contains(&split)
        {
            return Err(format!("split must be right/down, got {split:?}"));
        }
        let request = crate::single_instance::OpenRequest::OpenNote {
            vault: self.vault.display().to_string(),
            path: self.relative(&path),
            new_tab: optional_bool(args, "new_tab", false)?,
            split: split.map(str::to_string),
            mode: mode.map(str::to_string),
            heading: optional_str(args, "heading")?.map(str::to_string),
        };
        self.forward_to_gui(request)?;
        Ok(json!({
            "path": self.relative(&path),
            "opened": true,
            "new_tab": optional_bool(args, "new_tab", false)?,
            "split": split,
            "mode": mode,
        }))
    }

    fn forward_to_gui(&self, request: crate::single_instance::OpenRequest) -> Result<(), String> {
        let config_dir = crate::single_instance::default_config_dir()
            .ok_or_else(|| "no config directory to reach the GUI through".to_string())?;
        if crate::single_instance::forward(&config_dir, &request) {
            Ok(())
        } else {
            Err("the MindVault GUI is not running (or did not answer); \
                 open MindVault first, then retry"
                .to_string())
        }
    }

    // ---- destructive ----

    fn rename_note(&mut self, args: &Value) -> Result<Value, String> {
        let old = self.resolve_existing(required_str(args, "path")?)?;
        // Renaming to `.todo` converts the note into a board:
        // the file moves as-is (empty content auto-inits to
        // the basic board; non-empty markdown stays untouched
        // and surfaces as a corrupt board, never overwritten),
        // and it leaves the note index.
        if crate::todo_format::is_todo_name(required_str(args, "new_path")?) {
            let new = self.validate_file_relative(required_str(args, "new_path")?, &["todo"])?;
            if std::fs::symlink_metadata(&new).is_ok() {
                return Err(format!("target already exists: {}", self.relative(&new)));
            }
            ensure_parent_inside(&self.vault, &new)?;
            std::fs::rename(&old, &new).map_err(|error| {
                format!(
                    "cannot rename {} to {}: {error}",
                    self.relative(&old),
                    self.relative(&new)
                )
            })?;
            // Blank content becomes the basic board now; corrupt
            // non-empty content is left exactly as found.
            let _ = self.read_todo_json(&self.relative(&new));
            self.index = VaultIndex::build(&self.vault);
            self.fingerprint = vault_fingerprint(&self.vault);
            return Ok(json!({
                "from": self.relative(&old),
                "to": self.relative(&new),
                "todo": true,
            }));
        }
        let new = self.validate_relative(required_str(args, "new_path")?)?;
        if new == old {
            return Err("new_path is the same as path".to_string());
        }
        if std::fs::symlink_metadata(&new).is_ok() {
            return Err(format!("target already exists: {}", self.relative(&new)));
        }
        ensure_parent_inside(&self.vault, &new)?;
        // Link rewrite plan, like the app: bare [[Old]] only when the
        // old stem was unique; new stem uniqueness decides bare vs
        // path-qualified replacement.
        let old_stem = title_of(&old).to_lowercase();
        let new_stem = title_of(&new).to_lowercase();
        let count_stem = |stem: &str, excluding: &Path| {
            self.index
                .entries()
                .filter(|entry| entry.path != excluding && entry.title.to_lowercase() == stem)
                .count()
        };
        let rename = crate::link_rewrite::LinkRename {
            old_path: old.clone(),
            new_path: new.clone(),
            old_stem_unique: count_stem(&old_stem, &old) == 0,
            new_stem_unique: count_stem(&new_stem, &old) == 0,
        };
        std::fs::rename(&old, &new).map_err(|error| {
            format!(
                "cannot rename {} to {}: {error}",
                self.relative(&old),
                self.relative(&new)
            )
        })?;
        let mut rewritten_files = 0usize;
        let mut replacements = 0usize;
        let candidates: Vec<PathBuf> = self
            .index
            .entries()
            .map(|entry| entry.path.clone())
            .collect();
        for candidate in candidates {
            let source_path = if candidate == old {
                new.clone()
            } else {
                candidate.clone()
            };
            let Ok(content) = std::fs::read_to_string(&source_path) else {
                continue;
            };
            let moved_from = (candidate == old).then_some(old.as_path());
            if let Some(outcome) = crate::link_rewrite::rewrite_links(
                &content,
                Some(&self.vault),
                &source_path,
                moved_from,
                std::slice::from_ref(&rename),
            ) {
                if crate::save::atomic_write(&source_path, &outcome.content).is_ok() {
                    rewritten_files += 1;
                    replacements += outcome.replacements;
                }
            }
        }
        self.index = VaultIndex::build(&self.vault);
        self.fingerprint = vault_fingerprint(&self.vault);
        Ok(json!({
            "from": self.relative(&old),
            "to": self.relative(&new),
            "rewritten_files": rewritten_files,
            "link_replacements": replacements,
        }))
    }

    fn delete_note(&mut self, args: &Value) -> Result<Value, String> {
        let path = self.resolve_existing(required_str(args, "path")?)?;
        crate::trash::move_to_trash(&path)
            .map_err(|error| format!("cannot trash {}: {error}", self.relative(&path)))?;
        self.index = VaultIndex::build(&self.vault);
        self.fingerprint = vault_fingerprint(&self.vault);
        Ok(json!({ "path": self.relative(&path), "trashed": true }))
    }

    fn delete_file(&mut self, args: &Value) -> Result<Value, String> {
        let input = required_str(args, "path")?.trim();
        // Any extension, but still vault-relative/no hidden/no escape.
        let path = self.validate_any_relative(input)?;
        let canonical =
            std::fs::canonicalize(&path).map_err(|_| format!("not found: {input:?}"))?;
        if !canonical.starts_with(&self.vault) || canonical == self.vault {
            return Err("path resolves outside the vault (or is the vault)".to_string());
        }
        crate::trash::move_to_trash(&canonical)
            .map_err(|error| format!("cannot trash {input}: {error}"))?;
        self.index = VaultIndex::build(&self.vault);
        self.fingerprint = vault_fingerprint(&self.vault);
        Ok(json!({ "path": self.relative(&canonical), "trashed": true }))
    }

    fn validate_any_relative(&self, input: &str) -> Result<PathBuf, String> {
        if input.is_empty()
            || input.contains('\\')
            || input.contains('\0')
            || Path::new(input).is_absolute()
            || input.starts_with('/')
        {
            return Err(format!("path must be vault-relative: {input:?}"));
        }
        let mut path = self.vault.clone();
        for part in input.split('/') {
            let part = part.trim();
            if part.is_empty() || part == "." || part == ".." || part.starts_with('.') {
                return Err(format!("path escapes or is hidden/malformed: {input:?}"));
            }
            path.push(part);
        }
        Ok(path)
    }

    fn git_commit(&mut self, args: &Value) -> Result<Value, String> {
        let message = required_str(args, "message")?.trim();
        if message.is_empty() {
            return Err("message must not be empty".to_string());
        }
        let snap = crate::git::snapshot(&self.vault)?
            .ok_or_else(|| "the vault is not a git repository".to_string())?;
        crate::git::stage_all(&snap.root, &snap.vault_prefix)?;
        let output = crate::git::commit(&snap.root, message)?;
        Ok(json!({ "committed": true, "message": message, "output": output }))
    }

    // ---- admin ----

    fn settings_set(&mut self, args: &Value) -> Result<Value, String> {
        let scope = optional_str(args, "scope")?.unwrap_or("global");
        let key = required_str(args, "key")?.trim();
        if key.is_empty() {
            return Err("key must not be empty".to_string());
        }
        // No tier may widen its own access: MCP capability keys are
        // Settings-UI-only, whatever tier the caller holds.
        if key == "mcp" || key.starts_with("mcp.") {
            return Err("mcp.* capability settings cannot be changed over MCP; \
                 use MindVault Settings \u{2192} General \u{2192} MCP server"
                .to_string());
        }
        let value = args
            .get("value")
            .cloned()
            .ok_or_else(|| "value is required".to_string())?;
        let path = self.settings_path(scope)?;
        let mut settings = self.read_settings_json(scope)?;
        let previous = dotted_get(&settings, key).cloned();
        dotted_set(&mut settings, key, value.clone())?;
        // Validate the merged file still parses as the app's state
        // shape (unknown keys are preserved for future versions, but
        // a known key with the wrong type is refused here instead of
        // being salvaged away at next launch).
        let valid = match scope {
            "global" => serde_json::from_value::<vault_config::GlobalState>(settings.clone())
                .map(|_| ())
                .map_err(|error| error.to_string()),
            _ => serde_json::from_value::<vault_config::VaultState>(settings.clone())
                .map(|_| ())
                .map_err(|error| error.to_string()),
        };
        if let Err(error) = valid {
            return Err(format!(
                "value for {key:?} does not fit the setting: {error}"
            ));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create config folder: {error}"))?;
        }
        let mut text =
            serde_json::to_string_pretty(&settings).map_err(|error| error.to_string())?;
        text.push('\n');
        crate::save::atomic_write(&path, &text)
            .map_err(|error| format!("cannot write settings: {error}"))?;
        Ok(json!({
            "scope": scope,
            "key": key,
            "previous": previous,
            "value": value,
            "note": "written through to the state file; a running GUI picks \
                     it up on next launch/vault reload (command_execute is \
                     the live path)",
        }))
    }

    fn command_execute(&mut self, args: &Value) -> Result<Value, String> {
        let command = required_str(args, "command")?.trim();
        // Built-ins are validated here; plugin:/macro: ids pass
        // through to the GUI, which owns those registries.
        if !command.starts_with("plugin:")
            && !command.starts_with("macro:")
            && crate::commands::command(command).is_none()
        {
            return Err(format!("unknown command {command:?} (see commands_list)"));
        }
        self.forward_to_gui(crate::single_instance::OpenRequest::Command {
            id: command.to_string(),
        })?;
        Ok(json!({ "command": command, "dispatched": true }))
    }

    fn update_check(&mut self) -> Result<Value, String> {
        // Same feed resolution as the GUI pill: env override wins,
        // then the user's custom feed from Settings -> Updates.
        let global = crate::vault_config::load_global();
        let custom =
            (global.update_source == "custom").then_some(global.update_custom_url.as_str());
        let Some(feed) = crate::update::feed_for(custom)? else {
            return Ok(json!({
                "current": crate::update::current_version().to_string(),
                "update_available": false,
                "note": "update checks are disabled (MINDVAULT_UPDATE_FEED=off)",
            }));
        };
        let cache = crate::update::FeedCache {
            etag: global.update_etag.clone(),
            body: global.update_cached_feed.clone(),
        };
        let outcome = crate::update::check_feed(&feed, &cache)
            .map_err(|error| error.message)?
            .outcome;
        Ok(json!({
            "current": crate::update::current_version().to_string(),
            "update_available": matches!(
                outcome,
                crate::update::CheckOutcome::Available(_)
            ),
            "message": outcome.notice(),
        }))
    }

    // ---- admin: GUI UI control ---------------------------------------
    //
    // ui_open/ui_theme/ui_state/ui_screenshot forward a UI request
    // over the single-instance IPC with a reply_id, so the GUI
    // confirms what it actually did (its live UI state) instead
    // of the bare ack command_execute settles for. All argument
    // validation happens here, before forwarding, so a bad call
    // fails the same way whether or not the GUI is running.

    fn ui_open(&mut self, args: &Value) -> Result<Value, String> {
        let (target, tab_from_target) = normalize_ui_target(required_str(args, "target")?)?;
        let tab = match (optional_str(args, "tab")?, tab_from_target) {
            (Some(tab), Some(from_target)) if normalize_id(tab) != from_target => {
                return Err(format!(
                    "tab given twice and disagreeing: {tab:?} vs target tab {from_target:?}"
                ));
            }
            (Some(tab), _) => Some(normalize_id(tab)),
            (None, from_target) => from_target,
        };
        let path = optional_str(args, "path")?;
        let (target, path, tab) = validate_ui_open(&target, path, tab.as_deref())?;
        // File targets resolve (and prove existence) in this
        // vault before the GUI is asked to switch to it.
        let path = match (target.as_str(), path) {
            ("note", Some(path)) => Some(self.relative(&self.resolve_existing(&path)?)),
            ("todo", Some(path)) => Some(self.relative(&self.resolve_file(&path, &["todo"])?)),
            ("canvas", Some(path)) => Some(self.relative(&self.resolve_file(&path, &["canvas"])?)),
            ("base", Some(path)) => Some(self.relative(&self.resolve_file(&path, &["base"])?)),
            (_, path) => path,
        };
        let request = crate::single_instance::OpenRequest::UiOpen {
            vault: self.vault.display().to_string(),
            target: target.clone(),
            path: path.clone(),
            tab: tab.clone(),
            reply_id: Some(new_id("ui")),
        };
        let mut state = self.forward_ui(request, "ui_open")?;
        if let Some(object) = state.as_object_mut() {
            object.insert("requested_target".to_string(), target.into());
            object.insert(
                "requested_path".to_string(),
                path.map(Value::from).unwrap_or(Value::Null),
            );
            object.insert(
                "requested_tab".to_string(),
                tab.map(Value::from).unwrap_or(Value::Null),
            );
        }
        Ok(state)
    }

    fn ui_theme(&mut self, args: &Value) -> Result<Value, String> {
        let (theme, appearance) = validate_ui_theme(
            optional_str(args, "theme")?,
            optional_str(args, "appearance")?,
        )?;
        let request = crate::single_instance::OpenRequest::UiTheme {
            theme: theme.clone(),
            appearance: appearance.clone(),
            reply_id: Some(new_id("ui")),
        };
        let mut state = self.forward_ui(request, "ui_theme")?;
        if let Some(object) = state.as_object_mut() {
            object.insert(
                "requested_theme".to_string(),
                theme.map(Value::from).unwrap_or(Value::Null),
            );
            object.insert(
                "requested_appearance".to_string(),
                appearance.map(Value::from).unwrap_or(Value::Null),
            );
        }
        Ok(state)
    }

    fn ui_state(&self) -> Value {
        let request = crate::single_instance::OpenRequest::UiState {
            reply_id: Some(new_id("ui")),
        };
        match self.forward_ui(request, "ui_state") {
            Ok(state) => json!({
                "gui_running": true,
                "confirmed": state.get("confirmed").cloned().unwrap_or(json!(true)),
                "state": state,
            }),
            // No answer is itself the answer for ui_state: report
            // it structurally instead of as a tool error.
            Err(message) => json!({
                "gui_running": false,
                "confirmed": false,
                "state": Value::Null,
                "note": message,
            }),
        }
    }

    fn ui_screenshot(&mut self, args: &Value) -> Result<Value, String> {
        let path = validate_screenshot_path(required_str(args, "path")?, &self.vault)?;
        let request = crate::single_instance::OpenRequest::UiScreenshot {
            path: path.display().to_string(),
            reply_id: Some(new_id("ui")),
        };
        // The GUI replies with the honest capture-API error (see
        // the handler); forward_ui surfaces it verbatim. If no
        // GUI answers, that error names both possibilities.
        self.forward_ui(request, "ui_screenshot")
    }

    /// Forward one UI request and interpret the reply channel.
    /// `Ok` carries the GUI's state payload plus `gui_running` /
    /// `confirmed`; an ack without a payload (a GUI that does
    /// not speak the reply channel) is dispatched-but-unconfirmed,
    /// never dressed up as verified.
    fn forward_ui(
        &self,
        request: crate::single_instance::OpenRequest,
        tool: &str,
    ) -> Result<Value, String> {
        use crate::single_instance::ForwardReply;
        let config_dir = crate::single_instance::default_config_dir()
            .ok_or_else(|| "no config directory to reach the GUI through".to_string())?;
        match crate::single_instance::forward_with_reply(
            &config_dir,
            &request,
            std::time::Duration::from_secs(8),
        ) {
            ForwardReply::Replied(payload) => {
                let mut value: Value = serde_json::from_str(&payload).map_err(|error| {
                    format!("the GUI replied to {tool} with unreadable JSON: {error}")
                })?;
                if value.get("ok").and_then(Value::as_bool) == Some(false) {
                    return Err(value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("the GUI refused the UI request")
                        .to_string());
                }
                if let Some(object) = value.as_object_mut() {
                    object.insert("gui_running".to_string(), json!(true));
                    object.insert("confirmed".to_string(), json!(true));
                }
                Ok(value)
            }
            ForwardReply::Acked => Ok(json!({
                "gui_running": true,
                "confirmed": false,
                "note": "the running GUI acknowledged the request but sent no                          reply (no UI reply channel), so the resulting state                          is unconfirmed; verify with ui_state or visually",
            })),
            ForwardReply::Unreachable => Err(
                "the MindVault GUI is not running (or is a build too old to                  understand UI requests, which drops them without acking);                  open MindVault first, then retry"
                    .to_string(),
            ),
        }
    }

    // ---- resources & prompts ----

    fn resource_list(&self) -> Vec<Value> {
        let settings = self.settings();
        if !settings.enabled || !self.token_ok(&settings) {
            return Vec::new();
        }
        [
            ("mindvault://vault", "Vault", "Vault info and counts"),
            ("mindvault://tags", "Tags", "All tags with counts"),
            ("mindvault://graph", "Link graph", "Nodes and edges"),
            ("mindvault://stats", "Statistics", "Vault statistics"),
            ("mindvault://daily", "Daily note", "Today's daily note"),
            (
                "mindvault://settings",
                "Settings",
                "Global + vault settings (token hash removed)",
            ),
            ("mindvault://commands", "Commands", "Every app command"),
            ("mindvault://mcp-log", "MCP log", "Recent MCP activity"),
        ]
        .into_iter()
        .map(|(uri, name, description)| {
            json!({
                "uri": uri,
                "name": name,
                "description": description,
                "mimeType": "application/json",
            })
        })
        .collect()
    }

    fn read_resource(&mut self, id: Value, params: &Value) -> Value {
        let Some(uri) = params.get("uri").and_then(Value::as_str) else {
            return rpc_error(id, -32602, "invalid params: resources/read needs a uri");
        };
        let uri = uri.to_string();
        let settings = self.settings();
        let started = std::time::Instant::now();
        let outcome = if !settings.enabled {
            Err("the MCP server is disabled for this vault".to_string())
        } else if !self.token_ok(&settings) {
            Err("MCP access token missing or wrong".to_string())
        } else {
            self.refresh_if_changed();
            self.resource_text(&uri, &settings)
        };
        self.log_timed(
            "resources/read",
            Some(Tier::Read),
            Some(&json!({ "uri": uri })),
            outcome.clone().map(|text| json!({ "bytes": text.len() })),
            started.elapsed().as_millis() as u64,
        );
        match outcome {
            Ok(text) => rpc_result(
                id,
                json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": if uri.starts_with("mindvault://note/") {
                            "text/markdown"
                        } else {
                            "application/json"
                        },
                        "text": text,
                    }]
                }),
            ),
            Err(message) => rpc_error(id, -32002, &message),
        }
    }

    fn resource_text(&mut self, uri: &str, settings: &McpSettings) -> Result<String, String> {
        let pretty =
            |value: Value| serde_json::to_string_pretty(&value).map_err(|error| error.to_string());
        match uri {
            "mindvault://vault" => pretty(self.vault_info(settings)?),
            "mindvault://tags" => pretty(self.tags(&json!({}))?),
            "mindvault://graph" => pretty(self.graph(&json!({}))?),
            "mindvault://stats" => pretty(self.stats()),
            "mindvault://daily" => {
                let daily = self.daily_note(&json!({ "create": false }), settings)?;
                Ok(daily
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        format!(
                            "(no daily note yet at {})",
                            daily.get("path").and_then(Value::as_str).unwrap_or("?")
                        )
                    }))
            }
            "mindvault://settings" => pretty(json!({
                "global": self.settings_get(&json!({ "scope": "global" }))?,
                "vault": self.settings_get(&json!({ "scope": "vault" }))?,
            })),
            "mindvault://commands" => pretty(self.commands_list(&json!({}))),
            "mindvault://mcp-log" => pretty(self.mcp_log_tool(&json!({ "limit": 100 }))),
            _ => {
                if let Some(path) = uri.strip_prefix("mindvault://note/") {
                    let decoded = crate::uri::percent_decode(path)?;
                    let note = self.read_note(&json!({ "path": decoded }))?;
                    return Ok(note
                        .get("content")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string());
                }
                if let Some(path) = uri.strip_prefix("mindvault://todo/") {
                    let decoded = crate::uri::percent_decode(path)?;
                    return pretty(self.todo_read(&json!({ "path": decoded }))?);
                }
                Err(format!("unknown resource: {uri}"))
            }
        }
    }

    fn get_prompt(&mut self, id: Value, params: &Value) -> Value {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return rpc_error(id, -32602, "invalid params: prompts/get needs a name");
        };
        let name = name.to_string();
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let settings = self.settings();
        let outcome = if !settings.enabled {
            Err("the MCP server is disabled for this vault".to_string())
        } else if !self.token_ok(&settings) {
            Err("MCP access token missing or wrong".to_string())
        } else {
            self.refresh_if_changed();
            self.prompt_text(&name, &arguments, &settings)
        };
        self.log(
            "prompts/get",
            Some(Tier::Read),
            Some(&json!({ "name": name })),
            outcome.clone().map(|_| json!({ "ok": true })),
        );
        match outcome {
            Ok((description, text)) => rpc_result(
                id,
                json!({
                    "description": description,
                    "messages": [{
                        "role": "user",
                        "content": { "type": "text", "text": text },
                    }],
                }),
            ),
            Err(message) => rpc_error(id, -32602, &message),
        }
    }

    fn prompt_text(
        &mut self,
        name: &str,
        args: &Value,
        settings: &McpSettings,
    ) -> Result<(String, String), String> {
        match name {
            "summarize_note" => {
                let path = required_str(args, "path")?;
                let note = self.read_note(&json!({ "path": path }))?;
                Ok((
                    format!("Summarize {path}"),
                    format!(
                        "Summarize this MindVault note concisely, then list its \
                         key claims, open questions and any tasks:\n\n{}",
                        note.get("content")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                    ),
                ))
            }
            "find_related" => {
                let path = required_str(args, "path")?;
                let links = self.outgoing_links(&json!({ "path": path }))?;
                let backlinks = self.backlinks(&json!({ "path": path }))?;
                Ok((
                    format!("Related notes for {path}"),
                    format!(
                        "Using search_notes/read_note, find notes related to \
                         {path} beyond its direct links and explain each \
                         connection. Direct links: {links}. Backlinks: {backlinks}."
                    ),
                ))
            }
            "daily_review" => {
                let daily = self.daily_note(&json!({ "create": false }), settings)?;
                let tasks = self.list_tasks(&json!({ "status": "open", "limit": 50 }))?;
                Ok((
                    "Daily review".to_string(),
                    format!(
                        "Review today: summarize the daily note, flag overdue \
                         or due-today tasks, and suggest the top 3 priorities. \
                         Daily note: {}. Open tasks: {tasks}.",
                        daily
                            .get("content")
                            .and_then(Value::as_str)
                            .unwrap_or("(none yet)")
                    ),
                ))
            }
            "triage_tasks" => {
                let tasks = self.list_tasks(&json!({ "status": "open", "limit": 100 }))?;
                Ok((
                    "Triage open tasks".to_string(),
                    format!(
                        "Triage these open tasks by urgency and effort; call \
                         out overdue ones and anything that looks stale: {tasks}"
                    ),
                ))
            }
            "weekly_review" => {
                let stats = self.stats();
                let tasks = self.list_tasks(&json!({ "status": "all", "limit": 100 }))?;
                Ok((
                    "Weekly review".to_string(),
                    format!(
                        "Write a weekly review of this vault: what changed, \
                         what got done, what is stuck. Stats: {stats}. \
                         Tasks: {tasks}. Use search_notes for recent notes."
                    ),
                ))
            }
            other => Err(format!("unknown prompt: {other}")),
        }
    }
}

// ---- ui_* argument validation (pure; unit-tested) --------------------

/// Lowercase, trim, and fold `_`/spaces to `-`: the spelling
/// tolerance every ui_* id argument gets.
fn normalize_id(raw: &str) -> String {
    raw.trim().to_lowercase().replace(['_', ' '], "-")
}

/// Fold a `ui_open` target onto its canonical id. Also accepts
/// `settings/<tab>` / `settings:<tab>` as target+tab in one.
/// Returns (target, tab-from-target).
fn normalize_ui_target(raw: &str) -> Result<(String, Option<String>), String> {
    let normalized = normalize_id(raw);
    if let Some(tab) = normalized
        .strip_prefix("settings/")
        .or_else(|| normalized.strip_prefix("settings:"))
    {
        if tab.is_empty() {
            return Err("settings target needs a tab after the separator".to_string());
        }
        return Ok(("settings".to_string(), Some(tab.to_string())));
    }
    let target = match normalized.as_str() {
        "stats" | "vault-statistics" => "statistics",
        "palette" => "command-palette",
        "switcher" => "quick-switcher",
        "daily-note" => "daily",
        "local-graph" => "graph-local",
        "global-graph" => "graph",
        "study-mode" => "study",
        "capture" => "quick-capture",
        other => other,
    };
    if UI_OPEN_TARGETS.contains(&target) {
        Ok((target.to_string(), None))
    } else {
        Err(format!(
            "unknown ui_open target {raw:?}; valid targets: {}",
            UI_OPEN_TARGETS.join(", ")
        ))
    }
}

/// Cross-field `ui_open` validation: file targets require
/// `path`, other targets refuse it (never silently ignored),
/// `tab` belongs to settings alone and must be a real tab id.
fn validate_ui_open(
    target: &str,
    path: Option<&str>,
    tab: Option<&str>,
) -> Result<(String, Option<String>, Option<String>), String> {
    let path = path.map(str::trim).filter(|path| !path.is_empty());
    if UI_FILE_TARGETS.contains(&target) {
        if path.is_none() {
            return Err(format!(
                "ui_open target {target:?} requires a vault-relative path"
            ));
        }
    } else if path.is_some() {
        return Err(format!(
            "ui_open target {target:?} does not take a path              (only {} do); drop it instead of it being ignored",
            UI_FILE_TARGETS.join("/")
        ));
    }
    let tab = match (target, tab) {
        ("settings", Some(tab)) => {
            let tab = normalize_id(tab);
            if crate::settings::SettingsTab::from_id(&tab).is_none() {
                return Err(format!(
                    "unknown settings tab {tab:?}; valid tabs: {}",
                    crate::settings::SettingsTab::ALL
                        .iter()
                        .map(|tab| tab.id())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            Some(tab)
        }
        ("settings", None) => None,
        (_, Some(tab)) => {
            return Err(format!(
                "tab {tab:?} only applies to ui_open target \"settings\""
            ));
        }
        (_, None) => None,
    };
    Ok((target.to_string(), path.map(str::to_string), tab))
}

/// Resolve `ui_theme` arguments to (exact theme name, appearance)
/// to forward. `theme` may be an exact bundled name
/// (case-insensitive) or a family name, which needs `appearance`
/// to pick its dark/light (non-glass) variant when the family
/// has both. An exact theme plus a conflicting appearance
/// resolves through the family's counterpart, so what is
/// forwarded is always one exact theme — except appearance-only,
/// which the GUI resolves against its current family.
fn validate_ui_theme(
    theme: Option<&str>,
    appearance: Option<&str>,
) -> Result<(Option<String>, Option<String>), String> {
    let appearance = match appearance.map(normalize_id).as_deref() {
        None => None,
        Some("dark") => Some("dark".to_string()),
        Some("light") => Some("light".to_string()),
        Some(other) => {
            return Err(format!(
                "appearance must be \"dark\" or \"light\", got {other:?}"
            ));
        }
    };
    let theme = theme.map(crate::themes::canonical_theme_name);
    let Some(theme) = theme
        .as_deref()
        .map(str::trim)
        .filter(|theme| !theme.is_empty())
    else {
        if appearance.is_none() {
            return Err(
                "ui_theme needs a theme and/or an appearance (both were empty)".to_string(),
            );
        }
        return Ok((None, appearance));
    };
    let wanted_appearance = appearance.as_deref().map(|appearance| {
        if appearance == "dark" {
            ::theme::Appearance::Dark
        } else {
            ::theme::Appearance::Light
        }
    });
    // Exact bundled name, case-insensitive.
    if let Some(def) = crate::themes::all()
        .iter()
        .find(|def| def.name.eq_ignore_ascii_case(theme))
    {
        let resolved = match wanted_appearance {
            Some(wanted) if def.appearance != wanted => {
                crate::themes::counterpart(def.name, wanted).ok_or_else(|| {
                    format!(
                        "theme family {:?} has no {} variant",
                        def.family,
                        appearance.as_deref().unwrap_or_default()
                    )
                })?
            }
            _ => def.name,
        };
        return Ok((Some(resolved.to_string()), appearance));
    }
    // Family name: pick the variant the appearance names.
    let family: Vec<_> = crate::themes::all()
        .iter()
        .filter(|def| def.family.eq_ignore_ascii_case(theme))
        .collect();
    if !family.is_empty() {
        let Some(wanted) = wanted_appearance else {
            let variants: Vec<&str> = family.iter().map(|def| def.name).collect();
            return Err(format!(
                "{theme:?} is a theme family, not an exact theme; pass                  appearance dark/light or one exact name: {}",
                variants.join(", ")
            ));
        };
        // Prefer the non-glass variant; glass stays an exact-name pick.
        let def = family
            .iter()
            .find(|def| def.appearance == wanted && !def.glass)
            .or_else(|| family.iter().find(|def| def.appearance == wanted))
            .ok_or_else(|| {
                format!(
                    "theme family {theme:?} has no {} variant",
                    appearance.as_deref().unwrap_or_default()
                )
            })?;
        return Ok((Some(def.name.to_string()), appearance));
    }
    Err(format!(
        "unknown theme {theme:?}; pass an exact bundled theme name          (e.g. \"Coral Dark\", \"MindVault Default Light\", \"MindVault Default Dark Glass\")          or a family name with appearance"
    ))
}

/// Validate a `ui_screenshot` output path: a `.png` file, either
/// absolute (admin tier staging shots outside the vault) or
/// vault-relative without escapes. The parent folder must
/// already exist — creating directories is not this tool's job,
/// and failing here beats failing after a capture that cannot
/// happen anyway.
fn validate_screenshot_path(raw: &str, vault: &Path) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains('\0') {
        return Err("ui_screenshot path must not be empty".to_string());
    }
    let path = Path::new(raw);
    if !raw.to_lowercase().ends_with(".png") {
        return Err(format!("ui_screenshot path must end in .png, got {raw:?}"));
    }
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        if raw.contains('\\') || raw.split('/').any(|part| part == ".." || part.is_empty()) {
            return Err(format!(
                "vault-relative screenshot path must not escape the vault: {raw:?}"
            ));
        }
        vault.join(path)
    };
    if resolved.is_dir() {
        return Err(format!(
            "ui_screenshot path is a folder: {}",
            resolved.display()
        ));
    }
    match resolved.parent() {
        Some(parent) if parent.is_dir() => Ok(resolved),
        Some(parent) => Err(format!(
            "ui_screenshot parent folder does not exist: {}",
            parent.display()
        )),
        None => Err(format!("ui_screenshot path has no parent folder: {raw:?}")),
    }
}

fn resource_templates() -> Vec<Value> {
    vec![
        json!({
            "uriTemplate": "mindvault://note/{path}",
            "name": "Note",
            "description": "A note's markdown by vault-relative path (URL-encoded)",
            "mimeType": "text/markdown",
        }),
        json!({
            "uriTemplate": "mindvault://todo/{path}",
            "name": "Todo board",
            "description": "A .todo board by vault-relative path (URL-encoded)",
            "mimeType": "application/json",
        }),
    ]
}

fn prompt_definitions() -> Vec<Value> {
    let prompt = |name: &str, description: &str, args: &[&str]| {
        json!({
            "name": name,
            "description": description,
            "arguments": args.iter().map(|arg| json!({
                "name": arg,
                "description": arg,
                "required": true,
            })).collect::<Vec<_>>(),
        })
    };
    vec![
        prompt(
            "summarize_note",
            "Summarize a note with claims/questions/tasks",
            &["path"],
        ),
        prompt(
            "find_related",
            "Find notes related to a note beyond direct links",
            &["path"],
        ),
        prompt(
            "daily_review",
            "Review today's daily note + open tasks",
            &[],
        ),
        prompt("triage_tasks", "Triage open tasks by urgency/effort", &[]),
        prompt(
            "weekly_review",
            "Weekly vault review from stats + tasks",
            &[],
        ),
    ]
}

// ---- shared helpers for the full-control tools ----

fn prop_value_json(value: &crate::properties::PropValue) -> Value {
    use crate::properties::PropValue;
    match value {
        PropValue::Text(text) | PropValue::Raw(text) | PropValue::Date(text) => {
            json!(text)
        }
        PropValue::Number(raw) => raw
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| json!(raw)),
        PropValue::Bool(flag) => json!(flag),
        PropValue::List(items) | PropValue::Tags(items) => json!(items),
        PropValue::Empty => Value::Null,
    }
}

fn prop_value_from_json(key: &str, value: &Value) -> Result<crate::properties::PropValue, String> {
    use crate::properties::PropValue;
    Ok(match value {
        Value::String(text) => {
            if crate::properties::is_date(text.trim()) {
                PropValue::Date(text.trim().to_string())
            } else {
                PropValue::Text(text.clone())
            }
        }
        Value::Number(number) => PropValue::Number(number.to_string()),
        Value::Bool(flag) => PropValue::Bool(*flag),
        Value::Array(items) => {
            let items: Vec<String> = items
                .iter()
                .map(|item| match item {
                    Value::String(text) => Ok(text.clone()),
                    Value::Number(number) => Ok(number.to_string()),
                    Value::Bool(flag) => Ok(flag.to_string()),
                    Value::Null | Value::Array(_) | Value::Object(_) => {
                        Err("property list items must be strings/numbers/booleans".to_string())
                    }
                })
                .collect::<Result<_, _>>()?;
            if key.eq_ignore_ascii_case("tags") || key.eq_ignore_ascii_case("tag") {
                PropValue::Tags(items)
            } else {
                PropValue::List(items)
            }
        }
        Value::Null | Value::Object(_) => {
            return Err(
                "property value must be a string, number, boolean, list, or null".to_string(),
            );
        }
    })
}

fn base_value_from_prop(value: &crate::properties::PropValue) -> crate::bases::Value {
    use crate::bases::Value as BaseValue;
    use crate::properties::PropValue;
    match value {
        PropValue::Text(text) | PropValue::Raw(text) => BaseValue::Str(text.clone()),
        PropValue::Number(raw) => raw
            .trim()
            .parse::<f64>()
            .map(BaseValue::Num)
            .unwrap_or_else(|_| BaseValue::Str(raw.clone())),
        PropValue::Bool(flag) => BaseValue::Bool(*flag),
        PropValue::Date(raw) => chrono::NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
            .map(BaseValue::Date)
            .unwrap_or_else(|_| BaseValue::Str(raw.clone())),
        PropValue::List(items) | PropValue::Tags(items) => {
            BaseValue::List(items.iter().cloned().map(BaseValue::Str).collect())
        }
        PropValue::Empty => BaseValue::Null,
    }
}

/// Apply the shared optional card fields (description/priority/due/
/// labels/color) from tool arguments onto a todo card object.
fn apply_card_fields(card: &mut Value, args: &Value) -> Result<(), String> {
    if let Some(description) = optional_str(args, "description")? {
        card["description"] = json!(description);
    }
    if let Some(priority) = optional_str(args, "priority")? {
        if !["low", "medium", "high", "urgent", "none"].contains(&priority) {
            return Err(format!(
                "priority must be low/medium/high/urgent/none, got {priority:?}"
            ));
        }
        if priority == "none" {
            if let Some(object) = card.as_object_mut() {
                object.remove("priority");
            }
        } else {
            card["priority"] = json!(priority);
        }
    }
    if let Some(due) = optional_str(args, "due")? {
        chrono::NaiveDate::parse_from_str(due.trim(), "%Y-%m-%d")
            .map_err(|_| format!("due must be YYYY-MM-DD, got {due:?}"))?;
        card["due"] = json!(due.trim());
    }
    if let Some(labels) = args.get("labels") {
        let labels: Vec<String> = labels
            .as_array()
            .ok_or_else(|| "labels must be an array of strings".to_string())?
            .iter()
            .filter_map(|label| label.as_str().map(str::to_string))
            .collect();
        card["labels"] = json!(labels);
    }
    if let Some(color) = optional_str(args, "color")? {
        card["color"] = json!(color);
    }
    Ok(())
}

/// Stable-enough unique id (`card-…`, `col-…`, `node-…`) without an
/// RNG dependency: time + pid + counter through SplitMix64.
fn new_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    let mut state = nanos
        ^ (u64::from(std::process::id()) << 32)
        ^ COUNTER
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    format!("{prefix}-{:x}", z ^ (z >> 31))
}

/// Kanban lanes from a note body: `## Lane` headings, `- [ ] card`
/// lines under them (the Obsidian Kanban shape).
fn kanban_lanes(body: &str) -> Vec<(String, Vec<String>)> {
    let mut lanes: Vec<(String, Vec<String>)> = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(title) = trimmed.strip_prefix("## ") {
            lanes.push((title.trim().to_string(), Vec::new()));
        } else if let Some((_, cards)) = lanes.last_mut()
            && (trimmed.starts_with("- [ ]")
                || trimmed.starts_with("- [x]")
                || trimmed.starts_with("- [X]")
                || trimmed.starts_with("- "))
            && !trimmed.starts_with("- [ ] %%")
        {
            let card = trimmed
                .strip_prefix("- [ ] ")
                .or_else(|| trimmed.strip_prefix("- [x] "))
                .or_else(|| trimmed.strip_prefix("- [X] "))
                .or_else(|| trimmed.strip_prefix("- "))
                .unwrap_or(trimmed);
            cards.push(card.trim().to_string());
        }
    }
    lanes
}

/// Insert a card line at the end of `lane` (creating the lane at the
/// end of the note when missing), preserving everything else.
fn kanban_insert_card(content: &str, lane: &str, card: &str) -> String {
    let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
    let heading = format!("## {lane}");
    match lines
        .iter()
        .position(|line| line.trim().eq_ignore_ascii_case(&heading))
    {
        Some(at) => {
            // End of this lane: next `## ` heading or the settings block.
            let mut end = lines.len();
            for (index, line) in lines.iter().enumerate().skip(at + 1) {
                let trimmed = line.trim();
                if trimmed.starts_with("## ") || trimmed == "%% kanban:settings" {
                    end = index;
                    break;
                }
            }
            while end > at + 1 && lines[end - 1].trim().is_empty() {
                end -= 1;
            }
            lines.insert(end, card.to_string());
        }
        None => {
            if lines.last().is_some_and(|line| !line.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(heading);
            lines.push(String::new());
            lines.push(card.to_string());
        }
    }
    let mut joined = lines.join("\n");
    joined.push('\n');
    joined
}

fn dotted_get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    let mut current = value;
    for part in key.split('.') {
        current = current.get(part)?;
    }
    Some(current)
}

fn dotted_set(value: &mut Value, key: &str, new_value: Value) -> Result<(), String> {
    let parts: Vec<&str> = key.split('.').collect();
    if parts.iter().any(|part| part.trim().is_empty()) {
        return Err(format!("malformed setting key: {key:?}"));
    }
    let mut current = value;
    for part in &parts[..parts.len() - 1] {
        if !current.is_object() {
            return Err(format!("setting {key:?} crosses a non-object value"));
        }
        current = current
            .as_object_mut()
            .ok_or_else(|| "settings root is not an object".to_string())?
            .entry(part.to_string())
            .or_insert_with(|| json!({}));
    }
    let last = parts[parts.len() - 1];
    current
        .as_object_mut()
        .ok_or_else(|| format!("setting {key:?} crosses a non-object value"))?
        .insert(last.to_string(), new_value);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_vault(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mindvault-mcp-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(vault: &Path, relative: &str, contents: &str) {
        let path = vault.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    fn set_capabilities(vault: &Path, enabled: bool, allow_write: bool) {
        write(
            vault,
            ".mindvault/state.json",
            &json!({ "mcp": { "enabled": enabled, "allow_write": allow_write } }).to_string(),
        );
    }

    fn seeded(tag: &str, enabled: bool, allow_write: bool) -> (PathBuf, McpServer) {
        let vault = temp_vault(tag);
        write(
            &vault,
            "Projects/Plan.md",
            "---\naliases: [Roadmap]\ntags: [project/alpha]\n---\n# Plan\n\nShip the MCP server. #project\n\n- [ ] Write docs 📅 2026-12-25 #project\n- [x] Design protocol ✅ 2026-12-20\n",
        );
        write(
            &vault,
            "Notes/Ideas.md",
            "# Ideas\n\nSee [[Plan]] and [[Roadmap]] for details.\n\n- [ ] Water plants\n",
        );
        write(
            &vault,
            "Daily/2026-12-21.md",
            "# 2026-12-21\n\nDear diary.\n",
        );
        set_capabilities(&vault, enabled, allow_write);
        let server = McpServer::new(&vault).unwrap();
        (vault, server)
    }

    fn call(server: &mut McpServer, name: &str, arguments: Value) -> Value {
        let response = server
            .handle(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments },
            }))
            .unwrap();
        response["result"].clone()
    }

    fn structured(server: &mut McpServer, name: &str, arguments: Value) -> Value {
        let result = call(server, name, arguments);
        assert_eq!(result["isError"], false, "{name}: {result}");
        result["structuredContent"].clone()
    }

    fn tool_names(server: &mut McpServer) -> Vec<String> {
        let response = server
            .handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
            .unwrap();
        response["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn initialize_negotiates_and_notifications_are_silent() {
        let (vault, mut server) = seeded("init", true, false);
        let response = server
            .handle(&json!({
                "jsonrpc": "2.0",
                "id": 0,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "0" },
                },
            }))
            .unwrap();
        assert_eq!(response["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(response["result"]["serverInfo"]["name"], "mindvault");
        assert!(response["result"]["capabilities"]["tools"].is_object());

        let unknown_version = server
            .handle(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "1999-01-01" },
            }))
            .unwrap();
        assert_eq!(
            unknown_version["result"]["protocolVersion"],
            PROTOCOL_VERSION
        );

        assert!(
            server
                .handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
                .is_none()
        );
        let ping = server
            .handle(&json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }))
            .unwrap();
        assert_eq!(ping["result"], json!({}));
        let resources = server
            .handle(&json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" }))
            .unwrap();
        assert!(
            resources["result"]["resources"]
                .as_array()
                .is_some_and(|list| !list.is_empty()),
            "{resources}"
        );
        let missing = server
            .handle(&json!({ "jsonrpc": "2.0", "id": 5, "method": "bogus/method" }))
            .unwrap();
        assert_eq!(missing["error"]["code"], -32601);
        let garbage = server.handle_line("not json").unwrap();
        assert!(garbage.contains("-32700"), "{garbage}");
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn disabled_by_default_and_revocation_is_immediate() {
        // No state file at all: the default is off.
        let vault = temp_vault("disabled");
        write(&vault, "A.md", "# A\n");
        let mut server = McpServer::new(&vault).unwrap();
        assert!(!server.settings().enabled);
        assert!(tool_names(&mut server).is_empty());
        let result = call(&mut server, "search_notes", json!({ "query": "A" }));
        assert_eq!(result["isError"], true);
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("disabled")
        );

        // Enabling in settings (the state file) is picked up live…
        set_capabilities(&vault, true, false);
        assert_eq!(
            tool_names(&mut server).len(),
            TOOLS.iter().filter(|t| t.tier == Tier::Read).count()
        );
        // …and so is turning it back off.
        set_capabilities(&vault, false, true);
        assert!(tool_names(&mut server).is_empty());
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn read_only_hides_and_refuses_write_tools() {
        let (vault, mut server) = seeded("readonly", true, false);
        let names = tool_names(&mut server);
        for spec in TOOLS {
            assert_eq!(
                names.iter().any(|name| name == spec.name),
                spec.tier == Tier::Read,
                "{} in {names:?}",
                spec.name
            );
        }
        let result = call(
            &mut server,
            "create_note",
            json!({ "path": "Nope.md", "content": "x" }),
        );
        assert_eq!(result["isError"], true);
        assert!(!vault.join("Nope.md").exists());

        set_capabilities(&vault, true, true);
        assert_eq!(
            tool_names(&mut server).len(),
            TOOLS
                .iter()
                .filter(|t| matches!(t.tier, Tier::Read | Tier::Write))
                .count()
        );
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn search_read_backlinks_and_tags() {
        let (vault, mut server) = seeded("read", true, false);
        let found = structured(
            &mut server,
            "search_notes",
            json!({ "query": "MCP server" }),
        );
        assert_eq!(found["total"], 1);
        assert_eq!(found["results"][0]["path"], "Projects/Plan.md");
        assert!(
            found["results"][0]["snippet"]
                .as_str()
                .unwrap()
                .contains("MCP server")
        );

        // Bare title and alias both resolve; frontmatter is preserved.
        for name in ["Plan", "Roadmap", "Projects/Plan.md", "Projects/Plan"] {
            let note = structured(&mut server, "read_note", json!({ "path": name }));
            assert_eq!(note["path"], "Projects/Plan.md", "{name}");
            assert!(note["content"].as_str().unwrap().starts_with("---\n"));
            assert_eq!(note["aliases"][0], "Roadmap");
        }

        let links = structured(&mut server, "backlinks", json!({ "path": "Plan" }));
        assert_eq!(links["count"], 1);
        assert_eq!(links["backlinks"][0]["path"], "Notes/Ideas.md");

        let all_tags = structured(&mut server, "tags", json!({}));
        let tag_names: Vec<&str> = all_tags["tags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tag| tag["tag"].as_str().unwrap())
            .collect();
        assert!(tag_names.contains(&"project"), "{tag_names:?}");
        assert!(tag_names.contains(&"project/alpha"), "{tag_names:?}");

        // The parent tag matches notes carrying only the child.
        let tagged = structured(&mut server, "tags", json!({ "tag": "#project" }));
        assert_eq!(tagged["count"], 1);
        assert_eq!(tagged["notes"][0]["path"], "Projects/Plan.md");
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn create_append_replace_round_trip() {
        let (vault, mut server) = seeded("write", true, true);
        let created = structured(
            &mut server,
            "create_note",
            json!({ "path": "Projects/New idea", "content": "# New idea\n" }),
        );
        assert_eq!(created["path"], "Projects/New idea.md");
        assert_eq!(
            std::fs::read_to_string(vault.join("Projects/New idea.md")).unwrap(),
            "# New idea\n"
        );
        // Creating again refuses instead of overwriting.
        let again = call(
            &mut server,
            "create_note",
            json!({ "path": "Projects/New idea.md", "content": "clobber" }),
        );
        assert_eq!(again["isError"], true);

        structured(
            &mut server,
            "update_note",
            json!({ "path": "New idea", "mode": "append", "content": "More detail." }),
        );
        assert_eq!(
            std::fs::read_to_string(vault.join("Projects/New idea.md")).unwrap(),
            "# New idea\n\nMore detail.\n"
        );
        structured(
            &mut server,
            "update_note",
            json!({ "path": "Projects/New idea.md", "mode": "replace", "content": "# Replaced\n" }),
        );
        assert_eq!(
            std::fs::read_to_string(vault.join("Projects/New idea.md")).unwrap(),
            "# Replaced\n"
        );
        // The index sees writes immediately.
        let found = structured(&mut server, "search_notes", json!({ "query": "Replaced" }));
        assert_eq!(found["total"], 1);
        // Bad mode and missing note are tool errors, not crashes.
        assert_eq!(
            call(
                &mut server,
                "update_note",
                json!({ "path": "Plan", "mode": "prepend", "content": "x" }),
            )["isError"],
            true
        );
        assert_eq!(
            call(&mut server, "read_note", json!({ "path": "Missing" }))["isError"],
            true
        );
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn path_traversal_and_escapes_are_refused() {
        let (vault, mut server) = seeded("traversal", true, true);
        for path in [
            "../outside.md",
            "Projects/../../outside.md",
            "/etc/passwd",
            ".mindvault/state.json",
            ".mindvault/evil.md",
            ".git/config.md",
            "node_modules/pkg/readme.md",
            "Projects/Plan.txt",
            "Projects\\Plan.md",
        ] {
            let read = call(&mut server, "read_note", json!({ "path": path }));
            assert_eq!(read["isError"], true, "read {path}: {read}");
            let create = call(
                &mut server,
                "create_note",
                json!({ "path": path, "content": "x" }),
            );
            assert_eq!(create["isError"], true, "create {path}: {create}");
        }
        // A symlink inside the vault pointing out is refused for both
        // reading and writing through a symlinked folder.
        #[cfg(unix)]
        {
            let outside = temp_vault("outside");
            write(&outside, "Secret.md", "# Secret\n");
            std::os::unix::fs::symlink(outside.join("Secret.md"), vault.join("Link.md")).unwrap();
            std::os::unix::fs::symlink(&outside, vault.join("Linked")).unwrap();
            // The index refresh must not choke on the new links.
            let read = call(&mut server, "read_note", json!({ "path": "Link.md" }));
            assert_eq!(read["isError"], true, "{read}");
            let create = call(
                &mut server,
                "create_note",
                json!({ "path": "Linked/New.md", "content": "x" }),
            );
            assert_eq!(create["isError"], true, "{create}");
            assert!(!outside.join("New.md").exists());
            std::fs::remove_dir_all(&outside).ok();
        }
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn daily_note_existing_created_and_read_only() {
        let (vault, mut server) = seeded("daily", true, true);
        let existing = structured(&mut server, "daily_note", json!({ "date": "2026-12-21" }));
        assert_eq!(existing["path"], "Daily/2026-12-21.md");
        assert_eq!(existing["created"], false);
        assert!(existing["content"].as_str().unwrap().contains("Dear diary"));

        // Daily/ exists in the seed, so new days land there too.
        let created = structured(&mut server, "daily_note", json!({ "date": "2026-12-22" }));
        assert_eq!(created["path"], "Daily/2026-12-22.md");
        assert_eq!(created["created"], true);
        assert!(vault.join("Daily/2026-12-22.md").is_file());

        // Read-only: reports the missing note instead of creating it.
        set_capabilities(&vault, true, false);
        let missing = structured(&mut server, "daily_note", json!({ "date": "2026-12-23" }));
        assert_eq!(missing["exists"], false);
        assert_eq!(missing["created"], false);
        assert!(!vault.join("Daily/2026-12-23.md").exists());

        assert_eq!(
            call(&mut server, "daily_note", json!({ "date": "21-12-2026" }))["isError"],
            true
        );
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn list_tasks_filters_and_sorts() {
        let (vault, mut server) = seeded("tasks", true, false);
        let open = structured(&mut server, "list_tasks", json!({}));
        assert_eq!(open["total"], 2, "{open}");
        // Dated first, undated last.
        assert_eq!(open["tasks"][0]["description"], "Write docs");
        assert_eq!(open["tasks"][0]["due"], "2026-12-25");
        assert_eq!(open["tasks"][0]["path"], "Projects/Plan.md");
        // File line, frontmatter included: the task is on line 9.
        assert_eq!(open["tasks"][0]["line"], 9);
        assert_eq!(open["tasks"][1]["description"], "Water plants");

        let done = structured(&mut server, "list_tasks", json!({ "status": "done" }));
        assert_eq!(done["total"], 1);
        assert_eq!(done["tasks"][0]["description"], "Design protocol");

        let tagged = structured(
            &mut server,
            "list_tasks",
            json!({ "status": "all", "tag": "project" }),
        );
        assert_eq!(tagged["total"], 1);
        let due = structured(
            &mut server,
            "list_tasks",
            json!({ "due_before": "2026-12-26" }),
        );
        assert_eq!(due["total"], 1);
        let scoped = structured(
            &mut server,
            "list_tasks",
            json!({ "path": "Notes/Ideas.md" }),
        );
        assert_eq!(scoped["total"], 1);
        assert_eq!(
            call(&mut server, "list_tasks", json!({ "status": "doing" }))["isError"],
            true
        );
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn external_edits_are_picked_up() {
        let (vault, mut server) = seeded("refresh", true, false);
        write(&vault, "Notes/Fresh.md", "# Fresh\n\nBrand new note.\n");
        let found = structured(&mut server, "search_notes", json!({ "query": "Brand new" }));
        assert_eq!(found["total"], 1);
        std::fs::remove_dir_all(&vault).ok();
    }

    fn set_all_tiers(vault: &Path) {
        write(
            vault,
            ".mindvault/state.json",
            &json!({ "mcp": {
                "enabled": true,
                "allow_write": true,
                "allow_destructive": true,
                "allow_admin": true,
            } })
            .to_string(),
        );
    }

    #[test]
    fn tiers_gate_tools_and_token_is_enforced() {
        let (vault, mut server) = seeded("tiers", true, true);
        // Write on, destructive/admin off: hidden + refused.
        let names = tool_names(&mut server);
        assert!(names.iter().any(|name| name == "create_note"));
        assert!(!names.iter().any(|name| name == "delete_note"));
        assert!(!names.iter().any(|name| name == "settings_set"));
        assert_eq!(
            call(
                &mut server,
                "delete_note",
                json!({ "path": "Daily/2026-12-21.md" })
            )["isError"],
            true
        );
        assert!(vault.join("Daily/2026-12-21.md").exists());

        set_all_tiers(&vault);
        assert_eq!(tool_names(&mut server).len(), TOOLS.len());

        // Token: hash stored, wrong/absent presented token refused.
        let hash = crate::sync::sha256_hex(b"secret-token");
        write(
            &vault,
            ".mindvault/state.json",
            &json!({ "mcp": {
                "enabled": true, "allow_write": true,
                "allow_destructive": true, "allow_admin": true,
                "token_hash": hash,
            } })
            .to_string(),
        );
        server.presented_token = None;
        assert!(tool_names(&mut server).is_empty());
        assert_eq!(call(&mut server, "vault_info", json!({}))["isError"], true);
        server.presented_token = Some("secret-token".to_string());
        assert_eq!(tool_names(&mut server).len(), TOOLS.len());
        assert_eq!(structured(&mut server, "vault_info", json!({}))["notes"], 3);
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn full_control_round_trip() {
        let (vault, mut server) = seeded("full", true, true);
        set_all_tiers(&vault);

        // Properties + tasks.
        structured(
            &mut server,
            "properties_set",
            json!({ "path": "Projects/Plan.md", "key": "status", "value": "active" }),
        );
        let props = structured(
            &mut server,
            "properties_get",
            json!({ "path": "Projects/Plan.md" }),
        );
        assert!(
            props["properties"]
                .as_array()
                .unwrap()
                .iter()
                .any(|prop| prop["key"] == "status" && prop["value"] == "active"),
            "{props}"
        );
        structured(
            &mut server,
            "task_add",
            json!({ "path": "Notes/Ideas.md", "description": "Review MCP log", "due": "2026-12-24" }),
        );
        let tasks = structured(&mut server, "list_tasks", json!({ "status": "open" }));
        assert_eq!(tasks["total"], 3, "{tasks}");

        // Todo board lifecycle.
        structured(
            &mut server,
            "todo_create",
            json!({ "path": "Release.todo" }),
        );
        let added = structured(
            &mut server,
            "todo_add_card",
            json!({ "path": "Release.todo", "title": "Ship it", "column": "Todo", "priority": "high" }),
        );
        let card_id = added["card_id"].as_str().unwrap().to_string();
        structured(
            &mut server,
            "todo_move_card",
            json!({ "path": "Release.todo", "card_id": card_id, "column": "Finished" }),
        );
        let board = structured(&mut server, "todo_read", json!({ "path": "Release.todo" }));
        assert_eq!(board["cards"][0]["column_id"], board["columns"][2]["id"]);
        assert!(board["cards"][0]["completed"].is_string());
        structured(
            &mut server,
            "todo_delete_card",
            json!({ "path": "Release.todo", "card_id": card_id }),
        );

        // Canvas / base / kanban.
        structured(
            &mut server,
            "canvas_create",
            json!({ "path": "Map.canvas" }),
        );
        structured(
            &mut server,
            "canvas_add_node",
            json!({ "path": "Map.canvas", "kind": "text", "text": "Hello" }),
        );
        let canvas = structured(&mut server, "canvas_read", json!({ "path": "Map.canvas" }));
        assert_eq!(canvas["nodes"].as_array().unwrap().len(), 1);
        structured(&mut server, "base_create", json!({ "path": "All.base" }));
        let query = structured(&mut server, "base_query", json!({ "path": "All.base" }));
        assert_eq!(query["total"], 3, "{query}");
        structured(
            &mut server,
            "create_note",
            json!({ "path": "Board.md", "content": "---\nkanban-plugin: board\n---\n## Todo\n\n- [ ] First\n\n## Done\n" }),
        );
        structured(
            &mut server,
            "kanban_move_card",
            json!({ "path": "Board.md", "text": "First", "lane": "Done" }),
        );
        let kanban = structured(&mut server, "kanban_read", json!({ "path": "Board.md" }));
        assert_eq!(kanban["lanes"][1]["cards"][0], "First", "{kanban}");

        // Graph/stats/commands/settings.
        let graph = structured(&mut server, "graph", json!({}));
        assert!(graph["edge_count"].as_u64().unwrap() >= 1, "{graph}");
        let commands = structured(&mut server, "commands_list", json!({ "query": "mcp" }));
        assert!(
            commands["commands"]
                .as_array()
                .unwrap()
                .iter()
                .any(|command| command["id"] == "open-mcp-log"),
            "{commands}"
        );
        structured(
            &mut server,
            "settings_set",
            json!({ "scope": "vault", "key": "explorer_mode", "value": "tree" }),
        );
        let setting = structured(
            &mut server,
            "settings_get",
            json!({ "scope": "vault", "key": "explorer_mode" }),
        );
        assert_eq!(setting["value"], "tree");
        // Capability keys are refused even at admin tier.
        assert_eq!(
            call(
                &mut server,
                "settings_set",
                json!({ "scope": "vault", "key": "mcp.enabled", "value": true })
            )["isError"],
            true
        );

        // Export + rename with link rewrite.
        let exported = structured(
            &mut server,
            "export_note",
            json!({ "path": "Projects/Plan.md", "format": "html" }),
        );
        assert!(vault.join(exported["output"].as_str().unwrap()).exists());
        let renamed = structured(
            &mut server,
            "rename_note",
            json!({ "path": "Projects/Plan.md", "new_path": "Projects/Roadmap 2027.md" }),
        );
        assert!(
            renamed["link_replacements"].as_u64().unwrap() >= 1,
            "{renamed}"
        );
        let ideas = std::fs::read_to_string(vault.join("Notes/Ideas.md")).unwrap();
        assert!(ideas.contains("Roadmap 2027"), "{ideas}");

        // Resources + prompts + log.
        let resource = server
            .handle(&json!({
                "jsonrpc": "2.0", "id": 9, "method": "resources/read",
                "params": { "uri": "mindvault://stats" },
            }))
            .unwrap();
        assert!(
            resource["result"]["contents"][0]["text"]
                .as_str()
                .unwrap()
                .contains("\"notes\""),
            "{resource}"
        );
        let prompt = server
            .handle(&json!({
                "jsonrpc": "2.0", "id": 10, "method": "prompts/get",
                "params": { "name": "daily_review", "arguments": {} },
            }))
            .unwrap();
        assert!(
            prompt["result"]["messages"][0]["content"]["text"]
                .as_str()
                .unwrap()
                .contains("Review today"),
            "{prompt}"
        );
        let log = crate::mcp_log::read_tail(&vault, 100);
        assert!(
            log.iter()
                .any(|entry| entry.tool == "todo_add_card" && !entry.is_error())
        );
        assert!(
            log.iter()
                .any(|entry| entry.tool == "settings_set" && entry.is_error())
        );
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn unknown_tool_and_bad_arguments_are_protocol_errors() {
        let (vault, mut server) = seeded("errors", true, false);
        let unknown = server
            .handle(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "nope", "arguments": {} },
            }))
            .unwrap();
        assert_eq!(unknown["error"]["code"], -32602);
        let bad_args = server
            .handle(&json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "read_note", "arguments": "x" },
            }))
            .unwrap();
        assert_eq!(bad_args["error"]["code"], -32602);
        // Tool-level failure is an isError result, not a protocol error.
        let missing = call(&mut server, "read_note", json!({ "path": "Nope.md" }));
        assert_eq!(missing["isError"], true);
        std::fs::remove_dir_all(&vault).ok();
    }
    #[test]
    fn ui_tools_are_admin_tier_and_registered_once() {
        // Registry: exactly the four ui_* tools, all admin, no
        // duplicate names anywhere, count matches the docs.
        let mut names: Vec<&str> = TOOLS.iter().map(|spec| spec.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), TOOLS.len(), "duplicate tool names");
        assert_eq!(TOOLS.len(), 59);
        for name in ["ui_open", "ui_theme", "ui_state", "ui_screenshot"] {
            let spec = tool_spec(name).unwrap_or_else(|| panic!("{name} registered"));
            assert_eq!(spec.tier, Tier::Admin, "{name} must be admin tier");
            // Every declared argument has a schema.
            for arg in spec.args {
                let schema = arg_schema(arg.trim_end_matches('!'));
                assert!(schema.is_object(), "{name} arg {arg} schema");
            }
        }
        // Hidden below admin, listed at admin.
        let (vault, mut server) = seeded("ui-tier", true, true);
        let names = tool_names(&mut server);
        for name in ["ui_open", "ui_theme", "ui_state", "ui_screenshot"] {
            assert!(!names.iter().any(|listed| listed == name), "{name} hidden");
            assert_eq!(
                call(&mut server, name, json!({}))["isError"],
                true,
                "{name} refused below admin"
            );
        }
        set_all_tiers(&vault);
        let names = tool_names(&mut server);
        for name in ["ui_open", "ui_theme", "ui_state", "ui_screenshot"] {
            assert!(names.iter().any(|listed| listed == name), "{name} listed");
        }
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn ui_open_target_and_cross_field_validation() {
        // Canonical + alias + spelling tolerance.
        assert_eq!(
            normalize_ui_target(" Graph ").unwrap(),
            ("graph".to_string(), None)
        );
        assert_eq!(normalize_ui_target("stats").unwrap().0, "statistics");
        assert_eq!(
            normalize_ui_target("command_palette").unwrap().0,
            "command-palette"
        );
        assert_eq!(
            normalize_ui_target("settings/appearance").unwrap(),
            ("settings".to_string(), Some("appearance".to_string()))
        );
        assert!(normalize_ui_target("settings/").is_err());
        let err = normalize_ui_target("nope").unwrap_err();
        assert!(err.contains("graph") && err.contains("settings"), "{err}");
        // Every canonical target validates with its required args.
        for target in UI_OPEN_TARGETS {
            let (path, tab) = if UI_FILE_TARGETS.contains(target) {
                (Some("Plan.md"), None)
            } else if *target == "settings" {
                (None, Some("general"))
            } else {
                (None, None)
            };
            assert!(validate_ui_open(target, path, tab).is_ok(), "{target}");
        }
        // File targets need path; others refuse it; tab is
        // settings-only and must be a real tab id.
        assert!(validate_ui_open("note", None, None).is_err());
        assert!(validate_ui_open("todo", Some("  "), None).is_err());
        assert!(validate_ui_open("graph", Some("Plan.md"), None).is_err());
        assert!(validate_ui_open("graph", None, Some("general")).is_err());
        assert!(validate_ui_open("settings", None, Some("nope")).is_err());
        assert_eq!(
            validate_ui_open("settings", None, Some("Files-Links"))
                .unwrap()
                .2,
            Some("files-links".to_string())
        );
    }

    #[test]
    fn ui_theme_validation_resolves_exact_names() {
        // Exact name, case-insensitive.
        assert_eq!(
            validate_ui_theme(Some("coral dark"), None).unwrap(),
            (Some("Coral Dark".to_string()), None)
        );
        // Family + appearance picks the non-glass variant.
        assert_eq!(
            validate_ui_theme(Some("Coral"), Some("light")).unwrap(),
            (Some("Coral Light".to_string()), Some("light".to_string()))
        );
        // Exact theme + conflicting appearance -> counterpart,
        // keeping glass.
        assert_eq!(
            validate_ui_theme(Some("MindVault Default Dark Glass"), Some("light"))
                .unwrap()
                .0,
            Some("MindVault Default Light Glass".to_string())
        );
        // Appearance alone forwards unresolved (GUI's family).
        assert_eq!(
            validate_ui_theme(None, Some("Dark")).unwrap(),
            (None, Some("dark".to_string()))
        );
        // Family without appearance, unknown theme, bad
        // appearance, and empty call all fail with guidance.
        assert!(validate_ui_theme(Some("Coral"), None).is_err());
        assert!(validate_ui_theme(Some("Nope Dark"), None).is_err());
        assert!(validate_ui_theme(None, Some("sepia")).is_err());
        assert!(validate_ui_theme(None, None).is_err());
        assert!(validate_ui_theme(Some("  "), Some("")).is_err());
    }

    #[test]
    fn ui_screenshot_path_validation() {
        let vault = temp_vault("ui-shot");
        assert_eq!(
            validate_screenshot_path("shots/home.png", &vault).unwrap_err(),
            format!(
                "ui_screenshot parent folder does not exist: {}",
                vault.join("shots").display()
            )
        );
        std::fs::create_dir_all(vault.join("shots")).unwrap();
        assert_eq!(
            validate_screenshot_path("shots/home.png", &vault).unwrap(),
            vault.join("shots/home.png")
        );
        let absolute = vault.join("abs.PNG");
        assert_eq!(
            validate_screenshot_path(absolute.to_str().unwrap(), &vault).unwrap(),
            absolute
        );
        assert!(validate_screenshot_path("shots/home.jpg", &vault).is_err());
        assert!(validate_screenshot_path("../escape.png", &vault).is_err());
        assert!(validate_screenshot_path("", &vault).is_err());
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn ui_dispatch_validation_fails_before_gui_contact() {
        // Bad arguments are tool errors regardless of whether a
        // GUI happens to be running on this machine: validation
        // precedes forwarding. (Valid ui_open/ui_theme calls are
        // not dispatched here — they would drive a real GUI.)
        let (vault, mut server) = seeded("ui-dispatch", true, true);
        set_all_tiers(&vault);
        for (name, args) in [
            ("ui_open", json!({ "target": "nope" })),
            ("ui_open", json!({ "target": "note" })),
            ("ui_open", json!({ "target": "note", "path": "Missing.md" })),
            (
                "ui_open",
                json!({ "target": "todo", "path": "Missing.todo" }),
            ),
            ("ui_open", json!({ "target": "settings", "tab": "nope" })),
            (
                "ui_open",
                json!({ "target": "graph", "path": "Projects/Plan.md" }),
            ),
            ("ui_theme", json!({})),
            ("ui_theme", json!({ "theme": "Nope Dark" })),
            ("ui_theme", json!({ "appearance": "sepia" })),
            ("ui_screenshot", json!({ "path": "shot.jpg" })),
            ("ui_screenshot", json!({ "path": "../shot.png" })),
        ] {
            let result = call(&mut server, name, args.clone());
            assert_eq!(result["isError"], true, "{name} {args}: {result}");
        }
        // ui_state never errors: no GUI (or an answering one)
        // both report structurally.
        let state = structured(&mut server, "ui_state", json!({}));
        assert!(state["gui_running"].is_boolean(), "{state}");
        if state["gui_running"] == false {
            assert_eq!(state["state"], Value::Null);
            assert!(state["note"].as_str().is_some_and(|note| !note.is_empty()));
        }
        std::fs::remove_dir_all(&vault).ok();
    }
}
