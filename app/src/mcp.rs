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
//! Capability model (per vault, off by default): the toggles live in
//! Settings → General and persist in `<vault>/.mindvault/state.json`
//! under `mcp` (see `vault_config::McpSettings`).
//!
//! * `enabled: false` (the default) — the binary refuses to start, and
//!   a server already running stops listing or answering tools as soon
//!   as the toggle goes off: settings are re-read on every request, so
//!   revoking access in the app takes effect without restarting the
//!   client.
//! * `enabled: true, allow_write: false` — read-only tools only
//!   (`search_notes`, `read_note`, `backlinks`, `tags`, `daily_note`,
//!   `list_tasks`); write tools are not even listed.
//! * `allow_write: true` — additionally `create_note` and
//!   `update_note`, and `daily_note` may create today's note.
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
use std::io::{BufRead, Write};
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

const READ_TOOLS: [&str; 6] = [
    "search_notes",
    "read_note",
    "backlinks",
    "tags",
    "daily_note",
    "list_tasks",
];
const WRITE_TOOLS: [&str; 2] = ["create_note", "update_note"];

/// One MCP server bound to one vault. Constructing it does not check
/// the capability toggles (so tests can drive a disabled server);
/// [`run_cli`] refuses to serve a disabled vault, and `tools/list` /
/// `tools/call` re-check on every request.
pub struct McpServer {
    /// Canonical vault root; every resolved path is checked against it.
    vault: PathBuf,
    index: VaultIndex,
    fingerprint: u64,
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
            // Notifications (initialized, cancelled, …) take no reply.
            _ if id.is_none() => None,
            _ => id.map(|id| rpc_error(id, -32601, &format!("method not found: {method}"))),
        }
    }

    fn initialize(&self, params: &Value) -> Value {
        let asked = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&asked) {
            asked
        } else {
            PROTOCOL_VERSION
        };
        let settings = self.settings();
        let access = if settings.can_write() {
            "read and write"
        } else {
            "read-only"
        };
        json!({
            "protocolVersion": version,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": {
                "name": "mindvault",
                "title": "MindVault",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "instructions": format!(
                "MindVault vault at {} ({access} access; the user controls this in \
                 MindVault Settings → General → MCP server). Note paths are \
                 vault-relative like \"Projects/Plan.md\"; a bare title or alias \
                 also resolves. Start with search_notes or tags to explore, \
                 read_note for full content, backlinks for what links to a note, \
                 and list_tasks for checkbox tasks across the vault.",
                self.vault.display()
            ),
        })
    }

    /// The tools this vault's capabilities currently allow. A disabled
    /// vault lists none; write tools appear only with write access.
    fn tool_list(&self) -> Vec<Value> {
        let settings = self.settings();
        if !settings.enabled {
            return Vec::new();
        }
        tool_definitions()
            .into_iter()
            .filter(|tool| {
                settings.can_write()
                    || tool
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| READ_TOOLS.contains(&name))
            })
            .collect()
    }

    fn call_tool(&mut self, id: Value, params: &Value) -> Value {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return rpc_error(id, -32602, "invalid params: tools/call needs a tool name");
        };
        let name = name.to_string();
        if !READ_TOOLS.contains(&name.as_str()) && !WRITE_TOOLS.contains(&name.as_str()) {
            return rpc_error(id, -32602, &format!("unknown tool: {name}"));
        }
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return rpc_error(id, -32602, "invalid params: arguments must be an object");
        }
        // Capability gate, re-read per call so toggling the setting in
        // the app revokes (or grants) access for a running server.
        let settings = self.settings();
        if !settings.enabled {
            return rpc_result(
                id,
                tool_error(
                    "the MCP server is disabled for this vault; enable it in \
                     MindVault Settings → General → MCP server",
                ),
            );
        }
        if WRITE_TOOLS.contains(&name.as_str()) && !settings.can_write() {
            return rpc_result(
                id,
                tool_error(
                    "write access is disabled for this vault; enable \
                     \"Allow MCP clients to write\" in MindVault Settings → \
                     General → MCP server",
                ),
            );
        }
        self.refresh_if_changed();
        let outcome = match name.as_str() {
            "search_notes" => self.search_notes(&arguments),
            "read_note" => self.read_note(&arguments),
            "create_note" => self.create_note(&arguments),
            "update_note" => self.update_note(&arguments),
            "backlinks" => self.backlinks(&arguments),
            "tags" => self.tags(&arguments),
            "daily_note" => self.daily_note(&arguments, settings),
            "list_tasks" => self.list_tasks(&arguments),
            _ => Err(format!("unknown tool: {name}")),
        };
        match outcome {
            Ok(structured) => rpc_result(id, tool_ok(structured)),
            Err(message) => rpc_result(id, tool_error(&message)),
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

    fn search_notes(&self, args: &Value) -> Result<Value, String> {
        let query = required_str(args, "query")?;
        if query.trim().is_empty() {
            return Err("query must not be empty".to_string());
        }
        let limit = optional_usize(args, "limit", 20, 100)?;
        let needle = query.trim().to_lowercase();
        let paths = self.index.search(query);
        let total = paths.len();
        let results: Vec<Value> = paths
            .into_iter()
            .take(limit)
            .map(|path| {
                let entry = self.index.get(&path);
                json!({
                    "path": self.relative(&path),
                    "title": entry.map(|e| e.title.clone()).unwrap_or_default(),
                    "snippet": entry.map(|e| snippet(e, &needle)).unwrap_or_default(),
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
            "headings": entry.headings.iter()
                .map(|(level, text)| json!({ "level": level, "text": text }))
                .collect::<Vec<_>>(),
        }))
    }

    fn create_note(&mut self, args: &Value) -> Result<Value, String> {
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

    fn daily_note(&mut self, args: &Value, settings: McpSettings) -> Result<Value, String> {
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

fn tool_definitions() -> Vec<Value> {
    let path_arg = |description: &str| {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": description },
            },
            "required": ["path"],
            "additionalProperties": false,
        })
    };
    let annotations = |read_only: bool, destructive: bool, idempotent: bool| {
        json!({
            "readOnlyHint": read_only,
            "destructiveHint": destructive,
            "idempotentHint": idempotent,
            "openWorldHint": false,
        })
    };
    vec![
        json!({
            "name": "search_notes",
            "title": "Search notes",
            "description": "Full-text search over every markdown note in the vault \
                (title, aliases, tags, headings, frontmatter and body; title \
                matches rank first). Returns vault-relative paths with a snippet.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Text to search for (case-insensitive substring)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 },
                },
                "required": ["query"],
                "additionalProperties": false,
            },
            "annotations": annotations(true, false, true),
        }),
        json!({
            "name": "read_note",
            "title": "Read note",
            "description": "Read a note's full markdown (frontmatter included) plus \
                its tags, aliases and headings. Path is vault-relative \
                (\"Projects/Plan.md\"); a bare title or alias also resolves if unique.",
            "inputSchema": path_arg("Vault-relative note path, or a unique note title/alias."),
            "annotations": annotations(true, false, true),
        }),
        json!({
            "name": "create_note",
            "title": "Create note",
            "description": "Create a new markdown note (parent folders are created). \
                Fails if the note already exists — use update_note to change one. \
                Requires write access, enabled by the user in MindVault settings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Vault-relative path for the new note, e.g. \"Projects/New idea.md\" (\".md\" may be omitted)." },
                    "content": { "type": "string", "description": "Markdown content. Defaults to a heading with the note's title." },
                },
                "required": ["path"],
                "additionalProperties": false,
            },
            "annotations": annotations(false, false, false),
        }),
        json!({
            "name": "update_note",
            "title": "Update note",
            "description": "Append markdown to an existing note, or replace its whole \
                content (frontmatter included — read it first if it has properties \
                worth keeping). Requires write access, enabled by the user in \
                MindVault settings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Vault-relative note path, or a unique note title/alias." },
                    "mode": { "type": "string", "enum": ["append", "replace"] },
                    "content": { "type": "string", "description": "Markdown to append (a blank line is inserted before it) or the full replacement content." },
                },
                "required": ["path", "mode", "content"],
                "additionalProperties": false,
            },
            "annotations": annotations(false, true, false),
        }),
        json!({
            "name": "backlinks",
            "title": "Backlinks",
            "description": "Notes that link to the given note via [[wikilinks]] or \
                markdown links (title, alias and path targets all count).",
            "inputSchema": path_arg("Vault-relative note path, or a unique note title/alias."),
            "annotations": annotations(true, false, true),
        }),
        json!({
            "name": "tags",
            "title": "Tags",
            "description": "Without arguments: every tag in the vault with its note \
                count (nested tags like project/alpha also count for project). \
                With a tag: the notes carrying that tag or a nested child of it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tag": { "type": "string", "description": "Tag to list notes for, with or without the leading #." },
                },
                "additionalProperties": false,
            },
            "annotations": annotations(true, false, true),
        }),
        json!({
            "name": "daily_note",
            "title": "Daily note",
            "description": "The daily note for a date (default today), following the \
                vault's daily-note folder/format/template settings. Returns its \
                content; creates it from the configured template when missing and \
                write access is enabled (set create=false to only look).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "date": { "type": "string", "description": "Date as YYYY-MM-DD. Defaults to today." },
                    "create": { "type": "boolean", "default": true, "description": "Create the note if it does not exist (needs write access)." },
                },
                "additionalProperties": false,
            },
            "annotations": annotations(false, false, true),
        }),
        json!({
            "name": "list_tasks",
            "title": "List tasks",
            "description": "Checkbox tasks (- [ ] …) across the vault, with status, \
                due/scheduled/start dates, priority and tags, sorted by due date \
                (undated last). Defaults to open tasks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string", "enum": ["open", "done", "cancelled", "all"], "default": "open" },
                    "path": { "type": "string", "description": "Only tasks in this note (vault-relative path or unique title)." },
                    "tag": { "type": "string", "description": "Only tasks carrying this tag (or a nested child)." },
                    "due_before": { "type": "string", "description": "Only tasks due before this YYYY-MM-DD date (undated tasks excluded)." },
                    "due_after": { "type": "string", "description": "Only tasks due after this YYYY-MM-DD date (undated tasks excluded)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 100 },
                },
                "additionalProperties": false,
            },
            "annotations": annotations(true, false, true),
        }),
    ]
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

/// A one-line excerpt around the first match, or the note's first
/// prose line when the match was in the title/tags/headings.
fn snippet(entry: &IndexedNote, needle_lower: &str) -> String {
    let sources = std::iter::once(entry.body.as_str()).chain(entry.frontmatter.as_deref());
    for source in sources {
        for line in source.lines() {
            if crate::vault_index::contains_lower(line, needle_lower) {
                return excerpt(line.trim(), needle_lower);
            }
        }
    }
    entry
        .body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| excerpt(line, needle_lower))
        .unwrap_or_default()
}

fn excerpt(line: &str, needle_lower: &str) -> String {
    const MAX_CHARS: usize = 200;
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= MAX_CHARS {
        return line.to_string();
    }
    // Centre the window on the match (char-wise, so lowercasing a
    // character into several cannot skew byte offsets).
    let lower: Vec<char> = line.to_lowercase().chars().collect();
    let needle: Vec<char> = needle_lower.chars().collect();
    let at = if needle.is_empty() {
        0
    } else {
        lower
            .windows(needle.len())
            .position(|window| window == needle.as_slice())
            .unwrap_or(0)
    };
    let start = at
        .saturating_sub(MAX_CHARS / 3)
        .min(chars.len() - MAX_CHARS);
    let window: String = chars[start..start + MAX_CHARS].iter().collect();
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        window.trim(),
        if start + MAX_CHARS < chars.len() {
            "…"
        } else {
            ""
        }
    )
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
such as Claude Desktop / Claude Code. The server is off by default:
enable it per vault in MindVault Settings → General → MCP server,
where write access is a separate toggle. There is no flag to widen
those capabilities from the command line. See docs/mcp.md.";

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
        if settings.can_write() {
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
        let missing = server
            .handle(&json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" }))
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
        assert_eq!(tool_names(&mut server).len(), READ_TOOLS.len());
        // …and so is turning it back off.
        set_capabilities(&vault, false, true);
        assert!(tool_names(&mut server).is_empty());
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn read_only_hides_and_refuses_write_tools() {
        let (vault, mut server) = seeded("readonly", true, false);
        let names = tool_names(&mut server);
        for read in READ_TOOLS {
            assert!(names.iter().any(|name| name == read), "{names:?}");
        }
        for write_tool in WRITE_TOOLS {
            assert!(!names.iter().any(|name| name == write_tool), "{names:?}");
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
            READ_TOOLS.len() + WRITE_TOOLS.len()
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
}
