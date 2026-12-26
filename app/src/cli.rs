//! The headless `mindvault` command-line interface.
//!
//! The binary (`src/bin/mindvault.rs`) is a thin shell over [`run`]: it
//! never initialises GPUI itself. Every command except `open` (and
//! bare `mindvault`, which means `open`) works over SSH, in scripts,
//! and from other agents; `open` spawns the sibling GUI binary
//! detached, or forwards to the already-running instance (see
//! [`crate::single_instance`]).
//! All vault work reuses the app's own modules — [`crate::vault_index`]
//! for search/list/tags/backlinks, [`crate::periodic`] +
//! [`crate::templates`] for the daily note, [`crate::quick_capture`]'s
//! heading-aware insertion for capture, [`crate::frontmatter`] for
//! splitting/joining properties, and [`crate::save::atomic_write`]
//! for every write.
//!
//! Conventions (also in `--help`):
//!
//! * Paths printed for notes inside the vault are vault-relative.
//! * Exit codes: `0` success, `1` runtime error (vault/note missing,
//!   note already exists, search found nothing), `2` usage error.
//! * `--json` (search/list/tags/backlinks/stats and the writing
//!   commands) prints one JSON value on stdout; diagnostics always go
//!   to stderr, so stdout stays pipeable.
//! * Vault resolution: `--vault`, then `$MINDVAULT_VAULT`, then the
//!   current directory when it contains `.mindvault/`, then the last
//!   vault the app opened (`~/.config/mindvault/state.json`), then
//!   the current directory.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use chrono::{NaiveDate, NaiveDateTime};

use crate::frontmatter;
use crate::periodic::{self, Period};
use crate::quick_capture::{self, CapturePosition};
use crate::save;
use crate::templates;
use crate::todo_format::{self, TodoBoard, TodoCard};
use crate::todo_v2;
use crate::vault_config::{self, VaultState};
use crate::vault_index::{IndexedNote, VaultIndex};

/// Exit code: the command did what was asked.
pub const EXIT_OK: i32 = 0;
/// Exit code: runtime failure (missing vault/note, already exists,
/// search with no matches).
pub const EXIT_ERROR: i32 = 1;
/// Exit code: the command line itself was wrong.
pub const EXIT_USAGE: i32 = 2;

/// What `mindvault open` asks the GUI to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchRequest {
    /// Vault to open/switch to; `None` leaves the running app's
    /// vault (or its last-vault restore) alone.
    pub vault: Option<PathBuf>,
    /// Vault-relative note path to open, when one was named.
    pub file: Option<String>,
}

impl LaunchRequest {
    /// The `mindvault://` URI carrying this request, or `None`
    /// for a plain focus-the-app request.
    pub fn uri(&self) -> Option<String> {
        let encode = crate::uri::percent_encode;
        match (&self.vault, &self.file) {
            (Some(vault), Some(file)) => Some(format!(
                "mindvault://open?vault={}&file={}",
                encode(&vault.display().to_string()),
                encode(file)
            )),
            (Some(vault), None) => Some(format!(
                "mindvault://vault?vault={}",
                encode(&vault.display().to_string())
            )),
            (None, Some(file)) => Some(format!("mindvault://open?file={}", encode(file))),
            (None, None) => None,
        }
    }
}

/// How an `open` request reached the GUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// A new GUI process was spawned detached.
    Spawned,
    /// The already-running instance accepted the request.
    Forwarded,
}

/// Injected GUI launcher for tests; the real one forwards to a
/// running instance or spawns the sibling `markdown-editor`.
pub type Launcher =
    std::sync::Arc<dyn Fn(&LaunchRequest) -> Result<LaunchOutcome, String> + Send + Sync>;

/// Everything the CLI needs from its environment, injected so tests
/// can run against a temp vault/home/clock without touching globals.
pub struct Context {
    /// Working directory: relative `--vault`/`--output` paths and the
    /// default-vault rule are resolved against it.
    pub cwd: PathBuf,
    /// Home directory for the global state file (last vault).
    pub home: Option<PathBuf>,
    /// `$MINDVAULT_VAULT`, when set.
    pub env_vault: Option<PathBuf>,
    /// "Now" for the daily note and capture.
    pub now: NaiveDateTime,
    /// Pre-read stdin for tests; `None` reads the real stdin on demand.
    pub stdin: Option<String>,
    /// GUI launcher override for tests; `None` uses the real one.
    pub launcher: Option<Launcher>,
    /// GUI binary override; `None` finds the sibling
    /// `markdown-editor` next to this executable, then `PATH`.
    pub gui_exe: Option<PathBuf>,
}

impl Context {
    fn from_env() -> Self {
        Self {
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            home: crate::platform::home_dir(),
            env_vault: std::env::var_os("MINDVAULT_VAULT")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from),
            now: chrono::Local::now().naive_local(),
            stdin: None,
            launcher: None,
            gui_exe: None,
        }
    }

    fn read_stdin(&self) -> Result<String, CliError> {
        if let Some(text) = &self.stdin {
            return Ok(text.clone());
        }
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|error| fail(format!("could not read stdin: {error}")))?;
        Ok(text)
    }
}

/// Run the CLI over `args` (without the program name) on the real
/// stdout/stderr. Returns the process exit code.
pub fn run(args: Vec<String>) -> i32 {
    let context = Context::from_env();
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    run_with(&args, &context, &mut stdout, &mut stderr)
}

/// [`run`] with injected environment and streams (the testable core).
pub fn run_with(
    args: &[String],
    context: &Context,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    match dispatch(args, context, out, err) {
        Ok(code) => code,
        Err(error) => {
            let _ = writeln!(err, "mindvault: {}", error.message);
            if error.code == EXIT_USAGE {
                let _ = writeln!(err, "Try 'mindvault --help' for usage.");
            }
            error.code
        }
    }
}

struct CliError {
    code: i32,
    message: String,
}

fn fail(message: String) -> CliError {
    CliError {
        code: EXIT_ERROR,
        message,
    }
}

fn usage(message: String) -> CliError {
    CliError {
        code: EXIT_USAGE,
        message,
    }
}

type CliResult<T> = Result<T, CliError>;

// ---- argument parsing -------------------------------------------------------

/// One subcommand's parsed arguments. `--json`/`--vault` are accepted
/// both before and after the subcommand, so they live here too.
#[derive(Default)]
struct Parsed {
    positional: Vec<String>,
    values: BTreeMap<String, String>,
    switches: Vec<String>,
    json: bool,
    vault: Option<PathBuf>,
    help: bool,
}

impl Parsed {
    fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    fn has(&self, name: &str) -> bool {
        self.switches.iter().any(|switch| switch == name)
    }

    /// Positional words joined with spaces, so unquoted multi-word
    /// titles/queries/captures work (`mindvault search release notes`).
    fn joined(&self) -> String {
        self.positional.join(" ")
    }
}

/// Parse `args` for subcommand `command`, which accepts the named
/// `--flag value` options and boolean `--switch` options. A value
/// flag consumes the next token verbatim (even one starting with
/// `--`); `--flag=value` works too; `--` ends flag parsing;
/// a lone dash is a positional (the stdin marker), as is any token
/// whose second character is not a letter, so capture text starting
/// with a dash-space is not parsed as an option.
fn parse_args(
    command: &str,
    args: &[String],
    value_flags: &[&str],
    switch_flags: &[&str],
) -> CliResult<Parsed> {
    let mut parsed = Parsed::default();
    let mut only_positional = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        let looks_like_flag = arg.starts_with("--")
            || (arg.len() > 1
                && arg.starts_with('-')
                && arg[1..].starts_with(|c: char| c.is_ascii_alphabetic()));
        if only_positional || !looks_like_flag {
            parsed.positional.push(arg.clone());
            continue;
        }
        if arg == "--" {
            only_positional = true;
            continue;
        }
        if arg == "-h" || arg == "--help" {
            parsed.help = true;
            continue;
        }
        let Some(long) = arg.strip_prefix("--") else {
            return Err(usage(format!(
                "unknown option '{arg}' for '{command}' (see 'mindvault {command} --help')"
            )));
        };
        let (name, inline_value) = match long.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (long, None),
        };
        let take_value = |index: &mut usize| -> CliResult<String> {
            if let Some(value) = &inline_value {
                return Ok(value.clone());
            }
            let Some(value) = args.get(*index) else {
                return Err(usage(format!("option '--{name}' needs a value")));
            };
            *index += 1;
            Ok(value.clone())
        };
        match name {
            "json" if inline_value.is_none() => parsed.json = true,
            "vault" => {
                parsed.vault = Some(PathBuf::from(take_value(&mut index)?));
            }
            _ if value_flags.contains(&name) => {
                let value = take_value(&mut index)?;
                parsed.values.insert(name.to_string(), value);
            }
            _ if switch_flags.contains(&name) && inline_value.is_none() => {
                parsed.switches.push(name.to_string());
            }
            _ => {
                return Err(usage(format!(
                    "unknown option '--{name}' for '{command}' (see 'mindvault {command} --help')"
                )));
            }
        }
    }
    Ok(parsed)
}

const COMMANDS: &[&str] = &[
    "open",
    "search",
    "create",
    "daily",
    "capture",
    "export",
    "list",
    "tags",
    "backlinks",
    "stats",
    "todo",
    "mobile",
    "publish",
    "uri",
];

fn dispatch(
    args: &[String],
    context: &Context,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> CliResult<i32> {
    // Global options may precede the subcommand.
    let mut global_vault: Option<PathBuf> = None;
    let mut global_json = false;
    let mut index = 0;
    let command = loop {
        let Some(arg) = args.get(index) else {
            // Bare `mindvault` (optionally with --vault/--json)
            // opens the app itself.
            let parsed = Parsed {
                json: global_json,
                vault: global_vault,
                ..Parsed::default()
            };
            return cmd_open(context, &parsed, out);
        };
        index += 1;
        match arg.as_str() {
            "-h" | "--help" => {
                // `mindvault --help search` shows the subcommand help.
                match args.get(index).map(String::as_str) {
                    Some(topic) if COMMANDS.contains(&topic) => {
                        let _ = write!(out, "{}", command_help(topic));
                    }
                    _ => {
                        let _ = write!(out, "{MAIN_HELP}");
                    }
                }
                return Ok(EXIT_OK);
            }
            "-V" | "--version" => {
                let _ = writeln!(out, "mindvault {}", env!("CARGO_PKG_VERSION"));
                return Ok(EXIT_OK);
            }
            "help" => match args.get(index).map(String::as_str) {
                Some(topic) if COMMANDS.contains(&topic) => {
                    let _ = write!(out, "{}", command_help(topic));
                    return Ok(EXIT_OK);
                }
                Some(topic) => {
                    return Err(usage(format!("unknown command '{topic}'")));
                }
                None => {
                    let _ = write!(out, "{MAIN_HELP}");
                    return Ok(EXIT_OK);
                }
            },
            "--json" => global_json = true,
            "--vault" => {
                let Some(value) = args.get(index) else {
                    return Err(usage("option '--vault' needs a value".to_string()));
                };
                global_vault = Some(PathBuf::from(value));
                index += 1;
            }
            _ if arg.starts_with("--vault=") => {
                global_vault = Some(PathBuf::from(&arg["--vault=".len()..]));
            }
            _ if arg.starts_with('-') && arg != "-" => {
                return Err(usage(format!("unknown option '{arg}'")));
            }
            _ => break arg.clone(),
        }
    };
    if !COMMANDS.contains(&command.as_str()) {
        return Err(usage(format!(
            "unknown command '{command}' (commands: {})",
            COMMANDS.join(", ")
        )));
    }
    let rest = &args[index..];
    let (value_flags, switch_flags): (&[&str], &[&str]) = match command.as_str() {
        "search" => (&["limit"], &[]),
        "create" => (&["content", "folder"], &[]),
        "daily" => (&["date"], &[]),
        "capture" => (
            &["heading", "note", "source"],
            &["prepend", "inbox", "list"],
        ),
        "export" => (&["format", "output"], &["force"]),
        "list" => (&["tag"], &[]),
        "todo" => (
            &["output", "from", "assignee", "due", "blocked-by"],
            &["md", "force"],
        ),
        "mobile" => (&["port", "bind", "token"], &[]),
        "publish" => (
            &["output", "folder", "theme", "title", "port"],
            &["force", "only-published", "preview"],
        ),
        "uri" => (&["exec"], &["register"]),
        _ => (&[], &[]),
    };
    let mut parsed = parse_args(&command, rest, value_flags, switch_flags)?;
    if parsed.help {
        let _ = write!(out, "{}", command_help(&command));
        return Ok(EXIT_OK);
    }
    parsed.json = parsed.json || global_json;
    if parsed.vault.is_none() {
        parsed.vault = global_vault;
    }
    // `uri` parses/registers without a vault; `open` resolves its
    // vault optionally (bare open must not invent one from cwd).
    if command == "uri" {
        return cmd_uri(context, &parsed, out);
    }
    if command == "open" {
        return cmd_open(context, &parsed, out);
    }
    // `todo` names its board file by path; no vault required.
    if command == "todo" {
        return cmd_todo(context, &parsed, out, err);
    }
    let vault = resolve_vault(context, parsed.vault.as_deref())?;
    match command.as_str() {
        "search" => cmd_search(&vault, &parsed, out, err),
        "create" => cmd_create(&vault, context, &parsed, out),
        "daily" => cmd_daily(&vault, context, &parsed, out),
        "capture" => cmd_capture(&vault, context, &parsed, out, err),
        "export" => cmd_export(&vault, context, &parsed, out),
        "list" => cmd_list(&vault, &parsed, out),
        "tags" => cmd_tags(&vault, &parsed, out),
        "backlinks" => cmd_backlinks(&vault, &parsed, out, err),
        "stats" => cmd_stats(&vault, &parsed, out),
        "mobile" => cmd_mobile(&vault, &parsed, out, err),
        "publish" => cmd_publish(&vault, context, &parsed, out, err),
        _ => Err(usage(format!("unknown command '{command}'"))),
    }
}

// ---- vault resolution -------------------------------------------------------

/// Resolve which vault to operate on (see module docs for the order).
/// The result is canonicalised when it exists so index paths and
/// vault-relative printing agree.
fn resolve_vault(context: &Context, explicit: Option<&Path>) -> CliResult<PathBuf> {
    let check = |path: PathBuf, source: &str| -> CliResult<PathBuf> {
        let absolute = if path.is_absolute() {
            path
        } else {
            context.cwd.join(path)
        };
        if absolute.is_dir() {
            Ok(std::fs::canonicalize(&absolute).unwrap_or(absolute))
        } else {
            Err(fail(format!(
                "vault not found: {} ({source})",
                absolute.display()
            )))
        }
    };
    if let Some(path) = explicit {
        return check(path.to_path_buf(), "--vault");
    }
    if let Some(path) = &context.env_vault {
        return check(path.clone(), "$MINDVAULT_VAULT");
    }
    if context.cwd.join(vault_config::CONFIG_DIR_NAME).is_dir() {
        return check(context.cwd.clone(), "current directory");
    }
    if let Some(home) = &context.home
        && let Some(last) = last_vault(home)
        && last.is_dir()
    {
        return check(last, "last opened vault");
    }
    check(context.cwd.clone(), "current directory")
}

/// The last vault the app opened, from the global state file.
/// Read-only: unlike `vault_config::load_vault_state`, the CLI never
/// migrates or renames state files as a side effect of a read.
fn last_vault(home: &Path) -> Option<PathBuf> {
    let bytes = vault_config::global_state_candidates(home)
        .iter()
        .find_map(|file| std::fs::read(file).ok())?;
    let state: vault_config::GlobalState = serde_json::from_slice(&bytes).ok()?;
    state.vault_path.map(PathBuf::from)
}

/// The vault's persisted state (periodic-note config, templates
/// folder), read without side effects; defaults when absent/corrupt.
fn load_vault_state(vault: &Path) -> VaultState {
    std::fs::read(vault_config::vault_state_file(vault))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// `path` relative to `vault` with `/` separators, or the full path
/// when it lives outside the vault.
fn relative(vault: &Path, path: &Path) -> String {
    match path.strip_prefix(vault) {
        Ok(rest) if !rest.as_os_str().is_empty() => rest
            .components()
            .filter_map(|component| match component {
                Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
                Component::Prefix(_)
                | Component::RootDir
                | Component::CurDir
                | Component::ParentDir => None,
            })
            .collect::<Vec<_>>()
            .join("/"),
        _ => path.display().to_string(),
    }
}

fn print_json(out: &mut dyn Write, value: &serde_json::Value) {
    // Serialising our own json! values cannot fail; if it somehow
    // did, printing nothing beats printing a half value.
    if let Ok(text) = serde_json::to_string_pretty(value) {
        let _ = writeln!(out, "{text}");
    }
}

// ---- open (launch / focus the GUI) ------------------------------------------

/// The vault `open` should name, when one is actually implied:
/// `--vault`, `$MINDVAULT_VAULT`, a cwd containing `.mindvault/`,
/// or the last vault the app opened. Unlike [`resolve_vault`] this
/// never falls back to a bare cwd — `mindvault` typed in a random
/// directory must focus the app on its own vault, not adopt the
/// directory as one.
fn optional_vault(context: &Context, explicit: Option<&Path>) -> CliResult<Option<PathBuf>> {
    if explicit.is_some() || context.env_vault.is_some() {
        return resolve_vault(context, explicit).map(Some);
    }
    if context.cwd.join(vault_config::CONFIG_DIR_NAME).is_dir() {
        return resolve_vault(context, None).map(Some);
    }
    if let Some(home) = &context.home
        && let Some(last) = last_vault(home)
        && last.is_dir()
    {
        return Ok(Some(std::fs::canonicalize(&last).unwrap_or(last)));
    }
    Ok(None)
}

/// Turn `mindvault open [target]` into a [`LaunchRequest`]: no
/// target focuses/opens the app, a directory is the vault, an
/// existing `.md` file is that note (vault = `--vault`, else the
/// nearest ancestor holding `.mindvault/`, else its folder), and
/// anything else is a note title/path/alias in the resolved vault.
fn resolve_open_request(
    context: &Context,
    explicit: Option<&Path>,
    target: &str,
) -> CliResult<LaunchRequest> {
    let target = target.trim();
    if target.is_empty() {
        return Ok(LaunchRequest {
            vault: optional_vault(context, explicit)?,
            file: None,
        });
    }
    let candidate = if Path::new(target).is_absolute() {
        PathBuf::from(target)
    } else {
        context.cwd.join(target)
    };
    if candidate.is_dir() {
        let dir = std::fs::canonicalize(&candidate).unwrap_or(candidate);
        if let Some(named) = optional_vault(context, explicit)?
            && explicit.is_some()
            && named != dir
        {
            return Err(usage(format!(
                "open target {} is a directory, but --vault names {}",
                dir.display(),
                named.display()
            )));
        }
        return Ok(LaunchRequest {
            vault: Some(dir),
            file: None,
        });
    }
    if candidate.is_file() {
        if !target.to_lowercase().ends_with(".md") && !todo_format::is_todo_name(target) {
            return Err(fail(format!(
                "open target {} is not a markdown note or .todo board",
                candidate.display()
            )));
        }
        let file = std::fs::canonicalize(&candidate).unwrap_or(candidate);
        let vault = match optional_vault(context, explicit)? {
            Some(vault) if file.starts_with(&vault) => vault,
            Some(vault) if explicit.is_some() => {
                return Err(fail(format!(
                    "note {} is outside the vault {}",
                    file.display(),
                    vault.display()
                )));
            }
            _ => file
                .ancestors()
                .skip(1)
                .find(|ancestor| ancestor.join(vault_config::CONFIG_DIR_NAME).is_dir())
                .map(Path::to_path_buf)
                .or_else(|| file.parent().map(Path::to_path_buf))
                .ok_or_else(|| fail(format!("note {} has no parent folder", file.display())))?,
        };
        let vault = std::fs::canonicalize(&vault).unwrap_or(vault);
        return Ok(LaunchRequest {
            file: Some(relative(&vault, &file)),
            vault: Some(vault),
        });
    }
    // A note title/path/alias. Here the cwd fallback is right:
    // `mindvault open Ideas` inside a vault folder means that vault.
    let vault = match optional_vault(context, explicit)? {
        Some(vault) => vault,
        None => resolve_vault(context, None)?,
    };
    // A `.todo` name opens the board, never a note.
    if todo_format::is_todo_name(target) {
        let file = vault.join(target.trim_start_matches('/'));
        if file.is_file() {
            return Ok(LaunchRequest {
                file: Some(relative(&vault, &file)),
                vault: Some(vault),
            });
        }
        return Err(fail(format!(
            "todo board not found: {target} (in vault {})",
            vault.display()
        )));
    }
    let index = VaultIndex::build(&vault);
    match resolve_note(&index, &vault, target) {
        Resolution::One { path, .. } => Ok(LaunchRequest {
            file: Some(relative(&vault, &path)),
            vault: Some(vault),
        }),
        Resolution::Ambiguous(paths) => Err(ambiguous_error(&vault, target, &paths)),
        Resolution::Missing => Err(fail(format!(
            "note not found: {target} (in vault {})",
            vault.display()
        ))),
    }
}

fn cmd_open(context: &Context, parsed: &Parsed, out: &mut dyn Write) -> CliResult<i32> {
    let request = resolve_open_request(context, parsed.vault.as_deref(), &parsed.joined())?;
    let outcome = launch_gui(context, &request).map_err(fail)?;
    let forwarded = outcome == LaunchOutcome::Forwarded;
    if parsed.json {
        print_json(
            out,
            &serde_json::json!({
                "opened": true,
                "forwarded": forwarded,
                "vault": request.vault.as_ref().map(|vault| vault.display().to_string()),
                "file": request.file,
            }),
        );
    } else {
        let what = match (&request.vault, &request.file) {
            (_, Some(file)) => format!(" {file}"),
            (Some(vault), None) => format!(" {}", vault.display()),
            (None, None) => String::new(),
        };
        if forwarded {
            let _ = writeln!(
                out,
                "MindVault is already running; brought it to front{what}."
            );
        } else {
            let _ = writeln!(out, "Opening MindVault{what}…");
        }
    }
    Ok(EXIT_OK)
}

/// Forward to the running instance when there is one, else spawn
/// the GUI detached (its own process group, no inherited stdio,
/// so the terminal that ran `mindvault` can close freely).
fn launch_gui(context: &Context, request: &LaunchRequest) -> Result<LaunchOutcome, String> {
    if let Some(launcher) = &context.launcher {
        return launcher(request);
    }
    let open_request = match request.uri() {
        Some(uri) => crate::single_instance::OpenRequest::Uri { uri },
        None => crate::single_instance::OpenRequest::Focus,
    };
    if let Some(config_dir) = instance_config_dir(context)
        && crate::single_instance::forward(&config_dir, &open_request)
    {
        return Ok(LaunchOutcome::Forwarded);
    }
    let gui = gui_binary(context);
    // GUI binary, detached: no console to hide (CREATE_NO_WINDOW
    // cannot combine with DETACHED_PROCESS below).
    let mut command = std::process::Command::new(&gui);
    if let Some(uri) = request.uri() {
        command.arg(uri);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP.
        command.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    command.spawn().map_err(|error| {
        format!(
            "could not launch the MindVault GUI ({}): {error}.              Is `markdown-editor` installed beside `mindvault`?",
            gui.display()
        )
    })?;
    Ok(LaunchOutcome::Spawned)
}

/// Where the running instance publishes its handoff state. An
/// injected home (tests) maps to the Unix config layout; the real
/// context uses the platform config directory.
fn instance_config_dir(context: &Context) -> Option<PathBuf> {
    #[cfg(windows)]
    let _ = context;
    #[cfg(not(windows))]
    if let Some(home) = &context.home {
        return Some(home.join(".config").join("mindvault"));
    }
    crate::platform::config_dir()
}

/// The GUI binary: explicit override, else the sibling of this
/// executable (the installed layout), else a `PATH` lookup.
fn gui_binary(context: &Context) -> PathBuf {
    if let Some(gui) = &context.gui_exe {
        return gui.clone();
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for name in
            crate::platform::exe_candidates(crate::platform::current_os(), "markdown-editor")
        {
            let candidate = dir.join(&name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from("markdown-editor")
}

// ---- note resolution --------------------------------------------------------

enum Resolution {
    One { path: PathBuf, title: String },
    Ambiguous(Vec<PathBuf>),
    Missing,
}

/// Resolve a user-supplied note reference: vault-relative path
/// (`.md` optional), then title, then frontmatter alias — all
/// case-insensitive. Several notes sharing a title/alias is
/// `Ambiguous`, never a silent guess.
fn resolve_note(index: &VaultIndex, vault: &Path, query: &str) -> Resolution {
    let query = query.trim();
    let wanted_path = strip_md(query).to_lowercase();
    let wanted_name = wanted_path
        .rsplit('/')
        .next()
        .unwrap_or(&wanted_path)
        .to_string();
    let mut by_path = Vec::new();
    let mut by_title = Vec::new();
    let mut by_alias = Vec::new();
    // A bare title (no slash, no .md) resolves by title so duplicate
    // titles stay Ambiguous; only path-like queries use the path tier.
    let path_like = query.contains('/') || query.to_lowercase().ends_with(".md");
    for note in index.entries() {
        if path_like && strip_md(&relative(vault, &note.path)).to_lowercase() == wanted_path {
            by_path.push(note);
        } else if note.title.to_lowercase() == wanted_name {
            by_title.push(note);
        } else if note
            .aliases
            .iter()
            .any(|alias| alias.to_lowercase() == wanted_name)
        {
            by_alias.push(note);
        }
    }
    for tier in [by_path, by_title, by_alias] {
        match tier.len() {
            0 => continue,
            1 => {
                let note = tier[0];
                return Resolution::One {
                    path: note.path.clone(),
                    title: note.title.clone(),
                };
            }
            _ => {
                let mut paths: Vec<PathBuf> = tier.iter().map(|note| note.path.clone()).collect();
                paths.sort();
                return Resolution::Ambiguous(paths);
            }
        }
    }
    Resolution::Missing
}

fn strip_md(name: &str) -> &str {
    let lower = name.to_lowercase();
    if lower.ends_with(".md") {
        &name[..name.len() - 3]
    } else {
        name
    }
}

fn ambiguous_error(vault: &Path, query: &str, paths: &[PathBuf]) -> CliError {
    let list = paths
        .iter()
        .map(|path| relative(vault, path))
        .collect::<Vec<_>>()
        .join(", ");
    fail(format!(
        "'{query}' matches several notes: {list} (use the vault-relative path)"
    ))
}

/// Validate and build the vault path for a new note named by a
/// possibly `/`-separated title (`Projects/New note`). Each component
/// goes through the app's filename sanitiser; `..`/empty components
/// are refused rather than silently rewritten.
fn new_note_path(vault: &Path, title: &str) -> CliResult<PathBuf> {
    let title = strip_md(title.trim());
    let mut path = vault.to_path_buf();
    let mut components = 0;
    for component in title.split('/') {
        let component = component.trim();
        if component.is_empty() || component == "." || component == ".." {
            return Err(usage(format!(
                "invalid note title '{title}': empty or '..' path component"
            )));
        }
        let clean = quick_capture::sanitize_stem(component, 200);
        if clean.is_empty() {
            return Err(usage(format!(
                "invalid note title '{title}': '{component}' has no usable filename characters"
            )));
        }
        path.push(clean);
        components += 1;
    }
    if components == 0 {
        return Err(usage("a note title is required".to_string()));
    }
    // A `.todo` title names a board: keep its extension (the
    // caller writes board JSON, never markdown, there).
    if todo_format::is_todo_name(title) {
        // Keep the typed extension case (`Release.TODO`).
    } else {
        path.set_extension("md");
    }
    Ok(path)
}

fn note_title(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Create `path` with `contents` atomically, creating parent folders.
/// Refuses to overwrite: callers check existence first for the nicer
/// error, this is the backstop.
fn create_note_file(path: &Path, contents: &str) -> CliResult<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|error| fail(format!("could not create {}: {error}", parent.display())))?;
    }
    save::atomic_write(path, contents)
        .map_err(|error| fail(format!("could not write {}: {error}", path.display())))
}

// ---- search / list / tags / backlinks / stats -------------------------------

fn cmd_search(
    vault: &Path,
    parsed: &Parsed,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> CliResult<i32> {
    let query = parsed.joined();
    let query = query.trim();
    if query.is_empty() {
        return Err(usage("search needs a query".to_string()));
    }
    let limit = match parsed.value("limit") {
        Some(text) => text
            .parse::<usize>()
            .map_err(|_| usage(format!("--limit must be a number, got '{text}'")))?,
        None => 100,
    };
    // Ranked search with Obsidian operators (see `search.rs` /
    // docs/search.md): BM25 over notes + extracted PDF text. The
    // persisted BM25 cache (`.mindvault/search-index.json`) is
    // reused when present and written when cold, so repeat CLI
    // searches do not re-tokenise the vault.
    let index = VaultIndex::build(vault);
    if let Some(notice) = index.truncation_notice() {
        // Stderr, so stdout stays pipeable; a capped index must not
        // look like a complete search.
        let _ = writeln!(err, "mindvault: warning: {notice}");
    }
    let mut engine = crate::search::SearchEngine::default();
    let hits = crate::search::search_vault(
        &mut engine,
        1,
        vault,
        &index,
        query,
        if limit == 0 { usize::MAX } else { limit },
    )
    .map_err(usage)?;
    if parsed.json {
        let values: Vec<serde_json::Value> = hits
            .iter()
            .enumerate()
            .map(|(rank, hit)| {
                serde_json::json!({
                    "path": hit.rel_path,
                    "title": hit.title,
                    "rank": rank,
                    "score": hit.score,
                    "kind": match hit.kind {
                        crate::search::DocKind::Pdf => "pdf",
                        crate::search::DocKind::Note => "note",
                    },
                    "snippet": hit.snippets.first().map(|s| s.text.clone()),
                })
            })
            .collect();
        print_json(out, &serde_json::Value::Array(values));
    } else {
        for hit in &hits {
            match hit.snippets.first() {
                Some(snippet) => {
                    let _ = writeln!(out, "{}: {}", hit.rel_path, snippet.text);
                }
                None => {
                    let _ = writeln!(out, "{}", hit.rel_path);
                }
            }
        }
    }
    // Grep's convention: no matches is a (quiet) failure, so
    // `mindvault search x && …` does the expected thing.
    Ok(if hits.is_empty() { EXIT_ERROR } else { EXIT_OK })
}

fn cmd_list(vault: &Path, parsed: &Parsed, out: &mut dyn Write) -> CliResult<i32> {
    if !parsed.positional.is_empty() {
        return Err(usage("list takes no arguments (see --tag)".to_string()));
    }
    let wanted_tag = parsed
        .value("tag")
        .map(|tag| tag.trim().trim_start_matches('#').to_lowercase());
    let index = VaultIndex::build(vault);
    let mut notes: Vec<&IndexedNote> = index
        .entries()
        .filter(|note| match &wanted_tag {
            None => true,
            // `#project` also matches nested `#project/sub`, as in
            // Obsidian's tag pane.
            Some(wanted) => note.tags.iter().any(|tag| {
                let tag = tag.to_lowercase();
                tag == *wanted || tag.starts_with(&format!("{wanted}/"))
            }),
        })
        .collect();
    notes.sort_by(|a, b| a.path.cmp(&b.path));
    if parsed.json {
        let values: Vec<serde_json::Value> = notes
            .iter()
            .map(|note| {
                serde_json::json!({
                    "path": relative(vault, &note.path),
                    "title": note.title,
                    "tags": note.tags,
                })
            })
            .collect();
        print_json(out, &serde_json::Value::Array(values));
    } else {
        for note in &notes {
            let _ = writeln!(out, "{}", relative(vault, &note.path));
        }
    }
    Ok(EXIT_OK)
}

fn cmd_tags(vault: &Path, parsed: &Parsed, out: &mut dyn Write) -> CliResult<i32> {
    if !parsed.positional.is_empty() {
        return Err(usage("tags takes no arguments".to_string()));
    }
    let index = VaultIndex::build(vault);
    // Count notes per tag (a note carrying a tag twice counts once);
    // tag identity is case-insensitive, first spelling wins.
    let mut counts: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for note in index.entries() {
        let mut seen: Vec<String> = Vec::new();
        for tag in &note.tags {
            let key = tag.to_lowercase();
            if seen.contains(&key) {
                continue;
            }
            seen.push(key.clone());
            counts.entry(key).or_insert_with(|| (tag.clone(), 0)).1 += 1;
        }
    }
    let mut tags: Vec<(String, usize)> = counts.into_values().collect();
    tags.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    if parsed.json {
        let values: Vec<serde_json::Value> = tags
            .iter()
            .map(|(tag, count)| serde_json::json!({ "tag": tag, "count": count }))
            .collect();
        print_json(out, &serde_json::Value::Array(values));
    } else {
        for (tag, count) in &tags {
            let _ = writeln!(out, "#{tag}\t{count}");
        }
    }
    Ok(EXIT_OK)
}

fn cmd_backlinks(
    vault: &Path,
    parsed: &Parsed,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> CliResult<i32> {
    let query = parsed.joined();
    let query = query.trim();
    if query.is_empty() {
        return Err(usage("backlinks needs a note title or path".to_string()));
    }
    let index = VaultIndex::build(vault);
    let (title, path, resolved) = match resolve_note(&index, vault, query) {
        Resolution::One { path, title } => (title, Some(path), true),
        Resolution::Ambiguous(paths) => return Err(ambiguous_error(vault, query, &paths)),
        // Links to a not-yet-created note are still real backlinks;
        // report them, but say the note itself does not exist.
        Resolution::Missing => (
            strip_md(query)
                .rsplit('/')
                .next()
                .unwrap_or(query)
                .to_string(),
            None,
            false,
        ),
    };
    let links = index.backlinks(&title, path.as_deref());
    if !resolved && links.is_empty() {
        return Err(fail(format!("note not found: {query}")));
    }
    if !resolved {
        let _ = writeln!(
            err,
            "mindvault: note '{query}' does not exist yet; showing links to it"
        );
    }
    if parsed.json {
        let values: Vec<serde_json::Value> = links
            .iter()
            .map(|path| {
                serde_json::json!({
                    "path": relative(vault, path),
                    "title": note_title(path),
                })
            })
            .collect();
        print_json(out, &serde_json::Value::Array(values));
    } else {
        for path in &links {
            let _ = writeln!(out, "{}", relative(vault, path));
        }
    }
    Ok(EXIT_OK)
}

fn cmd_stats(vault: &Path, parsed: &Parsed, out: &mut dyn Write) -> CliResult<i32> {
    if !parsed.positional.is_empty() {
        return Err(usage("stats takes no arguments".to_string()));
    }
    let index = VaultIndex::build(vault);
    let mut tags: Vec<String> = Vec::new();
    let mut links = 0usize;
    let mut words = 0usize;
    for note in index.entries() {
        links += note.links.len();
        words += note.body.split_whitespace().count();
        for tag in &note.tags {
            let key = tag.to_lowercase();
            if !tags.contains(&key) {
                tags.push(key);
            }
        }
    }
    let notes = index.entries().count();
    if parsed.json {
        print_json(
            out,
            &serde_json::json!({
                "vault": vault.display().to_string(),
                "notes": notes,
                "tags": tags.len(),
                "links": links,
                "words": words,
            }),
        );
    } else {
        let _ = writeln!(out, "vault: {}", vault.display());
        let _ = writeln!(out, "notes: {notes}");
        let _ = writeln!(out, "tags: {}", tags.len());
        let _ = writeln!(out, "links: {links}");
        let _ = writeln!(out, "words: {words}");
    }
    Ok(EXIT_OK)
}

/// `mindvault mobile`: serve the PWA companion (see `mobile.rs` and
/// `context/mobile.md`). Blocks until Ctrl-C. Plain HTTP + pairing
/// token: LAN/Tailscale only, never port-forward it.
fn cmd_mobile(
    vault: &Path,
    parsed: &Parsed,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> CliResult<i32> {
    if !parsed.positional.is_empty() {
        return Err(usage("mobile takes no arguments".to_string()));
    }
    let port: u16 = match parsed.values.get("port") {
        Some(raw) => raw
            .parse()
            .map_err(|_| usage(format!("--port must be 0-65535, got '{raw}'")))?,
        None => crate::mobile::DEFAULT_PORT,
    };
    let bind = parsed
        .values
        .get("bind")
        .map(String::as_str)
        .unwrap_or("0.0.0.0");
    let token = parsed
        .values
        .get("token")
        .filter(|t| !t.is_empty())
        .cloned()
        .unwrap_or_else(crate::mobile::generate_token);
    let listener = std::net::TcpListener::bind((bind, port))
        .map_err(|e| fail(format!("could not bind {bind}:{port}: {e}")))?;
    let actual = listener
        .local_addr()
        .map(|addr| addr.port())
        .unwrap_or(port);
    let _ = writeln!(out, "MindVault mobile companion (PWA, not a native app)");
    let _ = writeln!(out, "  vault: {}", vault.display());
    let _ = writeln!(
        out,
        "  open on your phone (same Wi-Fi / Tailscale): http://<this-computer>:{actual}/?token={token}"
    );
    let _ = writeln!(
        err,
        "warning: plain HTTP with a pairing token — LAN/Tailscale only, do not port-forward. Ctrl-C to stop."
    );
    let _ = out.flush();
    crate::mobile::serve(
        listener,
        crate::mobile::MobileConfig {
            vault: vault.to_path_buf(),
            token,
        },
    )
    .map_err(|e| fail(format!("mobile server stopped: {e}")))?;
    Ok(EXIT_OK)
}

// ---- create / daily / capture ------------------------------------------------

fn cmd_create(
    vault: &Path,
    context: &Context,
    parsed: &Parsed,
    out: &mut dyn Write,
) -> CliResult<i32> {
    let title = parsed.joined();
    let title = title.trim();
    if title.is_empty() {
        return Err(usage("create needs a note title".to_string()));
    }
    let titled = match parsed.value("folder") {
        Some(folder) if !folder.trim().is_empty() => {
            format!("{}/{}", folder.trim().trim_matches('/'), title)
        }
        _ => title.to_string(),
    };
    let path = new_note_path(vault, &titled)?;
    if path.exists() {
        return Err(fail(format!(
            "note already exists: {}",
            relative(vault, &path)
        )));
    }
    if todo_format::is_todo_path(&path) {
        // Creating `name.todo` creates a board with the basic
        // JSON, never a markdown note in board clothing.
        if parsed.value("content").is_some() {
            return Err(usage(
                "a .todo board is created with the default columns; --content does not apply (use `mindvault todo add`)".to_string(),
            ));
        }
        let board = TodoBoard::new(todo_format::todo_title_for_path(&path));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| fail(format!("could not create {}: {error}", parent.display())))?;
        }
        save_todo(&path, &board)?;
        if parsed.json {
            print_json(
                out,
                &serde_json::json!({
                    "path": relative(vault, &path),
                    "title": board.title,
                    "created": true,
                    "todo": true,
                }),
            );
        } else {
            let _ = writeln!(out, "{}", relative(vault, &path));
        }
        return Ok(EXIT_OK);
    }
    let contents = match parsed.value("content") {
        Some("-") => context.read_stdin()?,
        Some(text) => text.to_string(),
        None => format!("# {}\n\n", note_title(&path)),
    };
    let contents = if contents.is_empty() || contents.ends_with('\n') {
        contents
    } else {
        format!("{contents}\n")
    };
    create_note_file(&path, &contents)?;
    if parsed.json {
        print_json(
            out,
            &serde_json::json!({
                "path": relative(vault, &path),
                "title": note_title(&path),
                "created": true,
            }),
        );
    } else {
        let _ = writeln!(out, "{}", relative(vault, &path));
    }
    Ok(EXIT_OK)
}

/// Where the daily note for `date` lives, mirroring the app's
/// `period_note_candidates`: the configured folder/format wins; with
/// no folder configured the legacy rule applies (`Daily/` when the
/// vault has one, else the root); an existing legacy-location note
/// is opened rather than duplicated.
fn daily_note_path(vault: &Path, state: &VaultState, date: NaiveDate) -> Option<PathBuf> {
    let config = state.periodic.get(Period::Daily);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if config.folder.trim().is_empty() {
        if let Some(name) = periodic::note_name(Period::Daily, config, date) {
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
    } else if let Some(path) = periodic::note_path(vault, Period::Daily, config, date) {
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
        .iter()
        .find(|candidate| candidate.is_file())
        .cloned()
        .or_else(|| candidates.into_iter().next())
}

/// Ensure the daily note for `date` exists (template-aware, like the
/// app), returning its path and whether it was just created.
fn ensure_daily_note(
    vault: &Path,
    context: &Context,
    date: NaiveDate,
) -> CliResult<(PathBuf, bool)> {
    let state = load_vault_state(vault);
    let Some(path) = daily_note_path(vault, &state, date) else {
        return Err(fail(
            "the daily-note format/folder in .mindvault/state.json would leave the vault"
                .to_string(),
        ));
    };
    if path.is_file() {
        return Ok((path, false));
    }
    let title = note_title(&path);
    let config = state.periodic.get(Period::Daily);
    let contents =
        daily_template_contents(vault, &state, config.template.trim(), &title, date, context);
    create_note_file(&path, &contents)?;
    Ok((path, true))
}

fn daily_template_contents(
    vault: &Path,
    state: &VaultState,
    template_name: &str,
    title: &str,
    date: NaiveDate,
    context: &Context,
) -> String {
    let plain = format!("# {title}\n\n");
    if template_name.is_empty() {
        return plain;
    }
    let folder = state.templates_folder.as_deref().unwrap_or_default();
    let Some(template) = templates::find_template(vault, folder, template_name) else {
        return plain;
    };
    match std::fs::read_to_string(&template.path) {
        Ok(contents) => {
            // `{{date}}` is the note's day, `{{time}}` is now — the
            // same split the app makes. Dynamic `<% tp.* %>` blocks
            // expand too; a template that prompts (or fails) falls
            // back to the plain heading, since the CLI has no dialog
            // to ask with — create that daily note in the app instead.
            let when = date.and_time(context.now.time());
            if !crate::templater::Session::has_dynamic_blocks(&contents) {
                return templates::expand(&contents, title, when).text;
            }
            let (block, _) = crate::frontmatter::split(&contents);
            let frontmatter = crate::properties::parse(block.as_deref())
                .into_iter()
                .map(|property| {
                    use crate::properties::PropValue;
                    use crate::templater::Value;
                    let value = match property.value {
                        PropValue::Text(text) | PropValue::Date(text) | PropValue::Raw(text) => {
                            Value::Str(text)
                        }
                        PropValue::Number(text) => text
                            .parse::<f64>()
                            .map(Value::Num)
                            .unwrap_or(Value::Str(text)),
                        PropValue::Bool(value) => Value::Bool(value),
                        PropValue::List(items) | PropValue::Tags(items) => {
                            Value::List(items.into_iter().map(Value::Str).collect())
                        }
                        PropValue::Empty => Value::Null,
                    };
                    (property.key, value)
                })
                .collect();
            let mut session = crate::templater::Session::new(
                contents,
                crate::templater::TemplateContext {
                    title: title.to_string(),
                    relative_path: format!("{title}.md"),
                    now: when,
                    creation: Some(when),
                    modified: Some(when),
                    frontmatter,
                    tags: Vec::new(),
                    content: String::new(),
                    selection: String::new(),
                    allow_system_commands: state.templater_allow_execution,
                },
            );
            match session.run() {
                Ok(crate::templater::Step::Done(expanded)) => {
                    templates::expand(&expanded.text, title, when).text
                }
                Ok(crate::templater::Step::Ask(_)) | Err(_) => plain,
            }
        }
        Err(_) => plain,
    }
}

fn cmd_daily(
    vault: &Path,
    context: &Context,
    parsed: &Parsed,
    out: &mut dyn Write,
) -> CliResult<i32> {
    if !parsed.positional.is_empty() {
        return Err(usage("daily takes no arguments (see --date)".to_string()));
    }
    let date = match parsed.value("date") {
        Some(text) => NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
            .map_err(|_| usage(format!("--date must be YYYY-MM-DD, got '{text}'")))?,
        None => context.now.date(),
    };
    let (path, created) = ensure_daily_note(vault, context, date)?;
    if parsed.json {
        print_json(
            out,
            &serde_json::json!({
                "path": relative(vault, &path),
                "date": date.format("%Y-%m-%d").to_string(),
                "created": created,
            }),
        );
    } else {
        let _ = writeln!(out, "{}", relative(vault, &path));
    }
    Ok(EXIT_OK)
}

fn cmd_capture(
    vault: &Path,
    context: &Context,
    parsed: &Parsed,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> CliResult<i32> {
    let text = if parsed.positional.len() == 1 && parsed.positional[0] == "-" {
        context.read_stdin()?
    } else {
        parsed.joined()
    };
    let text = text.trim_end_matches(['\n', '\r']);
    // Global capture: timestamped entry into Inbox.md for triage
    // (bind this in OS/WM shortcuts for a global hotkey — works on
    // Wayland, where apps cannot grab keys). --list prints the
    // untriaged entries instead of capturing.
    if parsed.has("inbox") || parsed.has("list") {
        let inbox = vault.join(feat_capture::INBOX_FILE);
        if parsed.has("list") {
            let content = std::fs::read_to_string(&inbox).unwrap_or_default();
            let entries = feat_capture::parse_untriaged(&content);
            if parsed.json {
                print_json(
                    out,
                    &serde_json::json!({
                        "path": feat_capture::INBOX_FILE,
                        "entries": entries.iter().map(|entry| serde_json::json!({
                            "timestamp": entry.timestamp,
                            "source": entry.source,
                            "text": entry.text,
                        })).collect::<Vec<_>>(),
                    }),
                );
            } else {
                for entry in &entries {
                    let _ = writeln!(
                        out,
                        "{} [{}] {}",
                        entry.timestamp,
                        entry.source,
                        entry.text.replace('\n', " ")
                    );
                }
            }
            return Ok(EXIT_OK);
        }
        if text.trim().is_empty() {
            return Err(usage("capture needs text (or '-' for stdin)".to_string()));
        }
        let timestamp = context.now.format("%Y-%m-%dT%H:%M:%S").to_string();
        let source = parsed.value("source").unwrap_or("cli");
        feat_capture::append_to_inbox(vault, &timestamp, source, text)
            .map_err(|error| fail(format!("could not capture to inbox: {error}")))?;
        if parsed.json {
            print_json(
                out,
                &serde_json::json!({
                    "path": feat_capture::INBOX_FILE,
                    "timestamp": timestamp,
                    "source": source,
                }),
            );
        } else {
            let _ = writeln!(out, "{}", feat_capture::INBOX_FILE);
        }
        return Ok(EXIT_OK);
    }
    if text.trim().is_empty() {
        return Err(usage("capture needs text (or '-' for stdin)".to_string()));
    }
    let heading = parsed.value("heading").filter(|h| !h.trim().is_empty());
    let position = if parsed.has("prepend") {
        CapturePosition::Prepend
    } else {
        CapturePosition::Append
    };

    let (path, created) = match parsed.value("note") {
        Some(query) if todo_format::is_todo_name(query) => {
            return Err(usage(format!(
                "'{query}' is a .todo board, not a note; use `mindvault todo add`"
            )));
        }
        Some(query) => {
            let index = VaultIndex::build(vault);
            match resolve_note(&index, vault, query) {
                Resolution::One { path, .. } => (path, false),
                Resolution::Ambiguous(paths) => {
                    return Err(ambiguous_error(vault, query, &paths));
                }
                // Capturing into a note that does not exist yet
                // creates it — a capture must never be lost to a
                // missing inbox.
                Resolution::Missing => {
                    let path = new_note_path(vault, query)?;
                    create_note_file(&path, &format!("# {}\n\n", note_title(&path)))?;
                    let _ = writeln!(err, "mindvault: created {}", relative(vault, &path));
                    (path, true)
                }
            }
        }
        None => ensure_daily_note(vault, context, context.now.date())?,
    };

    let contents = std::fs::read_to_string(&path)
        .map_err(|error| fail(format!("could not read {}: {error}", path.display())))?;
    let (properties, body) = frontmatter::split(&contents);
    let body = quick_capture::insert_capture(&body, text, heading, position);
    let updated = frontmatter::join(properties.as_deref(), &body);
    save::atomic_write(&path, &updated)
        .map_err(|error| fail(format!("could not write {}: {error}", path.display())))?;

    if parsed.json {
        print_json(
            out,
            &serde_json::json!({
                "path": relative(vault, &path),
                "heading": heading,
                "created": created,
            }),
        );
    } else {
        let _ = writeln!(out, "{}", relative(vault, &path));
    }
    Ok(EXIT_OK)
}

// ---- export ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Markdown,
    Html,
    Pdf,
}

impl ExportFormat {
    fn name(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Html => "html",
            Self::Pdf => "pdf",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_lowercase().as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "html" | "htm" => Some(Self::Html),
            "pdf" => Some(Self::Pdf),
            _ => None,
        }
    }
}

fn cmd_export(
    vault: &Path,
    context: &Context,
    parsed: &Parsed,
    out: &mut dyn Write,
) -> CliResult<i32> {
    let query = parsed.joined();
    let query = query.trim();
    if query.is_empty() {
        return Err(usage("export needs a note title or path".to_string()));
    }
    let index = VaultIndex::build(vault);
    let (path, title) = match resolve_note(&index, vault, query) {
        Resolution::One { path, title } => (path, title),
        Resolution::Ambiguous(paths) => return Err(ambiguous_error(vault, query, &paths)),
        Resolution::Missing => return Err(fail(format!("note not found: {query}"))),
    };
    let output = parsed.value("output");
    let format = match parsed.value("format") {
        Some(name) => ExportFormat::from_name(name)
            .ok_or_else(|| usage(format!("--format must be md, html or pdf, got '{name}'")))?,
        None => output
            .and_then(|path| Path::new(path).extension())
            .and_then(|ext| ext.to_str())
            .and_then(ExportFormat::from_name)
            .unwrap_or(ExportFormat::Markdown),
    };
    let to_stdout = match output {
        Some("-") => true,
        Some(_) => false,
        // Markdown/HTML pipe naturally; PDF is binary, so it lands
        // in ./<title>.pdf unless --output says otherwise.
        None => format != ExportFormat::Pdf,
    };
    if to_stdout && format == ExportFormat::Pdf {
        return Err(usage(
            "PDF export needs --output <file> (binary output is not written to stdout)".to_string(),
        ));
    }
    if to_stdout && parsed.json {
        return Err(usage(
            "--json cannot be combined with export to stdout; use --output <file>".to_string(),
        ));
    }

    let source = std::fs::read_to_string(&path)
        .map_err(|error| fail(format!("could not read {}: {error}", path.display())))?;

    if to_stdout {
        let text = match format {
            ExportFormat::Markdown => source,
            ExportFormat::Html => note_to_html(&title, &source),
            ExportFormat::Pdf => unreachable_pdf(),
        };
        let _ = write!(out, "{text}");
        if !text.ends_with('\n') {
            let _ = writeln!(out);
        }
        return Ok(EXIT_OK);
    }

    let output_path = match output {
        Some(text) => {
            let path = PathBuf::from(text);
            if path.is_absolute() {
                path
            } else {
                context.cwd.join(path)
            }
        }
        None => context.cwd.join(format!("{title}.{}", format.name())),
    };
    if output_path.exists() && !parsed.has("force") {
        return Err(fail(format!(
            "output already exists: {} (use --force to overwrite)",
            output_path.display()
        )));
    }
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|error| fail(format!("could not create {}: {error}", parent.display())))?;
    }
    match format {
        ExportFormat::Markdown => save::atomic_write(&output_path, &source),
        ExportFormat::Html => save::atomic_write(&output_path, &note_to_html(&title, &source)),
        ExportFormat::Pdf => {
            let bytes = note_to_pdf(&source)?;
            save::atomic_write_bytes(&output_path, &bytes)
        }
    }
    .map_err(|error| {
        fail(format!(
            "could not write {}: {error}",
            output_path.display()
        ))
    })?;

    if parsed.json {
        print_json(
            out,
            &serde_json::json!({
                "path": output_path.display().to_string(),
                "format": format.name(),
                "source": relative(vault, &path),
            }),
        );
    } else {
        let _ = writeln!(out, "{}", output_path.display());
    }
    Ok(EXIT_OK)
}

/// The stdout-PDF case is rejected before rendering; this keeps the
/// match exhaustive without a panic.
fn unreachable_pdf() -> String {
    String::new()
}

/// Render a note to PDF bytes with markdown2pdf's default style —
/// the same engine the app's export dialog uses, minus its GUI-only
/// mermaid/code rasterisation. Frontmatter is kept (markdown2pdf
/// reads title/author metadata from it); wikilinks become their
/// display text, since there is nothing to link to in a PDF.
fn note_to_pdf(source: &str) -> CliResult<Vec<u8>> {
    let markdown = rewrite_wikilinks(source, WikilinkStyle::PlainText);
    markdown2pdf::parse_into_bytes(markdown, markdown2pdf::config::ConfigSource::Default, None)
        .map_err(|error| fail(format!("PDF export failed: {error}")))
}

// ---- wikilink rewriting -------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum WikilinkStyle {
    /// `[[Note|alias]]` → `[alias](Note.html)`, image embeds stay images.
    HtmlLinks,
    /// `[[Note|alias]]` → `alias` (image embeds stay images).
    PlainText,
}

/// Rewrite wikilinks/embeds outside fenced code blocks and inline
/// code spans, so exported HTML/PDF never shows raw `[[…]]` syntax
/// and code samples showing the syntax stay literal.
fn rewrite_wikilinks(source: &str, style: WikilinkStyle) -> String {
    let mut out = String::with_capacity(source.len());
    let mut fence: Option<char> = None;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let mut is_fence_line = false;
        if indent <= 3 {
            for marker in ['`', '~'] {
                if trimmed.starts_with(&marker.to_string().repeat(3)) {
                    fence = match fence {
                        Some(open) if open == marker => None,
                        Some(open) => Some(open),
                        None => Some(marker),
                    };
                    is_fence_line = true;
                    break;
                }
            }
        }
        if fence.is_some() || is_fence_line {
            out.push_str(line);
        } else {
            out.push_str(&rewrite_wikilinks_in_line(line, style));
        }
    }
    out
}

fn rewrite_wikilinks_in_line(line: &str, style: WikilinkStyle) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    loop {
        // Find the next wikilink or inline-code span, whichever first.
        let code_at = rest.find('`');
        let link_at = rest.find("[[");
        match (code_at, link_at) {
            (Some(code), Some(link)) if code < link => {
                // Copy the code span verbatim (to its closing run).
                let run = rest[code..].chars().take_while(|c| *c == '`').count();
                let ticks = "`".repeat(run);
                match rest[code + run..].find(&ticks) {
                    Some(close) => {
                        let end = code + run + close + run;
                        out.push_str(&rest[..end]);
                        rest = &rest[end..];
                    }
                    None => {
                        out.push_str(rest);
                        return out;
                    }
                }
            }
            (_, Some(link)) => {
                let embed = link > 0 && rest.as_bytes()[link - 1] == b'!';
                let start = if embed { link - 1 } else { link };
                let Some(close) = rest[link + 2..].find("]]") else {
                    out.push_str(rest);
                    return out;
                };
                let inner = &rest[link + 2..link + 2 + close];
                out.push_str(&rest[..start]);
                out.push_str(&render_wikilink(inner, embed, style));
                rest = &rest[link + 2 + close + 2..];
            }
            _ => {
                out.push_str(rest);
                return out;
            }
        }
    }
}

fn render_wikilink(inner: &str, embed: bool, style: WikilinkStyle) -> String {
    let (target, alias) = match inner.split_once('|') {
        Some((target, alias)) => (target.trim(), Some(alias.trim())),
        None => (inner.trim(), None),
    };
    let (note, fragment) = match target.split_once('#') {
        Some((note, fragment)) => (note.trim(), Some(fragment.trim())),
        None => (target, None),
    };
    let display = alias
        .filter(|alias| !alias.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| match (note.is_empty(), fragment) {
            (true, Some(fragment)) => fragment.to_string(),
            _ => strip_md(note)
                .rsplit('/')
                .next()
                .unwrap_or(note)
                .to_string(),
        });
    let is_image = embed
        && Path::new(note)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "bmp" | "avif"
                )
            });
    if is_image {
        return format!("![{}]({})", escape_link_text(&display), encode_dest(note));
    }
    match style {
        WikilinkStyle::PlainText => display,
        WikilinkStyle::HtmlLinks => {
            let mut dest = if note.is_empty() {
                String::new()
            } else {
                format!("{}.html", encode_dest(strip_md(note)))
            };
            if let Some(fragment) = fragment.filter(|fragment| !fragment.is_empty()) {
                dest.push('#');
                dest.push_str(&slugify(fragment.trim_start_matches('^')));
            }
            format!("[{}]({dest})", escape_link_text(&display))
        }
    }
}

fn escape_link_text(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

/// Percent-encode the characters that would break a markdown link
/// destination (spaces and parentheses are the common ones in note
/// titles); leave path separators and other punctuation alone.
fn encode_dest(dest: &str) -> String {
    let mut out = String::with_capacity(dest.len());
    for ch in dest.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            _ => out.push(ch),
        }
    }
    out
}

fn slugify(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_dash = false;
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            out.extend(ch.to_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

// ---- HTML rendering ------------------------------------------------------------
//
// pulldown-cmark (already a workspace dependency of the markdown
// crate) parses; this renders its events to HTML directly, so no
// extra dependency is needed for the `html` feature. Raw HTML in a
// note passes through, as it does in Obsidian's reading view — it is
// the vault owner's own markup.

fn note_to_html(title: &str, source: &str) -> String {
    let (_, body) = frontmatter::split(source);
    let body = rewrite_wikilinks(&body, WikilinkStyle::HtmlLinks);
    let mut html = String::with_capacity(body.len() + 1024);
    html.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str(&format!("<title>{}</title>\n", escape_html(title)));
    html.push_str(HTML_STYLE);
    html.push_str("</head>\n<body>\n<main>\n");
    html.push_str(&markdown_to_html(&body));
    html.push_str("</main>\n</body>\n</html>\n");
    html
}

const HTML_STYLE: &str = "<style>\n\
body { font-family: system-ui, -apple-system, sans-serif; line-height: 1.6; \
margin: 2rem auto; max-width: 46rem; padding: 0 1rem; color: #1a1a1a; }\n\
pre { background: #f4f4f4; padding: 1rem; overflow-x: auto; border-radius: 6px; }\n\
code { background: #f4f4f4; padding: 0.1em 0.3em; border-radius: 4px; }\n\
pre code { background: none; padding: 0; }\n\
blockquote { border-left: 3px solid #ccc; margin-left: 0; padding-left: 1rem; color: #555; }\n\
table { border-collapse: collapse; }\n\
th, td { border: 1px solid #ccc; padding: 0.3rem 0.6rem; }\n\
img { max-width: 100%; }\n\
</style>\n";

#[allow(clippy::wildcard_enum_match_arm)] // pulldown Tag/Event are wide; unhandled kinds render as their contents
pub(crate) fn markdown_to_html(markdown: &str) -> String {
    let strict_line_breaks = crate::vault_config::load_global().strict_line_breaks;
    use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH;
    let mut out = String::with_capacity(markdown.len());
    let mut table_alignments: Vec<Alignment> = Vec::new();
    let mut table_cell = 0usize;
    let mut in_table_head = false;
    // While inside an image, text events are its alt text.
    let mut image: Option<(String, String, String)> = None; // (src, title, alt)
    // While inside a ```chart fence, text events are its YAML: the
    // block exports as inline SVG, or as its code when unparseable.
    let mut chart_code: Option<String> = None;

    for event in Parser::new_ext(markdown, options) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => out.push_str("<p>"),
                Tag::Heading { level, id, .. } => {
                    out.push_str(&format!("<{level}"));
                    if let Some(id) = id {
                        out.push_str(&format!(" id=\"{}\"", escape_attr(&id)));
                    }
                    out.push('>');
                }
                Tag::BlockQuote(kind) => match kind {
                    Some(kind) => {
                        out.push_str(&format!(
                            "<blockquote class=\"callout-{}\">",
                            format!("{kind:?}").to_lowercase()
                        ));
                    }
                    None => out.push_str("<blockquote>"),
                },
                Tag::CodeBlock(kind) => match kind {
                    CodeBlockKind::Fenced(lang)
                        if lang.split_whitespace().next() == Some("chart") =>
                    {
                        chart_code = Some(String::new());
                    }
                    CodeBlockKind::Fenced(lang) if !lang.trim().is_empty() => {
                        let lang = lang.split_whitespace().next().unwrap_or_default();
                        out.push_str(&format!(
                            "<pre><code class=\"language-{}\">",
                            escape_attr(lang)
                        ));
                    }
                    _ => out.push_str("<pre><code>"),
                },
                Tag::List(Some(start)) => {
                    if start == 1 {
                        out.push_str("<ol>");
                    } else {
                        out.push_str(&format!("<ol start=\"{start}\">"));
                    }
                }
                Tag::List(None) => out.push_str("<ul>"),
                Tag::Item => out.push_str("<li>"),
                Tag::FootnoteDefinition(label) => {
                    out.push_str(&format!(
                        "<div class=\"footnote\" id=\"fn-{}\">",
                        escape_attr(&slugify(&label))
                    ));
                }
                Tag::Table(alignments) => {
                    table_alignments = alignments;
                    out.push_str("<table>");
                }
                Tag::TableHead => {
                    in_table_head = true;
                    table_cell = 0;
                    out.push_str("<thead><tr>");
                }
                Tag::TableRow => {
                    table_cell = 0;
                    out.push_str("<tr>");
                }
                Tag::TableCell => {
                    let tag = if in_table_head { "th" } else { "td" };
                    let style = match table_alignments.get(table_cell) {
                        Some(Alignment::Left) => " style=\"text-align:left\"",
                        Some(Alignment::Center) => " style=\"text-align:center\"",
                        Some(Alignment::Right) => " style=\"text-align:right\"",
                        _ => "",
                    };
                    out.push_str(&format!("<{tag}{style}>"));
                    table_cell += 1;
                }
                Tag::Emphasis => out.push_str("<em>"),
                Tag::Strong => out.push_str("<strong>"),
                Tag::Strikethrough => out.push_str("<del>"),
                Tag::Link {
                    dest_url, title, ..
                } => {
                    out.push_str(&format!(
                        "<a href=\"{}\"",
                        escape_attr(&html_dest(&dest_url))
                    ));
                    if !title.is_empty() {
                        out.push_str(&format!(" title=\"{}\"", escape_attr(&title)));
                    }
                    out.push('>');
                }
                Tag::Image {
                    dest_url, title, ..
                } => {
                    image = Some((dest_url.to_string(), title.to_string(), String::new()));
                }
                _ => {}
            },
            Event::End(end) => match end {
                TagEnd::Paragraph => out.push_str("</p>\n"),
                TagEnd::Heading(level) => out.push_str(&format!("</{level}>\n")),
                TagEnd::BlockQuote(_) => out.push_str("</blockquote>\n"),
                TagEnd::CodeBlock => match chart_code.take() {
                    Some(code) => match crate::chart::svg_for_code(&code) {
                        Some((svg, _, _)) => {
                            out.push_str("<figure class=\"chart\">");
                            out.push_str(&svg);
                            out.push_str("</figure>\n");
                        }
                        None => {
                            out.push_str("<pre><code class=\"language-chart\">");
                            out.push_str(&escape_html(&code));
                            out.push_str("</code></pre>\n");
                        }
                    },
                    None => out.push_str("</code></pre>\n"),
                },
                TagEnd::List(true) => out.push_str("</ol>\n"),
                TagEnd::List(false) => out.push_str("</ul>\n"),
                TagEnd::Item => out.push_str("</li>\n"),
                TagEnd::FootnoteDefinition => out.push_str("</div>\n"),
                TagEnd::Table => out.push_str("</tbody></table>\n"),
                TagEnd::TableHead => {
                    in_table_head = false;
                    out.push_str("</tr></thead><tbody>");
                }
                TagEnd::TableRow => out.push_str("</tr>\n"),
                TagEnd::TableCell => {
                    out.push_str(if in_table_head { "</th>" } else { "</td>" });
                }
                TagEnd::Emphasis => out.push_str("</em>"),
                TagEnd::Strong => out.push_str("</strong>"),
                TagEnd::Strikethrough => out.push_str("</del>"),
                TagEnd::Link => out.push_str("</a>"),
                TagEnd::Image => {
                    if let Some((src, title, alt)) = image.take() {
                        out.push_str(&format!(
                            "<img src=\"{}\" alt=\"{}\"",
                            escape_attr(&src),
                            escape_attr(&alt)
                        ));
                        if !title.is_empty() {
                            out.push_str(&format!(" title=\"{}\"", escape_attr(&title)));
                        }
                        out.push('>');
                    }
                }
                _ => {}
            },
            Event::Text(text) => match (&mut chart_code, &mut image) {
                (Some(code), _) => code.push_str(&text),
                (None, Some((_, _, alt))) => alt.push_str(&text),
                (None, None) => out.push_str(&escape_html(&text)),
            },
            Event::Code(text) => match &mut image {
                Some((_, _, alt)) => alt.push_str(&text),
                None => {
                    out.push_str(&format!("<code>{}</code>", escape_html(&text)));
                }
            },
            Event::InlineMath(text) => {
                out.push_str(&format!(
                    "<span class=\"math\">\\({}\\)</span>",
                    escape_html(&text)
                ));
            }
            Event::DisplayMath(text) => {
                out.push_str(&format!(
                    "<div class=\"math\">\\[{}\\]</div>",
                    escape_html(&text)
                ));
            }
            Event::Html(html) | Event::InlineHtml(html) => out.push_str(&html),
            Event::FootnoteReference(label) => {
                out.push_str(&format!(
                    "<sup><a href=\"#fn-{}\">{}</a></sup>",
                    escape_attr(&slugify(&label)),
                    escape_html(&label)
                ));
            }
            // Strict line breaks: a soft break is a space, as the
            // editor reads it; off, it breaks the line.
            Event::SoftBreak => out.push(if strict_line_breaks { ' ' } else { '\n' }),
            Event::HardBreak => out.push_str("<br>\n"),
            Event::Rule => out.push_str("<hr>\n"),
            Event::TaskListMarker(checked) => {
                out.push_str(if checked {
                    "<input type=\"checkbox\" disabled checked> "
                } else {
                    "<input type=\"checkbox\" disabled> "
                });
            }
        }
    }
    out
}

/// A markdown link to another note (`Other.md`, `folder/Other.md#x`)
/// becomes the exported page name; external and anchor links pass
/// through unchanged.
fn html_dest(dest: &str) -> String {
    let (path, fragment) = match dest.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (dest, None),
    };
    if path.to_lowercase().ends_with(".md") && !path.contains("://") && !path.starts_with("mailto:")
    {
        let mut out = format!("{}.html", &path[..path.len() - 3]);
        if let Some(fragment) = fragment {
            out.push('#');
            out.push_str(fragment);
        }
        out
    } else {
        dest.to_string()
    }
}

pub(crate) fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_attr(text: &str) -> String {
    escape_html(text).replace('"', "&quot;")
}

// ---- todo boards ---------------------------------------------------------------

/// `mindvault todo …` — inspect and edit a `.todo` board file (see
/// `crate::todo_format` / `docs/todo-format.md`). The file is named
/// by path (relative to the cwd, else to the resolved vault), so no
/// vault is required; every write is atomic.
fn cmd_todo(
    context: &Context,
    parsed: &Parsed,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> CliResult<i32> {
    let Some(action) = parsed.positional.first().map(String::as_str) else {
        return Err(usage(
            "todo needs a subcommand: list, add, move, done, export, new, template or import"
                .to_string(),
        ));
    };
    let rest = &parsed.positional[1..];
    match action {
        "list" => {
            let file = todo_file_arg(rest, "list <file>")?;
            let (path, board) = load_todo(context, parsed, file)?;
            for warning in board.validate() {
                let _ = writeln!(err, "mindvault: warning: {warning}");
            }
            if parsed.json {
                let _ = write!(out, "{}", board.to_json_pretty());
            } else {
                let title = if board.title.trim().is_empty() {
                    "Untitled board"
                } else {
                    board.title.trim()
                };
                let _ = writeln!(out, "{title} ({})", path.display());
                for column in &board.columns {
                    let cards: Vec<_> = board
                        .cards_in(&column.id)
                        .into_iter()
                        .filter(|card| !card.archived)
                        .collect();
                    let _ = writeln!(out, "\n{} ({})", column.title, cards.len());
                    for card in cards {
                        let meta = todo_card_meta(&board, card);
                        let _ = writeln!(out, "  [{}] {}{meta}", card.id, card.title);
                    }
                }
                let archived = board.cards.iter().filter(|card| card.archived).count();
                if archived > 0 {
                    let _ = writeln!(out, "\nArchived ({archived})");
                }
            }
            Ok(EXIT_OK)
        }
        "new" => {
            let file = todo_file_arg(rest, "new <file> [title...]")?;
            let path = todo_new_path(context, file, false)?;
            let title = if rest.len() > 1 {
                rest[1..].join(" ")
            } else {
                todo_title_for_new_path(&path)
            };
            let board = TodoBoard::new(&title);
            write_new_todo(&path, &board)?;
            if parsed.json {
                print_json(
                    out,
                    &serde_json::json!({"file": path.display().to_string(), "title": title, "created": true}),
                );
            } else {
                let _ = writeln!(out, "Created {} ({title})", path.display());
            }
            Ok(EXIT_OK)
        }
        "template" => {
            // Bare `todo template` lists the templates on offer.
            if rest.is_empty() {
                if parsed.json {
                    let templates: Vec<_> = todo_v2::template_names()
                        .iter()
                        .map(|(name, description)| {
                            serde_json::json!({"name": name, "description": description})
                        })
                        .collect();
                    print_json(out, &serde_json::json!(templates));
                } else {
                    for (name, description) in todo_v2::template_names() {
                        let _ = writeln!(out, "{name} — {description}");
                    }
                }
                return Ok(EXIT_OK);
            }
            if rest.len() < 2 {
                return Err(usage(format!(
                    "todo template needs <file> <name> (templates: {})",
                    todo_template_name_list()
                )));
            }
            let name = rest[1..].join(" ");
            let Some((canonical, _)) = todo_v2::template_names()
                .iter()
                .find(|(template, _)| template.eq_ignore_ascii_case(name.trim()))
            else {
                return Err(usage(format!(
                    "unknown todo template '{name}' (templates: {})",
                    todo_template_name_list()
                )));
            };
            let path = todo_new_path(context, &rest[0], parsed.has("force"))?;
            let title = todo_title_for_new_path(&path);
            let board = todo_v2::template_board(canonical, &title, &todo_now(context));
            write_new_todo(&path, &board)?;
            print_created_todo(out, parsed, &path, &board, Some(("template", canonical)));
            Ok(EXIT_OK)
        }
        "import" => {
            if rest.len() != 2 {
                return Err(usage(
                    "todo import needs <file> --from trello|obsidian <source>".to_string(),
                ));
            }
            let from = match parsed.value("from") {
                None => {
                    return Err(usage(
                        "todo import needs --from trello|obsidian".to_string(),
                    ));
                }
                Some(value) => match value.to_ascii_lowercase().as_str() {
                    "trello" => "trello",
                    "obsidian" | "obsidian-kanban" | "kanban" => "obsidian",
                    other => {
                        return Err(usage(format!(
                            "--from must be trello or obsidian, got '{other}'"
                        )));
                    }
                },
            };
            let source = &rest[1];
            let contents = if source == "-" {
                context.read_stdin()?
            } else {
                let source_path = if Path::new(source).is_absolute() {
                    PathBuf::from(source)
                } else {
                    context.cwd.join(source)
                };
                std::fs::read_to_string(&source_path).map_err(|error| {
                    if error.kind() == std::io::ErrorKind::NotFound {
                        fail(format!(
                            "import source not found: {}",
                            source_path.display()
                        ))
                    } else {
                        fail(format!("could not read {}: {error}", source_path.display()))
                    }
                })?
            };
            let path = todo_new_path(context, &rest[0], parsed.has("force"))?;
            let now = todo_now(context);
            // Parse before writing anything: a bad source leaves
            // no half-created board behind.
            let board = match from {
                "trello" => todo_v2::import_trello(&contents, &now),
                _ => todo_v2::import_obsidian_kanban(
                    &contents,
                    &todo_title_for_new_path(&path),
                    &now,
                ),
            }
            .map_err(fail)?;
            write_new_todo(&path, &board)?;
            print_created_todo(out, parsed, &path, &board, Some(("from", from)));
            Ok(EXIT_OK)
        }
        "add" => {
            if rest.len() < 3 {
                return Err(usage(
                    "todo add needs <file> <column> <title...>".to_string(),
                ));
            }
            let (path, mut board) = load_todo(context, parsed, &rest[0])?;
            let column_id = resolve_todo_column(&board, &rest[1])?;
            let title = rest[2..].join(" ");
            // Validate the optional v2 fields before adding, so a
            // bad --due/--blocked-by leaves the board untouched.
            let due = match parsed.value("due") {
                None => None,
                Some(value) if NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok() => {
                    Some(value.to_string())
                }
                Some(value) => {
                    return Err(usage(format!("--due must be YYYY-MM-DD, got '{value}'")));
                }
            };
            let assignee = parsed
                .value("assignee")
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string);
            let mut blocked_by = Vec::new();
            if let Some(value) = parsed.value("blocked-by") {
                for reference in value.split(',').map(str::trim).filter(|r| !r.is_empty()) {
                    let blocker = resolve_todo_card(&board, reference)?;
                    if !blocked_by.contains(&blocker) {
                        blocked_by.push(blocker);
                    }
                }
            }
            let now = todo_now(context);
            let Some(card_id) = board.add_card(&column_id, &title, &now) else {
                return Err(fail(format!("column not found: {}", rest[1])));
            };
            if due.is_some() || assignee.is_some() || !blocked_by.is_empty() {
                board.update_card(&card_id, &now, |card| {
                    card.due = due.clone();
                    card.assignee = assignee.clone();
                    card.blocked_by = blocked_by.clone();
                });
            }
            save_todo(&path, &board)?;
            let column_title = board
                .column(&column_id)
                .map(|column| column.title.clone())
                .unwrap_or_default();
            if parsed.json {
                print_json(
                    out,
                    &serde_json::json!({"file": path.display().to_string(), "id": card_id, "title": title, "column_id": column_id, "column": column_title, "assignee": assignee, "due": due, "blocked_by": blocked_by}),
                );
            } else {
                let meta = board
                    .card(&card_id)
                    .map(|card| todo_card_meta(&board, card))
                    .unwrap_or_default();
                let _ = writeln!(out, "Added [{card_id}] {title} to {column_title}{meta}");
            }
            Ok(EXIT_OK)
        }
        "move" => {
            if rest.len() < 3 {
                return Err(usage(
                    "todo move needs <file> <card-id-or-title...> <column>".to_string(),
                ));
            }
            let (path, mut board) = load_todo(context, parsed, &rest[0])?;
            let card_ref = rest[1..rest.len() - 1].join(" ");
            let card_id = resolve_todo_card(&board, &card_ref)?;
            let column_id = resolve_todo_column(&board, &rest[rest.len() - 1])?;
            let now = todo_now(context);
            if !board.move_card(&card_id, &column_id, None, &now) {
                return Err(fail(format!("could not move card {card_ref}")));
            }
            save_todo(&path, &board)?;
            print_todo_card(out, parsed, &path, &board, &card_id, "Moved");
            Ok(EXIT_OK)
        }
        "done" => {
            if rest.len() < 2 {
                return Err(usage(
                    "todo done needs <file> <card-id-or-title...>".to_string(),
                ));
            }
            let (path, mut board) = load_todo(context, parsed, &rest[0])?;
            let card_ref = rest[1..].join(" ");
            let card_id = resolve_todo_card(&board, &card_ref)?;
            let Some(done_column) = board
                .columns
                .iter()
                .find(|column| column.done)
                .map(|column| column.id.clone())
            else {
                return Err(fail(
                    "board has no done column (mark a column \"done\": true)".to_string(),
                ));
            };
            let already = board
                .card(&card_id)
                .is_some_and(|card| card.column_id == done_column);
            if !already {
                let now = todo_now(context);
                if !board.move_card(&card_id, &done_column, None, &now) {
                    return Err(fail(format!("could not complete card {card_ref}")));
                }
                save_todo(&path, &board)?;
            }
            print_todo_card(
                out,
                parsed,
                &path,
                &board,
                &card_id,
                if already { "Already done:" } else { "Done:" },
            );
            Ok(EXIT_OK)
        }
        "export" => {
            let file = todo_file_arg(rest, "export <file> [--md] [--output <file>]")?;
            let (_path, board) = load_todo(context, parsed, file)?;
            let markdown = parsed.has("md");
            let contents = if markdown {
                board.to_markdown()
            } else {
                board.to_json_pretty()
            };
            match parsed.value("output") {
                None | Some("-") => {
                    let _ = write!(out, "{contents}");
                    if !contents.ends_with('\n') {
                        let _ = writeln!(out);
                    }
                }
                Some(output) => {
                    let output_path = if Path::new(output).is_absolute() {
                        PathBuf::from(output)
                    } else {
                        context.cwd.join(output)
                    };
                    if output_path.exists() && !parsed.has("force") {
                        return Err(fail(format!(
                            "output already exists: {} (use --force to overwrite)",
                            output_path.display()
                        )));
                    }
                    save::atomic_write(&output_path, &contents).map_err(|error| {
                        fail(format!(
                            "could not write {}: {error}",
                            output_path.display()
                        ))
                    })?;
                    if parsed.json {
                        print_json(
                            out,
                            &serde_json::json!({"path": output_path.display().to_string(), "format": if markdown { "md" } else { "json" }}),
                        );
                    } else {
                        let _ = writeln!(out, "Wrote {}", output_path.display());
                    }
                }
            }
            Ok(EXIT_OK)
        }
        other => Err(usage(format!(
            "unknown todo subcommand '{other}' (list, add, move, done, export, new, template, import)"
        ))),
    }
}

/// The `<file>` positional: exactly one for `list`/`export`, the
/// first of several for `new` (the rest is the title).
fn todo_file_arg<'a>(rest: &'a [String], usage_text: &str) -> CliResult<&'a str> {
    match rest {
        [] => Err(usage(format!(
            "todo {usage_text}: a .todo file is required"
        ))),
        [file] => Ok(file),
        [file, ..] if usage_text.starts_with("new") => Ok(file),
        _ => Err(usage(format!("todo {usage_text}"))),
    }
}

/// RFC 3339 "now" from the injected clock (local offset appended).
fn todo_now(context: &Context) -> String {
    format!(
        "{}{}",
        context.now.format("%Y-%m-%dT%H:%M:%S"),
        chrono::Local::now().format("%:z")
    )
}

/// Resolve a `.todo` path (cwd first, then the vault), read and
/// parse it. Corruption is a runtime error naming the file.
fn load_todo(context: &Context, parsed: &Parsed, file: &str) -> CliResult<(PathBuf, TodoBoard)> {
    let candidate = if Path::new(file).is_absolute() {
        PathBuf::from(file)
    } else {
        context.cwd.join(file)
    };
    let path = if candidate.is_file() {
        candidate
    } else if let Ok(Some(vault)) = optional_vault(context, parsed.vault.as_deref())
        && vault.join(file).is_file()
    {
        vault.join(file)
    } else {
        candidate
    };
    let bytes = std::fs::read(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            fail(format!("todo board not found: {}", path.display()))
        } else {
            fail(format!("could not read {}: {error}", path.display()))
        }
    })?;
    // Open validation: empty/whitespace auto-initialises to
    // the basic board JSON on disk; corrupt non-empty errors
    // and is left exactly as found.
    let (board, init) = TodoBoard::parse_or_init(&bytes, todo_format::todo_title_for_path(&path))
        .map_err(|error| fail(format!("{}: {error}", path.display())))?;
    if let Some(init) = init {
        save::atomic_write_bytes(&path, &init)
            .map_err(|error| fail(format!("could not initialise {}: {error}", path.display())))?;
    }
    Ok((path, board))
}

fn save_todo(path: &Path, board: &TodoBoard) -> CliResult<()> {
    save::atomic_write_bytes(path, &board.to_bytes())
        .map_err(|error| fail(format!("could not write {}: {error}", path.display())))
}

/// Destination path for a board being created (`new`/`template`/
/// `import`): cwd-relative, refusing to clobber unless forced.
fn todo_new_path(context: &Context, file: &str, force: bool) -> CliResult<PathBuf> {
    let path = if Path::new(file).is_absolute() {
        PathBuf::from(file)
    } else {
        context.cwd.join(file)
    };
    if path.exists() && !force {
        return Err(fail(format!(
            "todo board already exists: {}",
            path.display()
        )));
    }
    Ok(path)
}

fn todo_title_for_new_path(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled".to_string())
}

/// Write a freshly created board, making parent folders first.
fn write_new_todo(path: &Path, board: &TodoBoard) -> CliResult<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|error| fail(format!("could not create {}: {error}", parent.display())))?;
    }
    save_todo(path, board)
}

fn todo_template_name_list() -> String {
    todo_v2::template_names()
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// `Created …` line / JSON for `template` and `import`.
fn print_created_todo(
    out: &mut dyn Write,
    parsed: &Parsed,
    path: &Path,
    board: &TodoBoard,
    origin: Option<(&str, &str)>,
) {
    let columns: Vec<&str> = board
        .columns
        .iter()
        .map(|column| column.title.as_str())
        .collect();
    if parsed.json {
        let mut value = serde_json::json!({
            "file": path.display().to_string(),
            "title": board.title,
            "created": true,
            "columns": columns,
            "cards": board.cards.len(),
        });
        if let Some((key, origin)) = origin {
            value[key] = serde_json::json!(origin);
        }
        print_json(out, &value);
    } else {
        let origin = origin
            .map(|(key, value)| match key {
                "template" => format!(" from template {value}"),
                _ => format!(" (imported from {value})"),
            })
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "Created {} ({}){origin}: {} columns, {} cards",
            path.display(),
            board.title,
            columns.len(),
            board.cards.len()
        );
    }
}

/// Trailing card metadata for text output: ` !high due … @name
/// #label blocked by [id] Title`. Only still-open blockers show.
fn todo_card_meta(board: &TodoBoard, card: &TodoCard) -> String {
    let mut meta = String::new();
    if !card.priority.is_none() {
        meta.push_str(&format!(" !{}", card.priority.as_str()));
    }
    if let Some(due) = &card.due {
        meta.push_str(&format!(" due {due}"));
    }
    if let Some(assignee) = &card.assignee {
        meta.push_str(&format!(" @{assignee}"));
    }
    for label in &card.labels {
        meta.push_str(&format!(" #{label}"));
    }
    let blockers = todo_v2::open_blockers(board, card);
    if !blockers.is_empty() {
        let names: Vec<String> = blockers
            .iter()
            .map(|blocker| format!("[{}] {}", blocker.id, blocker.title))
            .collect();
        meta.push_str(&format!(" blocked by {}", names.join(", ")));
    }
    meta
}

/// Column by exact id, exact title (any case), or unique substring.
fn resolve_todo_column(board: &TodoBoard, reference: &str) -> CliResult<String> {
    if let Some(column) = board.column(reference) {
        return Ok(column.id.clone());
    }
    let needle = reference.to_lowercase();
    let exact: Vec<_> = board
        .columns
        .iter()
        .filter(|column| column.title.to_lowercase() == needle)
        .collect();
    let matches = if exact.is_empty() {
        board
            .columns
            .iter()
            .filter(|column| column.title.to_lowercase().contains(&needle))
            .collect()
    } else {
        exact
    };
    match matches.as_slice() {
        [column] => Ok(column.id.clone()),
        [] => Err(fail(format!(
            "column not found: {reference} (columns: {})",
            board
                .columns
                .iter()
                .map(|column| column.title.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
        many => Err(fail(format!(
            "column {reference:?} is ambiguous: {}",
            many.iter()
                .map(|column| column.title.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// Card by exact id, exact title (any case), or unique substring.
/// Archived cards match by id only.
fn resolve_todo_card(board: &TodoBoard, reference: &str) -> CliResult<String> {
    if let Some(card) = board.card(reference) {
        return Ok(card.id.clone());
    }
    let needle = reference.to_lowercase();
    let live = board.cards.iter().filter(|card| !card.archived);
    let exact: Vec<_> = live
        .clone()
        .filter(|card| card.title.to_lowercase() == needle)
        .collect();
    let matches = if exact.is_empty() {
        live.filter(|card| card.title.to_lowercase().contains(&needle))
            .collect()
    } else {
        exact
    };
    match matches.as_slice() {
        [card] => Ok(card.id.clone()),
        [] => Err(fail(format!("card not found: {reference}"))),
        many => Err(fail(format!(
            "card {reference:?} is ambiguous: {}",
            many.iter()
                .map(|card| format!("[{}] {}", card.id, card.title))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn print_todo_card(
    out: &mut dyn Write,
    parsed: &Parsed,
    path: &Path,
    board: &TodoBoard,
    card_id: &str,
    verb: &str,
) {
    let Some(card) = board.card(card_id) else {
        return;
    };
    let column_title = board
        .column(&card.column_id)
        .map(|column| column.title.clone())
        .unwrap_or_default();
    if parsed.json {
        print_json(
            out,
            &serde_json::json!({"file": path.display().to_string(), "id": card.id, "title": card.title, "column_id": card.column_id, "column": column_title, "completed": card.completed, "assignee": card.assignee, "due": card.due, "blocked_by": card.blocked_by}),
        );
    } else {
        let meta = todo_card_meta(board, card);
        let _ = writeln!(
            out,
            "{verb} [{}] {} → {column_title}{meta}",
            card.id, card.title
        );
    }
}

// ---- help ----------------------------------------------------------------------

// ---- publish / uri -----------------------------------------------------------

fn cmd_publish(
    vault: &Path,
    context: &Context,
    parsed: &Parsed,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> CliResult<i32> {
    use std::collections::BTreeSet;
    if parsed.value("folder").is_some() && !parsed.positional.is_empty() {
        return Err(usage(
            "publish takes either notes or --folder, not both".to_string(),
        ));
    }
    let theme = match parsed.value("theme") {
        None => crate::export::SiteTheme::Auto,
        Some("auto") => crate::export::SiteTheme::Auto,
        Some("light") => crate::export::SiteTheme::Light,
        Some("dark") => crate::export::SiteTheme::Dark,
        Some(other) => {
            return Err(usage(format!(
                "--theme must be auto, light or dark, got '{other}'"
            )));
        }
    };
    let output = match parsed.value("output") {
        Some(text) => {
            let path = PathBuf::from(text);
            if path.is_absolute() {
                path
            } else {
                context.cwd.join(path)
            }
        }
        None => context.cwd.join("mindvault-site"),
    };
    if output.is_dir()
        && std::fs::read_dir(&output).is_ok_and(|mut entries| entries.next().is_some())
        && !parsed.has("force")
    {
        return Err(fail(format!(
            "output folder is not empty: {} (use --force to publish into it)",
            output.display()
        )));
    }
    let index = VaultIndex::build(vault);
    let mut notes = Vec::new();
    for entry in index.entries() {
        let source = match std::fs::read_to_string(&entry.path) {
            Ok(source) => source,
            Err(error) => {
                let _ = writeln!(
                    err,
                    "mindvault: warning: skipping {}: {error}",
                    entry.path.display()
                );
                continue;
            }
        };
        notes.push(crate::export::SiteNote {
            rel_path: relative(vault, &entry.path),
            title: entry.title.clone(),
            source,
        });
    }
    let (scope, folder, selected) = if !parsed.positional.is_empty() {
        let mut selected = BTreeSet::new();
        for query in &parsed.positional {
            match resolve_note(&index, vault, query) {
                Resolution::One { path, .. } => {
                    selected.insert(relative(vault, &path));
                }
                Resolution::Ambiguous(paths) => {
                    return Err(ambiguous_error(vault, query, &paths));
                }
                Resolution::Missing => {
                    return Err(fail(format!("note not found: {query}")));
                }
            }
        }
        (
            crate::publish::PublishScope::Selected,
            String::new(),
            selected,
        )
    } else if let Some(folder) = parsed.value("folder") {
        (
            crate::publish::PublishScope::Folder,
            folder.to_string(),
            BTreeSet::new(),
        )
    } else {
        (
            crate::publish::PublishScope::All,
            String::new(),
            BTreeSet::new(),
        )
    };
    let (notes, skipped) = crate::publish::select_notes(
        notes,
        scope,
        &folder,
        &selected,
        parsed.has("only-published"),
    );
    if notes.is_empty() {
        return Err(fail(
            "nothing to publish (empty selection, or every note has publish: false)".to_string(),
        ));
    }
    let title = parsed
        .value("title")
        .map(str::to_string)
        .unwrap_or_else(|| {
            vault
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "MindVault".to_string())
        });
    let html = crate::export::HtmlOptions {
        embed_images: false,
        include_title: true,
        base_dir: Some(vault.to_path_buf()),
        vault_root: Some(vault.to_path_buf()),
        md_links_to_html: true,
    };
    let site = crate::export::SiteOptions {
        theme,
        ..crate::export::SiteOptions::default()
    };
    let mut report =
        crate::publish::publish_site(&notes, &title, &output, &html, &site).map_err(fail)?;
    report.skipped = skipped;
    if parsed.json {
        print_json(
            out,
            &serde_json::json!({
                "output": output.display().to_string(),
                "pages": report.pages,
                "edges": report.edges,
                "assets_copied": report.assets_copied,
                "skipped": report.skipped,
                "unresolved_links": report.unresolved_links,
            }),
        );
    } else {
        let _ = writeln!(
            out,
            "Published {} pages ({} links, {} skipped, {} unresolved) to {}",
            report.pages,
            report.edges,
            report.skipped,
            report.unresolved_links,
            output.display()
        );
    }
    if parsed.has("preview") {
        let port = match parsed.value("port") {
            Some(text) => text
                .parse::<u16>()
                .map_err(|_| usage(format!("--port must be a number, got '{text}'")))?,
            None => 0,
        };
        let server = crate::publish::start_preview(&output, port).map_err(fail)?;
        let _ = writeln!(out, "Preview at {} (Ctrl-C to stop)", server.url);
        let _ = out.flush();
        // Serve until interrupted; the thread owns the listener.
        loop {
            std::thread::park();
        }
    }
    Ok(EXIT_OK)
}

fn cmd_uri(context: &Context, parsed: &Parsed, out: &mut dyn Write) -> CliResult<i32> {
    if parsed.has("register") {
        let home = context.home.clone().ok_or_else(|| {
            fail("HOME is not set; cannot install the .desktop entry".to_string())
        })?;
        let exec = parsed
            .value("exec")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("markdown-editor"));
        let path = crate::uri::install_linux_desktop_entry(&home, &exec).map_err(fail)?;
        if parsed.json {
            print_json(
                out,
                &serde_json::json!({ "desktop_entry": path.display().to_string() }),
            );
        } else {
            let _ = writeln!(out, "Wrote {}", path.display());
            let _ = writeln!(
                out,
                "Make it the default handler: xdg-mime default mindvault.desktop x-scheme-handler/mindvault"
            );
        }
        return Ok(EXIT_OK);
    }
    let raw = parsed.joined();
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(usage(
            "uri needs a mindvault:// URI (or --register)".to_string(),
        ));
    }
    let request = crate::uri::parse_uri(raw).map_err(usage)?;
    if parsed.json {
        let detail = match &request.action {
            crate::uri::UriAction::Open { file, heading, .. } => {
                serde_json::json!({ "file": file, "heading": heading })
            }
            crate::uri::UriAction::Vault { .. } => serde_json::json!({}),
            crate::uri::UriAction::Search { query, .. } => {
                serde_json::json!({ "query": query })
            }
            crate::uri::UriAction::Daily { date, .. } => {
                serde_json::json!({ "date": date })
            }
            crate::uri::UriAction::New { name, folder, .. } => {
                serde_json::json!({ "name": name, "folder": folder })
            }
            crate::uri::UriAction::Clip { url, .. } => {
                serde_json::json!({ "url": url })
            }
        };
        print_json(
            out,
            &serde_json::json!({
                "action": request.action_name(),
                "vault": request.vault(),
                "detail": detail,
                "x_source": request.x_source,
                "x_success": request.x_success,
                "x_error": request.x_error,
            }),
        );
    } else {
        let _ = writeln!(
            out,
            "{} (vault: {})",
            request.action_name(),
            request.vault().unwrap_or("—")
        );
    }
    Ok(EXIT_OK)
}

const MAIN_HELP: &str = "\
mindvault — command line for MindVault

USAGE:
    mindvault [--vault <path>] [--json] [command] [options]
    mindvault                     Open the app (same as `open`)

COMMANDS:
    open [vault|note]    Open the app; a directory opens that vault,
                         a note title/path opens that note. Focuses
                         the running app instead of a second copy
    search <query>       Full-text search (title, tags, headings, body)
    create <title>       Create a note (title may contain folders: a/b)
    daily                Create (if needed) and print today's daily note
    capture <text>       Append text to today's daily note (or --note;
                         --inbox = timestamped Inbox.md entry)
    export <note>        Export a note as md, html or pdf
    list                 List notes (optionally --tag <tag>)
    tags                 List tags with note counts
    backlinks <note>     List notes linking to a note
    stats                Vault totals (notes, tags, links, words)
    todo <sub> <file>    Inspect/edit a .todo board (list/add/move/
                         done/export/new/template/import; see
                         'mindvault todo --help')
    mobile               Serve the mobile PWA companion on your LAN
    publish [notes...]   Publish a static site (folder/selection/all)
    uri <mindvault://…>  Parse a URI; --register installs the Linux handler

GLOBAL OPTIONS:
    --vault <path>       Vault directory (see VAULT RESOLUTION)
    --json               Machine-readable JSON on stdout (where supported)
    -h, --help           This help; 'mindvault <command> --help' for one command
    -V, --version        Print version

VAULT RESOLUTION:
    --vault, then $MINDVAULT_VAULT, then the current directory when it
    contains .mindvault/, then the last vault the app opened
    (~/.config/mindvault/state.json), then the current directory.

OUTPUT & EXIT CODES:
    Note paths are printed vault-relative. Diagnostics go to stderr.
    0 = success, 1 = runtime error (missing vault/note, note already
    exists, search found nothing), 2 = usage error.

EXAMPLES:
    mindvault
    mindvault open ~/notes
    mindvault open \"Release plan\"
    mindvault --vault ~/notes search release plan
    mindvault create \"Projects/New idea\" --content \"# New idea\"
    mindvault capture \"- [ ] call Sam\" --heading Inbox
    mindvault daily --json
    mindvault export \"Release plan\" --format html --output plan.html
    mindvault list --tag project --json | jq -r '.[].path'
    mindvault todo list Board.todo
    mindvault todo add Board.todo Todo \"Write the release notes\"
    mindvault todo done Board.todo \"Write the release notes\"
    mindvault todo template Sprint.todo Sprint
    mindvault todo import Board.todo --from trello trello.json
";

fn command_help(command: &str) -> &'static str {
    match command {
        "open" => {
            "\
mindvault open — open the MindVault app

USAGE:
    mindvault open [vault-dir | note] [--vault <path>] [--json]
    mindvault                        (bare: same as `open`)

With no target the app opens on the resolved vault (--vault,
$MINDVAULT_VAULT, a cwd containing .mindvault/, else the last
vault the app opened). A directory target opens that vault. A
note target (title, vault-relative path, alias, or an existing
.md file) opens that note. When MindVault is already running the
request is forwarded to it and its window is brought to front —
no second copy is started.

OPTIONS:
    --json         {opened, forwarded, vault, file}
    --vault <path> Vault directory
"
        }
        "search" => {
            "\\
mindvault search — ranked search over every note (and PDF) in the vault

USAGE:
    mindvault search <query...> [--limit <n>] [--json]

Ranked full-text search (BM25; title/tags/headings outweigh body),
over notes and extracted PDF text. The query uses Obsidian operators:
path: file: tag: line: section: task: task-todo: task-done: /regex/
-negation OR 'exact phrase' [property:value]. Unquoted words are
joined with spaces (implicit AND). Each result prints its
vault-relative path and a matching context line. Exits 1 when
nothing matches.

OPTIONS:
    --limit <n>    Maximum results (default 100; 0 = no limit)
    --json         [{path, title, rank, score, kind, snippet}]
    --vault <path> Vault directory
"
        }
        "create" => {
            "\\
mindvault create — create a new note

USAGE:
    mindvault create <title...> [--content <text>] [--folder <path>] [--json]

The title may contain folders (\"Projects/New idea\" creates
Projects/New idea.md); a trailing .md is optional. Refuses to
overwrite an existing note (exit 1). Without --content the note
starts as a plain heading. Prints the new note's vault-relative path.

OPTIONS:
    --content <text>  Note body, verbatim ('-' reads stdin)
    --folder <path>   Vault-relative folder to create the note in
    --json            {path, title, created}
    --vault <path>    Vault directory
"
        }
        "daily" => {
            "\\
mindvault daily — today's daily note

USAGE:
    mindvault daily [--date YYYY-MM-DD] [--json]

Creates the daily note when it does not exist yet, honouring the
vault's periodic-note configuration (.mindvault/state.json: folder,
filename format, template) and the legacy Daily/ folder rule.
Prints the note's vault-relative path.

OPTIONS:
    --date <date>  Daily note for another day (YYYY-MM-DD)
    --json         {path, date, created}
    --vault <path> Vault directory
"
        }
        "capture" => {
            "\\
mindvault capture — append text to a note

USAGE:
    mindvault capture <text...> [--heading <heading>] [--note <note>]
                      [--prepend] [--json]
    mindvault capture --inbox <text...> [--source <name>] [--json]
    mindvault capture --list [--json]

Without --note the text goes to today's daily note (created when
missing). With --note it goes to that note (title or path; created
when missing). --heading files it under that heading, creating the
heading at the end of the note when absent. Text '-' reads stdin.
The write is atomic and preserves frontmatter. Prints the target
note's vault-relative path.

OPTIONS:
    --heading <heading>  Heading to file under (e.g. Inbox or \"## Log\")
    --note <note>        Target note instead of today's daily note
    --prepend            Insert at the start (of the heading section)
    --inbox              Global capture: timestamped entry in Inbox.md
                         for triage (bind in OS shortcuts for a hotkey)
    --source <name>      Capture source tag with --inbox (default cli)
    --list               List untriaged Inbox.md entries
    --json               {path, heading, created}
    --vault <path>       Vault directory
"
        }
        "export" => {
            "\\
mindvault export — export one note

USAGE:
    mindvault export <note...> [--format md|html|pdf]
                     [--output <file>] [--force] [--json]

The note is named by title, vault-relative path or alias. The format
defaults to the --output extension, else md. Markdown and HTML go to
stdout unless --output is given ('--output -' also means stdout);
PDF is binary, so it writes ./<title>.pdf unless --output is given.
Refuses to overwrite an existing output without --force.

Markdown export is the file verbatim (frontmatter included). HTML
is a standalone page (frontmatter dropped, [[wikilinks]] become
links to <note>.html). PDF uses the same markdown2pdf engine as the
app's export dialog with its default style.

OPTIONS:
    --format <fmt>   md, html or pdf
    --output <file>  Output file ('-' = stdout, md/html only)
    --force          Overwrite an existing output file
    --json           {path, format, source} (file output only)
    --vault <path>   Vault directory
"
        }
        "list" => {
            "\\
mindvault list — list notes in the vault

USAGE:
    mindvault list [--tag <tag>] [--json]

Prints vault-relative paths, sorted. --tag filters to notes carrying
the tag (body #tags and frontmatter tags; '#project' also matches
nested '#project/sub').

OPTIONS:
    --tag <tag>    Only notes with this tag ('#' optional)
    --json         [{path, title, tags}]
    --vault <path> Vault directory
"
        }
        "tags" => {
            "\\
mindvault tags — every tag in the vault with its note count

USAGE:
    mindvault tags [--json]

Sorted by count (descending), then name. Counts are notes carrying
the tag, from body #tags and frontmatter tags combined.

OPTIONS:
    --json         [{tag, count}]
    --vault <path> Vault directory
"
        }
        "backlinks" => {
            "\\
mindvault backlinks — notes linking to a note

USAGE:
    mindvault backlinks <note...> [--json]

The note is named by title, vault-relative path or alias. Wikilinks
and markdown links both count. Links to a note that does not exist
yet are still reported (with a note on stderr); exit 1 when the
note does not exist and nothing links to it.

OPTIONS:
    --json         [{path, title}]
    --vault <path> Vault directory
"
        }
        "stats" => {
            "\\
mindvault stats — vault totals

USAGE:
    mindvault stats [--json]

Notes, distinct tags, outgoing links and body words across the vault.

OPTIONS:
    --json         {vault, notes, tags, links, words}
    --vault <path> Vault directory
"
        }
        "mobile" => {
            "\\
mindvault mobile — serve the mobile companion PWA on your LAN

USAGE:
    mindvault mobile [--port <n>] [--bind <addr>] [--token <token>]

Serves a responsive, installable web app (not a native iOS/Android
app — see context/mobile.md for why) for reading, searching and
capturing notes from your phone. Captures land as new notes in
Inbox/; the desktop app's watcher picks them up like any external
edit. Open the printed URL (it carries the pairing token) on your
phone, then 'Add to Home Screen' to install it.

Plain HTTP: use on your own Wi-Fi or Tailscale only. Never
port-forward this to the internet.

OPTIONS:
    --port <n>     Port (default 8787)
    --bind <addr>  Bind address (default 0.0.0.0; use 127.0.0.1 to
                   keep it on this computer only)
    --token <t>    Pairing token (default: random per run)
    --vault <path> Vault directory
"
        }
        "publish" => {
            "\\
mindvault publish — publish a deployable static site

    mindvault publish [note...] [--output <dir>] [--folder <rel>]
                      [--theme auto|light|dark] [--title <text>]
                      [--only-published] [--force] [--preview] [--json]

With no notes and no --folder the whole vault is published.
Positional notes (titles or vault-relative paths) publish just
those; --folder publishes one folder. Notes with `publish: false`
frontmatter are always excluded; --only-published requires
`publish: true`. The output folder holds HTML pages with resolved
wikilinks, backlinks, graph.html, search-index.json + search.js,
style.css and theme.js — serve it with any static host.

Refuses a non-empty --output without --force. --preview serves the
result on 127.0.0.1 and blocks until interrupted.

    --output <dir>    Output folder (default ./mindvault-site)
    --folder <rel>    Publish only this vault folder
    --theme <name>    auto (default), light or dark
    --title <text>    Site title (default: vault folder name)
    --only-published  Only notes with `publish: true`
    --force           Write into a non-empty output folder
    --preview         Serve locally after publishing (blocks)
    --port <n>        Preview port (default: any free port)
    --json            {output, pages, edges, skipped, unresolved_links}
    --vault <path>    Vault directory
"
        }
        "todo" => {
            "\\
mindvault todo — inspect and edit a .todo board file

USAGE:
    mindvault todo list <file> [--json]
    mindvault todo new <file> [title...] [--json]
    mindvault todo template [<file> <name...>] [--force] [--json]
    mindvault todo import <file> --from trello|obsidian <source>
                          [--force] [--json]
    mindvault todo add <file> <column> <title...> [--assignee <name>]
                       [--due YYYY-MM-DD] [--blocked-by <card>[,<card>]]
                       [--json]
    mindvault todo move <file> <card-id-or-title...> <column> [--json]
    mindvault todo done <file> <card-id-or-title...> [--json]
    mindvault todo export <file> [--md] [--output <file>] [--force]

The file is a path relative to the current directory (else to the
resolved vault). Columns and cards are named by id, exact title,
or unique substring; quote multi-word column names. 'done' moves
the card to the board's done column (Finished by default) and
stamps its completion time. 'export' prints the board as JSON
(the file format itself), or as markdown with --md. Writes are
atomic; unknown fields in the file are preserved.

'template' with no arguments lists the board templates (Sprint,
Personal, Content, Study, Bug triage); with a file and a template
name it creates that board. 'import' creates a board from a Trello
JSON export or an Obsidian Kanban markdown file ('-' reads stdin).
Both refuse to overwrite an existing board without --force. Card
listings show priority, due date, @assignee, #labels and any
still-open blockers.

OPTIONS:
    --from <src>   Import source format: trello or obsidian
    --assignee <n> Assignee for the added card
    --due <date>   Due date for the added card (YYYY-MM-DD)
    --blocked-by   Card(s) blocking the added card (id or title,
                   comma-separated)
    --md           Export as markdown instead of JSON
    --output <f>   Export to a file ('-' = stdout, the default)
    --force        Overwrite an existing --output/board file
    --json         Machine-readable result (list: the board JSON)
    --vault <path> Vault directory (fallback for relative files)
"
        }
        "uri" => {
            "\\
mindvault uri — mindvault:// URI scheme

    mindvault uri <mindvault://…> [--json]
    mindvault uri --register [--exec <gui-binary>]

Parses and validates a URI (open/search/daily/new, x-callback-url
spelling included) and prints the route; the GUI applies it when
the OS hands it the URI. --register writes the per-user Linux
.desktop entry (~/.local/share/applications/mindvault.desktop)
claiming x-scheme-handler/mindvault; run the printed xdg-mime
command to make it the default handler.

    --register       Install the Linux .desktop handler entry
    --exec <path>    GUI binary for the entry (default: markdown-editor)
    --json           Machine-readable parse result
"
        }
        _ => MAIN_HELP,
    }
}

// ---- tests ---------------------------------------------------------------------

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "mindvault-cli-test-{label}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, relative: &str, contents: &str) -> PathBuf {
            let path = self.0.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&path, contents).unwrap();
            path
        }

        fn read(&self, relative: &str) -> String {
            std::fs::read_to_string(self.0.join(relative)).unwrap()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn context(cwd: &Path) -> Context {
        Context {
            cwd: cwd.to_path_buf(),
            home: None,
            env_vault: None,
            now: NaiveDate::from_ymd_opt(2026, 12, 21)
                .unwrap()
                .and_hms_opt(9, 30, 0)
                .unwrap(),
            stdin: None,
            launcher: None,
            gui_exe: None,
        }
    }

    fn run_cli(context: &Context, args: &[&str]) -> (i32, String, String) {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let code = run_with(&args, context, &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    /// A small seeded vault used by most tests.
    fn seeded() -> TempDir {
        let vault = TempDir::new("vault");
        vault.write(
            "Release plan.md",
            "---\naliases: [Launch]\ntags: [project]\n---\n# Release plan\n\nShip the CLI. See [[Ideas]]. #project/cli\n",
        );
        vault.write(
            "Ideas.md",
            "# Ideas\n\n- A CLI for scripts\n- Links back to [[Release plan]]\n",
        );
        vault.write(
            "Projects/Notes.md",
            "# Notes\n\nUnrelated body about gardening. #hobby\n",
        );
        vault
    }

    #[test]
    fn help_version_and_usage_errors() {
        let dir = TempDir::new("help");
        let ctx = context(&dir.0);
        let (code, out, _) = run_cli(&ctx, &["--help"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("search <query>"), "{out}");
        let (code, out, _) = run_cli(&ctx, &["search", "--help"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("--limit"), "{out}");
        let (code, out, _) = run_cli(&ctx, &["help", "export"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("--format"), "{out}");
        let (code, out, _) = run_cli(&ctx, &["--version"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.starts_with("mindvault "), "{out}");
        let (code, out, _) = run_cli(&ctx, &["open", "--help"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("already running"), "{out}");
        assert_eq!(run_cli(&ctx, &["bogus"]).0, EXIT_USAGE);
        assert_eq!(run_cli(&ctx, &["search"]).0, EXIT_USAGE);
        assert_eq!(run_cli(&ctx, &["search", "x", "--bogus"]).0, EXIT_USAGE);
        assert_eq!(run_cli(&ctx, &["--vault"]).0, EXIT_USAGE);
    }

    #[test]
    fn open_bare_note_directory_and_errors() {
        use std::sync::{Arc, Mutex};
        let vault = seeded();
        std::fs::create_dir_all(vault.0.join(".mindvault")).unwrap();
        let captured: Arc<Mutex<Vec<LaunchRequest>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = captured.clone();
        let mut ctx = context(&vault.0);
        ctx.launcher = Some(Arc::new(move |request| {
            sink.lock().unwrap().push(request.clone());
            Ok(LaunchOutcome::Forwarded)
        }));
        let vault_canonical = std::fs::canonicalize(&vault.0).unwrap();

        // Bare `mindvault` opens the app on the cwd vault.
        let (code, out, _) = run_cli(&ctx, &[]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("already running"), "{out}");
        // Note by title, then by path; directory as vault.
        let (code, out, _) = run_cli(&ctx, &["open", "Release", "plan", "--json"]);
        assert_eq!(code, EXIT_OK, "{out}");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["forwarded"], true);
        assert_eq!(value["file"], "Release plan.md");
        assert_eq!(run_cli(&ctx, &["open", "Projects/Notes.md"]).0, EXIT_OK);
        assert_eq!(run_cli(&ctx, &["open", "Projects"]).0, EXIT_OK);
        // --vault before the subcommand is respected.
        let elsewhere = TempDir::new("open-elsewhere");
        let mut ctx_else = context(&elsewhere.0);
        ctx_else.launcher = ctx.launcher.clone();
        let (code, _, _) = run_cli(
            &ctx_else,
            &["--vault", &vault.0.display().to_string(), "open", "Ideas"],
        );
        assert_eq!(code, EXIT_OK);
        // An existing .md file path opens that note in its vault.
        let note = vault.0.join("Ideas.md");
        assert_eq!(
            run_cli(&ctx_else, &["open", &note.display().to_string()]).0,
            EXIT_OK
        );

        let requests = captured.lock().unwrap();
        assert_eq!(
            requests[0],
            LaunchRequest {
                vault: Some(vault_canonical.clone()),
                file: None
            }
        );
        assert_eq!(requests[1].file.as_deref(), Some("Release plan.md"));
        assert_eq!(
            requests[1].uri().as_deref(),
            Some(
                format!(
                    "mindvault://open?vault={}&file=Release%20plan.md",
                    crate::uri::percent_encode(&vault_canonical.display().to_string())
                )
                .as_str()
            )
        );
        assert_eq!(requests[2].file.as_deref(), Some("Projects/Notes.md"));
        assert_eq!(
            requests[3].vault,
            Some(std::fs::canonicalize(vault.0.join("Projects")).unwrap())
        );
        assert_eq!(requests[3].file, None);
        assert_eq!(requests[4].vault, Some(vault_canonical.clone()));
        assert_eq!(requests[4].file.as_deref(), Some("Ideas.md"));
        assert_eq!(requests[5].vault, Some(vault_canonical));
        assert_eq!(requests[5].file.as_deref(), Some("Ideas.md"));
        drop(requests);

        // Missing / ambiguous notes error without launching.
        let before = captured.lock().unwrap().len();
        assert_eq!(run_cli(&ctx, &["open", "Ghost"]).0, EXIT_ERROR);
        vault.write("Other/Ideas.md", "# Other ideas\n");
        assert_eq!(run_cli(&ctx, &["open", "Ideas"]).0, EXIT_ERROR);
        assert_eq!(captured.lock().unwrap().len(), before);

        // Help/version never launch.
        assert_eq!(run_cli(&ctx, &["--help"]).0, EXIT_OK);
        assert_eq!(run_cli(&ctx, &["--version"]).0, EXIT_OK);
        assert_eq!(captured.lock().unwrap().len(), before);
    }

    #[test]
    fn search_ranks_and_reports_no_matches() {
        let vault = seeded();
        let ctx = context(&vault.0);
        // Title match ranks ahead of the body match in Ideas.
        let (code, out, _) = run_cli(&ctx, &["search", "release"]);
        assert_eq!(code, EXIT_OK);
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].starts_with("Release plan.md"), "{out}");
        assert!(
            lines.iter().any(|line| line.starts_with("Ideas.md:")),
            "{out}"
        );
        // Multi-word query joins into one phrase; --json shape.
        let (code, out, _) = run_cli(&ctx, &["--json", "search", "Ship", "the", "CLI"]);
        assert_eq!(code, EXIT_OK);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value[0]["path"], "Release plan.md");
        assert_eq!(
            value[0]["snippet"],
            "Ship the CLI. See [[Ideas]]. #project/cli"
        );
        // Alias search finds the note.
        let (code, out, _) = run_cli(&ctx, &["search", "Launch"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("Release plan.md"), "{out}");
        // No matches: empty stdout, exit 1.
        let (code, out, _) = run_cli(&ctx, &["search", "nonexistent-term"]);
        assert_eq!(code, EXIT_ERROR);
        assert!(out.is_empty(), "{out}");
        // Limit truncates.
        let (_, out, _) = run_cli(&ctx, &["search", "e", "--limit", "1"]);
        assert_eq!(out.lines().count(), 1, "{out}");
        assert_eq!(
            run_cli(&ctx, &["search", "e", "--limit", "x"]).0,
            EXIT_USAGE
        );
    }

    #[test]
    fn create_makes_notes_and_refuses_overwrite() {
        let vault = seeded();
        let ctx = context(&vault.0);
        let (code, out, _) = run_cli(&ctx, &["create", "Projects/New idea"]);
        assert_eq!(code, EXIT_OK);
        assert_eq!(out.trim(), "Projects/New idea.md");
        assert_eq!(vault.read("Projects/New idea.md"), "# New idea\n\n");
        // Existing note: exit 1, file untouched.
        let (code, _, err) = run_cli(&ctx, &["create", "Ideas", "--content", "clobber"]);
        assert_eq!(code, EXIT_ERROR);
        assert!(err.contains("already exists"), "{err}");
        assert!(vault.read("Ideas.md").contains("A CLI for scripts"));
        // Content verbatim, trailing newline added; --folder + .md suffix.
        let (code, out, _) = run_cli(
            &ctx,
            &[
                "create",
                "Scratch.md",
                "--folder",
                "Inbox",
                "--content",
                "hello",
            ],
        );
        assert_eq!(code, EXIT_OK);
        assert_eq!(out.trim(), "Inbox/Scratch.md");
        assert_eq!(vault.read("Inbox/Scratch.md"), "hello\n");
        // stdin content, and a value that looks like a flag.
        let mut ctx_stdin = context(&vault.0);
        ctx_stdin.stdin = Some("from stdin\n".to_string());
        let (code, _, _) = run_cli(&ctx_stdin, &["create", "Piped", "--content", "-"]);
        assert_eq!(code, EXIT_OK);
        assert_eq!(vault.read("Piped.md"), "from stdin\n");
        let (code, _, _) = run_cli(&ctx, &["create", "Flaggy", "--content", "--json"]);
        assert_eq!(code, EXIT_OK);
        assert_eq!(vault.read("Flaggy.md"), "--json\n");
        // Escaping the vault is a usage error.
        assert_eq!(run_cli(&ctx, &["create", "../evil"]).0, EXIT_USAGE);
        assert_eq!(run_cli(&ctx, &["create"]).0, EXIT_USAGE);
    }

    #[test]
    fn daily_creates_once_and_honours_config_and_template() {
        let vault = seeded();
        let ctx = context(&vault.0);
        // No Daily/ folder, no config: root, ISO name.
        let (code, out, _) = run_cli(&ctx, &["daily", "--json"]);
        assert_eq!(code, EXIT_OK);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["path"], "2026-12-21.md");
        assert_eq!(value["created"], true);
        assert_eq!(vault.read("2026-12-21.md"), "# 2026-12-21\n\n");
        let (_, out, _) = run_cli(&ctx, &["daily", "--json"]);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["created"], false);
        assert_eq!(
            run_cli(&ctx, &["daily", "--date", "21-12-2026"]).0,
            EXIT_USAGE
        );

        // Legacy Daily/ folder is preferred when it exists.
        let vault = seeded();
        std::fs::create_dir_all(vault.0.join("Daily")).unwrap();
        let ctx = context(&vault.0);
        let (_, out, _) = run_cli(&ctx, &["daily"]);
        assert_eq!(out.trim(), "Daily/2026-12-21.md");

        // Configured folder/format/template from .mindvault/state.json.
        let vault = seeded();
        vault.write(
            ".mindvault/state.json",
            r#"{"periodic":{"daily":{"enabled":true,"folder":"Journal","format":"YYYY/MM/YYYY-MM-DD","template":"Daily"}}}"#,
        );
        vault.write(
            "Templates/Daily.md",
            "# {{title}}\n\nDate: {{date}}\n\n## Log\n",
        );
        let ctx = context(&vault.0);
        let (code, out, _) = run_cli(&ctx, &["daily"]);
        assert_eq!(code, EXIT_OK);
        assert_eq!(out.trim(), "Journal/2026/12/2026-12-21.md");
        assert_eq!(
            vault.read("Journal/2026/12/2026-12-21.md"),
            "# 2026-12-21\n\nDate: 2026-12-21\n\n## Log\n"
        );
    }

    #[test]
    fn capture_files_under_headings_and_preserves_frontmatter() {
        let vault = seeded();
        let ctx = context(&vault.0);
        // Default target: today's daily note, under a new heading.
        let (code, out, _) = run_cli(&ctx, &["capture", "- [ ] call Sam", "--heading", "Inbox"]);
        assert_eq!(code, EXIT_OK);
        assert_eq!(out.trim(), "2026-12-21.md");
        assert_eq!(
            vault.read("2026-12-21.md"),
            "# 2026-12-21\n\n## Inbox\n\n- [ ] call Sam\n"
        );
        // Second capture appends inside the same section.
        run_cli(&ctx, &["capture", "second", "--heading", "Inbox"]);
        assert_eq!(
            vault.read("2026-12-21.md"),
            "# 2026-12-21\n\n## Inbox\n\n- [ ] call Sam\n\nsecond\n"
        );
        // --note with frontmatter: properties survive byte-for-byte.
        let (code, out, _) = run_cli(
            &ctx,
            &[
                "capture",
                "captured thought",
                "--note",
                "Launch",
                "--prepend",
            ],
        );
        assert_eq!(code, EXIT_OK);
        assert_eq!(out.trim(), "Release plan.md");
        let contents = vault.read("Release plan.md");
        assert!(
            contents.starts_with("---\naliases: [Launch]\ntags: [project]\n---\n"),
            "{contents}"
        );
        assert!(contents.contains("captured thought"), "{contents}");
        // --note that does not exist creates it.
        let (code, out, _) = run_cli(&ctx, &["capture", "first entry", "--note", "Inbox"]);
        assert_eq!(code, EXIT_OK);
        assert_eq!(out.trim(), "Inbox.md");
        assert_eq!(vault.read("Inbox.md"), "# Inbox\n\nfirst entry\n");
        assert_eq!(run_cli(&ctx, &["capture"]).0, EXIT_USAGE);
        // Global capture: --inbox appends a timestamped triage
        // entry; --list shows untriaged entries.
        let (code, out, _) = run_cli(
            &ctx,
            &[
                "capture", "--inbox", "--source", "hotkey", "global", "thought",
            ],
        );
        assert_eq!(code, EXIT_OK);
        assert_eq!(out.trim(), "Inbox.md");
        let inbox = vault.read("Inbox.md");
        assert!(inbox.contains("mv-capture"), "{inbox}");
        assert!(inbox.contains("source=hotkey"), "{inbox}");
        assert!(inbox.contains("global thought"), "{inbox}");
        let (code, out, _) = run_cli(&ctx, &["capture", "--list"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("[hotkey] global thought"), "{out}");
    }

    #[test]
    fn list_tags_backlinks_stats() {
        let vault = seeded();
        let ctx = context(&vault.0);
        let (code, out, _) = run_cli(&ctx, &["list"]);
        assert_eq!(code, EXIT_OK);
        assert_eq!(
            out.lines().collect::<Vec<_>>(),
            vec!["Ideas.md", "Projects/Notes.md", "Release plan.md"]
        );
        // Nested tag matches its parent filter.
        let (_, out, _) = run_cli(&ctx, &["list", "--tag", "#project"]);
        assert_eq!(out.trim(), "Release plan.md");
        let (_, out, _) = run_cli(&ctx, &["list", "--tag", "hobby", "--json"]);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value[0]["path"], "Projects/Notes.md");
        assert_eq!(value[0]["tags"][0], "hobby");

        let (_, out, _) = run_cli(&ctx, &["tags", "--json"]);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        let tags: Vec<&str> = value
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["tag"].as_str().unwrap())
            .collect();
        assert!(tags.contains(&"project"), "{out}");
        assert!(tags.contains(&"project/cli"), "{out}");
        assert!(tags.contains(&"hobby"), "{out}");

        let (code, out, _) = run_cli(&ctx, &["backlinks", "Release plan"]);
        assert_eq!(code, EXIT_OK);
        assert_eq!(out.trim(), "Ideas.md");
        // Alias resolves to the same note.
        let (_, out, _) = run_cli(&ctx, &["backlinks", "Launch"]);
        assert_eq!(out.trim(), "Ideas.md");
        // Unresolved target with links: reported, exit 0.
        vault.write("Ref.md", "See [[Ghost note]].\n");
        let (code, out, err) = run_cli(&ctx, &["backlinks", "Ghost note"]);
        assert_eq!(code, EXIT_OK);
        assert_eq!(out.trim(), "Ref.md");
        assert!(err.contains("does not exist"), "{err}");
        // Unresolved and unlinked: exit 1.
        assert_eq!(run_cli(&ctx, &["backlinks", "Nothing"]).0, EXIT_ERROR);
        // Ambiguous title: exit 1 listing candidates; path disambiguates.
        vault.write("Other/Ideas.md", "# Other ideas\n");
        let (code, _, err) = run_cli(&ctx, &["backlinks", "Ideas"]);
        assert_eq!(code, EXIT_ERROR);
        assert!(err.contains("Other/Ideas.md"), "{err}");
        let (code, out, _) = run_cli(&ctx, &["backlinks", "Ideas.md"]);
        assert_eq!(code, EXIT_OK);
        assert_eq!(out.trim(), "Release plan.md");

        let (_, out, _) = run_cli(&ctx, &["stats", "--json"]);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["notes"], 5);
        assert!(value["links"].as_u64().unwrap() >= 3, "{out}");
    }

    #[test]
    fn export_md_html_pdf() {
        let vault = seeded();
        vault.write(
            "Rich.md",
            "---\ntitle: Rich\n---\n# Rich notes\n\nMath: 1 < 2 & 3 > 2. See [[Release plan|the plan]] and [[Ideas#Ideas]].\n\n- [x] done\n- [ ] todo\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```\n[[not a link]]\n```\n\n![[pic.png]]\n",
        );
        let ctx = context(&vault.0);
        // Markdown to stdout is verbatim, frontmatter included.
        let (code, out, _) = run_cli(&ctx, &["export", "Rich"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.starts_with("---\ntitle: Rich\n---\n"), "{out}");
        // HTML to stdout: standalone page, wikilinks rewritten, code
        // samples literal, text escaped, task list + table rendered.
        let (code, out, _) = run_cli(&ctx, &["export", "Rich", "--format", "html"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("<title>Rich</title>"), "{out}");
        assert!(out.contains("1 &lt; 2 &amp; 3 &gt; 2"), "{out}");
        assert!(out.contains("href=\"Release%20plan.html\""), "{out}");
        assert!(out.contains("href=\"Ideas.html#ideas\""), "{out}");
        assert!(out.contains("[[not a link]]"), "{out}");
        assert!(out.contains("type=\"checkbox\" disabled checked"), "{out}");
        assert!(out.contains("<table>"), "{out}");
        assert!(out.contains("<img src=\"pic.png\""), "{out}");
        assert!(!out.contains("title: Rich"), "frontmatter leaked: {out}");
        // HTML to a file; overwrite needs --force; format from extension.
        let (code, out, _) = run_cli(&ctx, &["export", "Rich", "--output", "out/rich.html"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("rich.html"), "{out}");
        assert!(vault.read("out/rich.html").contains("<h1>Rich notes</h1>"));
        assert_eq!(
            run_cli(&ctx, &["export", "Rich", "--output", "out/rich.html"]).0,
            EXIT_ERROR
        );
        assert_eq!(
            run_cli(
                &ctx,
                &["export", "Rich", "--output", "out/rich.html", "--force"]
            )
            .0,
            EXIT_OK
        );
        // PDF: default output ./<title>.pdf with real PDF bytes.
        let (code, out, _) = run_cli(&ctx, &["export", "Ideas", "--format", "pdf"]);
        assert_eq!(code, EXIT_OK, "{out}");
        let bytes = std::fs::read(vault.0.join("Ideas.pdf")).unwrap();
        assert!(
            bytes.starts_with(b"%PDF"),
            "not a PDF: {:?}",
            &bytes[..8.min(bytes.len())]
        );
        // Errors: missing note, bad format, PDF to stdout, json+stdout.
        assert_eq!(run_cli(&ctx, &["export", "Ghost"]).0, EXIT_ERROR);
        assert_eq!(
            run_cli(&ctx, &["export", "Rich", "--format", "docx"]).0,
            EXIT_USAGE
        );
        assert_eq!(
            run_cli(
                &ctx,
                &["export", "Rich", "--format", "pdf", "--output", "-"]
            )
            .0,
            EXIT_USAGE
        );
        assert_eq!(run_cli(&ctx, &["export", "Rich", "--json"]).0, EXIT_USAGE);
    }

    #[test]
    fn publish_and_uri_commands() {
        let vault = seeded();
        vault.write(
            "Blog/Post.md",
            "---\npublish: true\n---\n# Post\n\n[[Ideas]]\n",
        );
        vault.write("Blog/Draft.md", "---\npublish: false\n---\n# Draft\n");
        let ctx = context(&vault.0);
        // Whole vault: draft excluded, site artefacts present.
        let (code, out, _) = run_cli(&ctx, &["publish", "--output", "site", "--json"]);
        assert_eq!(code, EXIT_OK, "{out}");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["pages"], 4);
        assert_eq!(value["skipped"], 1);
        for name in [
            "index.html",
            "graph.html",
            "search.js",
            "search-index.json",
            "style.css",
            "Blog/Post.html",
        ] {
            assert!(vault.0.join("site").join(name).is_file(), "missing {name}");
        }
        assert!(!vault.0.join("site/Blog/Draft.html").exists());
        // Non-empty output needs --force; folder scope works with it.
        assert_eq!(
            run_cli(&ctx, &["publish", "--output", "site"]).0,
            EXIT_ERROR
        );
        let (code, out, _) = run_cli(
            &ctx,
            &[
                "publish", "--folder", "Blog", "--output", "site", "--force", "--theme", "dark",
                "--json",
            ],
        );
        assert_eq!(code, EXIT_OK, "{out}");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["pages"], 1);
        let post = std::fs::read_to_string(vault.0.join("site/Blog/Post.html")).unwrap();
        assert!(post.contains("data-theme=\"dark\""), "{post}");
        // Selected notes + bad theme + missing note.
        let (code, _, _) = run_cli(&ctx, &["publish", "Ideas", "--output", "picked"]);
        assert_eq!(code, EXIT_OK);
        assert!(vault.0.join("picked/Ideas.html").is_file());
        assert_eq!(
            run_cli(&ctx, &["publish", "--theme", "neon", "--output", "x"]).0,
            EXIT_USAGE
        );
        assert_eq!(
            run_cli(&ctx, &["publish", "Ghost", "--output", "y"]).0,
            EXIT_ERROR
        );

        // URI parse + register (no vault needed).
        let home = TempDir::new("uri-home");
        let mut ctx = context(&vault.0);
        ctx.home = Some(home.0.clone());
        let (code, out, _) = run_cli(
            &ctx,
            &[
                "uri",
                "mindvault://open?vault=V&file=Ideas&heading=Top",
                "--json",
            ],
        );
        assert_eq!(code, EXIT_OK, "{out}");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["action"], "open");
        assert_eq!(value["detail"]["file"], "Ideas");
        assert_eq!(run_cli(&ctx, &["uri", "mindvault://bogus"]).0, EXIT_USAGE);
        let (code, out, _) = run_cli(&ctx, &["uri", "--register", "--exec", "/opt/mindvault"]);
        assert_eq!(code, EXIT_OK, "{out}");
        let entry = home.read(".local/share/applications/mindvault.desktop");
        assert!(entry.contains("x-scheme-handler/mindvault"), "{entry}");
        assert!(entry.contains("Exec=/opt/mindvault %u"), "{entry}");
    }

    #[test]
    fn vault_resolution_order() {
        let vault = seeded();
        let elsewhere = TempDir::new("elsewhere");
        let home = TempDir::new("home");
        // Explicit --vault (relative to cwd) wins.
        let mut ctx = context(&elsewhere.0);
        let relative = pathdiff(&elsewhere.0, &vault.0);
        let (code, out, _) = run_cli(&ctx, &["--vault", &relative, "list"]);
        assert_eq!(code, EXIT_OK, "{out}");
        assert!(out.contains("Ideas.md"), "{out}");
        // --vault after the subcommand, =-form.
        let (code, _, _) = run_cli(&ctx, &["list", &format!("--vault={}", vault.0.display())]);
        assert_eq!(code, EXIT_OK);
        // Missing explicit vault is an error, not a silent fallback.
        assert_eq!(
            run_cli(&ctx, &["--vault", "/no/such/vault", "list"]).0,
            EXIT_ERROR
        );
        // $MINDVAULT_VAULT next.
        ctx.env_vault = Some(vault.0.clone());
        let (code, out, _) = run_cli(&ctx, &["list"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("Ideas.md"), "{out}");
        // Last opened vault from the global state file.
        ctx.env_vault = None;
        ctx.home = Some(home.0.clone());
        home.write(
            ".config/mindvault/state.json",
            &format!("{{\"vault_path\": {:?}}}", vault.0.display().to_string()),
        );
        let (code, out, _) = run_cli(&ctx, &["list"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("Ideas.md"), "{out}");
        // A cwd containing .mindvault/ beats the last vault.
        let local = seeded();
        std::fs::create_dir_all(local.0.join(".mindvault")).unwrap();
        local.write("Local only.md", "# Local\n");
        let mut ctx = context(&local.0);
        ctx.home = Some(home.0.clone());
        let (code, out, _) = run_cli(&ctx, &["list"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("Local only.md"), "{out}");
    }

    /// `to` relative to `from` for sibling temp dirs (test helper).
    fn pathdiff(_from: &Path, to: &Path) -> String {
        // Both temp dirs are siblings under the system temp dir.
        format!("../{}", to.file_name().unwrap().to_string_lossy())
    }

    #[test]
    fn wikilink_rewriting() {
        let source = "See [[Note|alias]], [[Folder/Note#Head Ing]], [[#Local]], ![[img.png]], `[[code]]`.\n\n```\n[[fenced]]\n```\n";
        let html = rewrite_wikilinks(source, WikilinkStyle::HtmlLinks);
        assert!(html.contains("[alias](Note.html)"), "{html}");
        assert!(html.contains("[Note](Folder/Note.html#head-ing)"), "{html}");
        assert!(html.contains("[Local](#local)"), "{html}");
        assert!(html.contains("![img.png](img.png)"), "{html}");
        assert!(html.contains("`[[code]]`"), "{html}");
        assert!(html.contains("[[fenced]]"), "{html}");
        let plain = rewrite_wikilinks(source, WikilinkStyle::PlainText);
        assert!(plain.contains("See alias, Note, Local"), "{plain}");
        assert!(plain.contains("![img.png](img.png)"), "{plain}");
    }

    #[test]
    fn todo_board_commands() {
        let dir = TempDir::new("todo");
        let ctx = context(&dir.0);
        // Help + usage errors.
        let (code, out, _) = run_cli(&ctx, &["todo", "--help"]);
        assert_eq!(code, EXIT_OK);
        assert!(out.contains("todo add"), "{out}");
        assert_eq!(run_cli(&ctx, &["todo"]).0, EXIT_USAGE);
        assert_eq!(run_cli(&ctx, &["todo", "bogus", "x.todo"]).0, EXIT_USAGE);
        assert_eq!(
            run_cli(&ctx, &["todo", "list", "missing.todo"]).0,
            EXIT_ERROR
        );

        // new -> add -> list -> move -> done -> export, end to end.
        let (code, out, _) = run_cli(&ctx, &["todo", "new", "Board.todo", "My", "board"]);
        assert_eq!(code, EXIT_OK, "{out}");
        assert_eq!(run_cli(&ctx, &["todo", "new", "Board.todo"]).0, EXIT_ERROR);
        let (code, out, _) = run_cli(
            &ctx,
            &[
                "todo",
                "add",
                "Board.todo",
                "Todo",
                "Write",
                "release",
                "notes",
                "--json",
            ],
        );
        assert_eq!(code, EXIT_OK, "{out}");
        let added: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(added["title"], "Write release notes");
        assert_eq!(added["column"], "Todo");
        let card_id = added["id"].as_str().unwrap().to_string();
        assert_eq!(
            run_cli(&ctx, &["todo", "add", "Board.todo", "Nope", "X"]).0,
            EXIT_ERROR
        );

        let (code, out, _) = run_cli(&ctx, &["todo", "list", "Board.todo"]);
        assert_eq!(code, EXIT_OK, "{out}");
        assert!(out.contains("My board"), "{out}");
        assert!(out.contains("Write release notes"), "{out}");
        let (code, out, _) = run_cli(&ctx, &["todo", "list", "Board.todo", "--json"]);
        assert_eq!(code, EXIT_OK, "{out}");
        let board: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(board["version"], 1);
        assert_eq!(board["cards"][0]["id"], card_id);

        // Move by (substring) title to a multi-word column, then done by id.
        let (code, out, _) = run_cli(
            &ctx,
            &["todo", "move", "Board.todo", "release", "In Progress"],
        );
        assert_eq!(code, EXIT_OK, "{out}");
        assert!(out.contains("In Progress"), "{out}");
        let (code, out, _) = run_cli(&ctx, &["todo", "done", "Board.todo", &card_id, "--json"]);
        assert_eq!(code, EXIT_OK, "{out}");
        let done: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(done["column"], "Finished");
        assert!(done["completed"].is_string(), "{done}");
        // Done again is a no-op success.
        assert_eq!(
            run_cli(&ctx, &["todo", "done", "Board.todo", &card_id]).0,
            EXIT_OK
        );
        assert_eq!(
            run_cli(&ctx, &["todo", "done", "Board.todo", "ghost"]).0,
            EXIT_ERROR
        );

        // Export JSON (default) and markdown; --output refuses clobber.
        let (code, out, _) = run_cli(&ctx, &["todo", "export", "Board.todo"]);
        assert_eq!(code, EXIT_OK, "{out}");
        assert!(out.contains("\"version\": 1"), "{out}");
        let (code, out, _) = run_cli(&ctx, &["todo", "export", "Board.todo", "--md"]);
        assert_eq!(code, EXIT_OK, "{out}");
        assert!(out.contains("# My board"), "{out}");
        assert!(out.contains("- [x] Write release notes"), "{out}");
        let (code, _, _) = run_cli(
            &ctx,
            &[
                "todo",
                "export",
                "Board.todo",
                "--md",
                "--output",
                "board.md",
            ],
        );
        assert_eq!(code, EXIT_OK);
        assert!(dir.read("board.md").contains("Write release notes"));
        assert_eq!(
            run_cli(
                &ctx,
                &["todo", "export", "Board.todo", "--output", "board.md"]
            )
            .0,
            EXIT_ERROR
        );

        // Corrupt board: clear runtime error, file untouched.
        dir.write("Broken.todo", "{not json");
        let (code, _, err) = run_cli(&ctx, &["todo", "list", "Broken.todo"]);
        assert_eq!(code, EXIT_ERROR);
        assert!(err.contains("invalid JSON"), "{err}");
        assert_eq!(dir.read("Broken.todo"), "{not json");
    }

    #[test]
    fn todo_empty_auto_inits_and_create_name_is_board() {
        let dir = TempDir::new("todo-empty");
        let ctx = context(&dir.0);
        // External empty/whitespace .todo: opening (list)
        // auto-initialises basic JSON with 3 columns on disk.
        dir.write("Empty.todo", "");
        dir.write("Space.TODO", "  \n\t");
        for name in ["Empty.todo", "Space.TODO"] {
            let (code, out, err) = run_cli(&ctx, &["todo", "list", name, "--json"]);
            assert_eq!(code, EXIT_OK, "{err}");
            let board: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(board["version"], 1);
            assert_eq!(board["columns"].as_array().unwrap().len(), 3);
            let on_disk: serde_json::Value = serde_json::from_str(&dir.read(name)).unwrap();
            assert_eq!(on_disk["columns"].as_array().unwrap().len(), 3);
        }
        // `create name.todo` makes a board, never name.todo.md.
        let (code, out, err) = run_cli(&ctx, &["create", "Release.TODO", "--json"]);
        assert_eq!(code, EXIT_OK, "{err}");
        assert!(out.contains("Release.TODO"), "{out}");
        assert!(!dir.0.join("Release.TODO.md").exists());
        let board: serde_json::Value = serde_json::from_str(&dir.read("Release.TODO")).unwrap();
        assert_eq!(board["title"], "Release");
        assert_eq!(board["columns"].as_array().unwrap().len(), 3);
        // Capture into a board is refused, not written as markdown.
        assert_eq!(
            run_cli(&ctx, &["capture", "--note", "Release.TODO", "hi"]).0,
            EXIT_USAGE
        );
    }

    #[test]
    fn todo_template_import_and_card_meta() {
        let dir = TempDir::new("todo-v2");
        let ctx = context(&dir.0);

        // Bare `template` lists; unknown / incomplete is usage.
        let (code, out, _) = run_cli(&ctx, &["todo", "template"]);
        assert_eq!(code, EXIT_OK, "{out}");
        assert!(out.contains("Sprint"), "{out}");
        assert!(out.contains("Bug triage"), "{out}");
        let (code, out, _) = run_cli(&ctx, &["todo", "template", "--json"]);
        assert_eq!(code, EXIT_OK, "{out}");
        let templates: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(templates.as_array().unwrap().len(), 5);
        assert_eq!(run_cli(&ctx, &["todo", "template", "X.todo"]).0, EXIT_USAGE);
        let (code, _, err) = run_cli(&ctx, &["todo", "template", "X.todo", "Nope"]);
        assert_eq!(code, EXIT_USAGE);
        assert!(err.contains("Sprint"), "{err}");
        assert!(!dir.0.join("X.todo").exists());

        // Template creates the board (name case-insensitive,
        // multi-word names joined); clobber refused, --force ok.
        let (code, out, err) = run_cli(
            &ctx,
            &["todo", "template", "Sprint.todo", "sprint", "--json"],
        );
        assert_eq!(code, EXIT_OK, "{err}");
        let created: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(created["template"], "Sprint");
        assert_eq!(created["title"], "Sprint");
        assert_eq!(created["columns"][0], "Backlog");
        let board: serde_json::Value = serde_json::from_str(&dir.read("Sprint.todo")).unwrap();
        assert_eq!(board["columns"].as_array().unwrap().len(), 4);
        assert!(board["columns"][1]["wip_limit"].is_number(), "{board}");
        assert_eq!(
            run_cli(&ctx, &["todo", "template", "Sprint.todo", "Personal"]).0,
            EXIT_ERROR
        );
        let (code, out, _) = run_cli(&ctx, &["todo", "template", "Bugs.todo", "Bug", "triage"]);
        assert_eq!(code, EXIT_OK, "{out}");
        assert!(out.contains("from template Bug triage"), "{out}");
        let (code, _, _) = run_cli(
            &ctx,
            &["todo", "template", "Sprint.todo", "Personal", "--force"],
        );
        assert_eq!(code, EXIT_OK);
        let board: serde_json::Value = serde_json::from_str(&dir.read("Sprint.todo")).unwrap();
        assert_eq!(board["columns"][0]["title"], "Today");

        // Trello import: lists/cards/labels/due/member carried over.
        dir.write(
            "trello.json",
            r#"{"name":"Roadmap","lists":[{"id":"l1","name":"Todo"},{"id":"l2","name":"Done"}],
                "members":[{"id":"m1","fullName":"MD Rahman"}],
                "cards":[{"idList":"l1","name":"Ship it","desc":"notes",
                           "due":"2027-01-05T00:00:00.000Z",
                           "labels":[{"name":"release"}],"idMembers":["m1"]}]}"#,
        );
        assert_eq!(
            run_cli(&ctx, &["todo", "import", "T.todo", "trello.json"]).0,
            EXIT_USAGE
        );
        assert_eq!(
            run_cli(
                &ctx,
                &["todo", "import", "T.todo", "--from", "asana", "trello.json"]
            )
            .0,
            EXIT_USAGE
        );
        assert_eq!(
            run_cli(
                &ctx,
                &[
                    "todo",
                    "import",
                    "T.todo",
                    "--from",
                    "trello",
                    "missing.json"
                ]
            )
            .0,
            EXIT_ERROR
        );
        let (code, out, err) = run_cli(
            &ctx,
            &[
                "todo",
                "import",
                "T.todo",
                "--from",
                "trello",
                "trello.json",
                "--json",
            ],
        );
        assert_eq!(code, EXIT_OK, "{err}");
        let imported: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(imported["from"], "trello");
        assert_eq!(imported["title"], "Roadmap");
        assert_eq!(imported["cards"], 1);
        assert_eq!(
            run_cli(
                &ctx,
                &[
                    "todo",
                    "import",
                    "T.todo",
                    "--from",
                    "trello",
                    "trello.json"
                ]
            )
            .0,
            EXIT_ERROR
        );
        let (code, out, _) = run_cli(&ctx, &["todo", "list", "T.todo"]);
        assert_eq!(code, EXIT_OK, "{out}");
        assert!(out.contains("Ship it"), "{out}");
        assert!(out.contains("due 2027-01-05"), "{out}");
        assert!(out.contains("@MD Rahman"), "{out}");
        assert!(out.contains("#release"), "{out}");

        // Obsidian Kanban import; bad source leaves no board behind.
        dir.write(
            "kanban.md",
            "## Todo\n\n- [ ] Write docs @{2027-01-06} #docs\n\n## Done\n\n- [x] Shipped\n",
        );
        let (code, out, err) = run_cli(
            &ctx,
            &[
                "todo",
                "import",
                "K.todo",
                "--from",
                "obsidian",
                "kanban.md",
            ],
        );
        assert_eq!(code, EXIT_OK, "{err}");
        assert!(out.contains("imported from obsidian"), "{out}");
        let board: serde_json::Value = serde_json::from_str(&dir.read("K.todo")).unwrap();
        assert_eq!(board["title"], "K");
        assert_eq!(board["cards"][0]["title"], "Write docs");
        assert_eq!(board["cards"][0]["due"], "2027-01-06");
        assert_eq!(board["cards"][0]["labels"][0], "docs");
        dir.write("bad.json", "{not json");
        assert_eq!(
            run_cli(
                &ctx,
                &["todo", "import", "Bad.todo", "--from", "trello", "bad.json"]
            )
            .0,
            EXIT_ERROR
        );
        assert!(!dir.0.join("Bad.todo").exists());

        // add --assignee/--due/--blocked-by: JSON + list meta,
        // invalid values rejected without adding the card.
        let (code, out, _) = run_cli(&ctx, &["todo", "new", "Meta.todo"]);
        assert_eq!(code, EXIT_OK, "{out}");
        let (code, out, err) = run_cli(
            &ctx,
            &["todo", "add", "Meta.todo", "Todo", "Blocker", "--json"],
        );
        assert_eq!(code, EXIT_OK, "{err}");
        let blocker: serde_json::Value = serde_json::from_str(&out).unwrap();
        let blocker_id = blocker["id"].as_str().unwrap().to_string();
        assert!(blocker["assignee"].is_null(), "{blocker}");
        assert_eq!(blocker["blocked_by"].as_array().unwrap().len(), 0);
        let (code, out, err) = run_cli(
            &ctx,
            &[
                "todo",
                "add",
                "Meta.todo",
                "Todo",
                "Dependent",
                "--assignee",
                "MD",
                "--due",
                "2027-01-07",
                "--blocked-by",
                &blocker_id,
                "--json",
            ],
        );
        assert_eq!(code, EXIT_OK, "{err}");
        let added: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(added["assignee"], "MD");
        assert_eq!(added["due"], "2027-01-07");
        assert_eq!(added["blocked_by"][0], blocker_id);
        let (code, out, _) = run_cli(&ctx, &["todo", "list", "Meta.todo"]);
        assert_eq!(code, EXIT_OK, "{out}");
        assert!(out.contains("Dependent due 2027-01-07 @MD"), "{out}");
        assert!(
            out.contains(&format!("blocked by [{blocker_id}] Blocker")),
            "{out}"
        );
        // Completing the blocker clears the blocked note.
        assert_eq!(
            run_cli(&ctx, &["todo", "done", "Meta.todo", &blocker_id]).0,
            EXIT_OK
        );
        let (_, out, _) = run_cli(&ctx, &["todo", "list", "Meta.todo"]);
        assert!(!out.contains("blocked by"), "{out}");
        assert_eq!(
            run_cli(
                &ctx,
                &[
                    "todo",
                    "add",
                    "Meta.todo",
                    "Todo",
                    "Bad due",
                    "--due",
                    "soon"
                ]
            )
            .0,
            EXIT_USAGE
        );
        assert_eq!(
            run_cli(
                &ctx,
                &[
                    "todo",
                    "add",
                    "Meta.todo",
                    "Todo",
                    "Ghost blocked",
                    "--blocked-by",
                    "ghost",
                ]
            )
            .0,
            EXIT_ERROR
        );
        let (_, out, _) = run_cli(&ctx, &["todo", "list", "Meta.todo"]);
        assert!(!out.contains("Bad due"), "{out}");
        assert!(!out.contains("Ghost blocked"), "{out}");
    }
}
