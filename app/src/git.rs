//! Git integration for vaults: status badges, file history, and the
//! source-control panel's backend (stage/unstage/discard, commit,
//! pull/push, branches, auto-commit).
//!
//! Deliberately the **git CLI**, not `git2`/libgit2: the existing
//! badges/history already shell out, so one mechanism serves all of
//! it; the CLI honours the user's own config, credential helpers,
//! SSH agent, hooks and signing exactly as their terminal does
//! (libgit2 would silently bypass most of that and is a heavy native
//! dependency to build on every platform); and porcelain v1 `-z` is a
//! stable, documented machine interface. The cost — a process spawn
//! per operation — is irrelevant at panel scale, and every call here
//! is non-interactive (`GIT_TERMINAL_PROMPT=0`, editor neutralised)
//! so nothing can hang waiting for a prompt the UI cannot show.
//! Nothing in this module ever force-pushes, hard-resets, or cleans:
//! destructive actions are single-file and confirmed by the caller.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitFileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflict,
    Ignored,
}

impl GitFileStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "U",
            Self::Conflict => "!",
            Self::Ignored => "I",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GitStatusMap {
    pub _root: Option<PathBuf>,
    /// Absolute path -> status.
    pub files: HashMap<PathBuf, GitFileStatus>,
    /// Folder -> most severe descendant status, precomputed at load:
    /// deriving it per painted folder row rescanned every changed
    /// file (O(folders x files) per frame on a dirty 5k-file vault).
    pub folders: HashMap<PathBuf, GitFileStatus>,
    /// Paths with a staged (index) change — the explorer badge shows
    /// a filled dot for these, hollow for worktree-only changes, so
    /// staged vs unstaged is distinguishable at a glance.
    pub staged: HashSet<PathBuf>,
    /// Folders containing a staged descendant (precomputed like
    /// `folders`).
    pub staged_folders: HashSet<PathBuf>,
    /// True when the status output exceeded `MAX_STATUS_ENTRIES` and
    /// badges past the cap were dropped (pathological dirty repo).
    pub truncated: bool,
}

/// Badge map cap: a repo with >100k changed/untracked files would
/// otherwise build an unbounded map on every refresh.
pub const MAX_STATUS_ENTRIES: usize = 100_000;

impl GitStatusMap {
    pub fn status_for_path(&self, path: &Path) -> Option<GitFileStatus> {
        self.files.get(path).copied()
    }

    /// Folder status is derived from descendants (most severe/visible wins).
    pub fn status_for_folder(&self, folder: &Path) -> Option<GitFileStatus> {
        self.folders.get(folder).copied()
    }

    pub fn is_staged(&self, path: &Path) -> bool {
        self.staged.contains(path)
    }

    pub fn folder_has_staged(&self, folder: &Path) -> bool {
        self.staged_folders.contains(folder)
    }

    fn rebuild_folders(&mut self) {
        self.folders.clear();
        self.staged_folders.clear();
        let root = self._root.clone();
        for path in &self.staged {
            let mut ancestor = path.parent();
            while let Some(dir) = ancestor {
                self.staged_folders.insert(dir.to_path_buf());
                if root.as_deref() == Some(dir) {
                    break;
                }
                ancestor = dir.parent();
            }
        }
        let root = self._root.clone();
        for (path, status) in &self.files {
            let mut ancestor = path.parent();
            while let Some(dir) = ancestor {
                let entry = self.folders.entry(dir.to_path_buf()).or_insert(*status);
                *entry = more_severe(*entry, *status);
                if root.as_deref() == Some(dir) {
                    break;
                }
                ancestor = dir.parent();
            }
        }
    }
}

pub fn repo_root(path: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if root.is_empty() {
        None
    } else {
        Some(PathBuf::from(root))
    }
}

pub fn load_status(vault: &Path) -> GitStatusMap {
    let Some(root) = repo_root(vault) else {
        return GitStatusMap::default();
    };

    // -z: NUL-separated, unquoted paths. The plain format C-quotes
    // paths with spaces/unicode ("\303\251.md"), which never matched
    // the real file, so those notes silently lost their git badge.
    let out = Command::new("git")
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
        .current_dir(&root)
        .output();
    let mut map = GitStatusMap {
        _root: Some(root.clone()),
        ..GitStatusMap::default()
    };
    let Ok(out) = out else {
        return map;
    };
    if !out.status.success() {
        return map;
    }
    let parsed = parse_status_z(&String::from_utf8_lossy(&out.stdout), &root);
    map.files = parsed.files;
    map.staged = parsed.staged;
    map.truncated = parsed.truncated;
    map.rebuild_folders();
    map
}

pub(crate) struct ParsedStatus {
    pub files: HashMap<PathBuf, GitFileStatus>,
    pub staged: HashSet<PathBuf>,
    pub truncated: bool,
}

/// Parse `git status --porcelain=v1 -z` output. Rename/copy entries are
/// followed by a second NUL field holding the *source* path. The X
/// column is the index (staged) state, Y the worktree state.
pub(crate) fn parse_status_z(text: &str, root: &Path) -> ParsedStatus {
    let mut files = HashMap::new();
    let mut staged = HashSet::new();
    let mut truncated = false;
    let mut fields = text.split('\0');
    while let Some(entry) = fields.next() {
        let bytes = entry.as_bytes();
        if bytes.len() < 4 {
            continue;
        }
        let (x, y) = (bytes[0] as char, bytes[1] as char);
        let path_part = &entry[3..];
        if x == 'R' || x == 'C' || y == 'R' || y == 'C' {
            let _source = fields.next();
        }
        if path_part.is_empty() {
            continue;
        }
        if let Some(status) = classify_status(x, y) {
            if files.len() >= MAX_STATUS_ENTRIES {
                truncated = true;
                continue;
            }
            let path = root.join(path_part);
            // Staged = index column carries a real change (not
            // untracked/ignored/conflict-only markers).
            if !matches!(x, ' ' | '?' | '!' | 'U') {
                staged.insert(path.clone());
            }
            files.insert(path, status);
        }
    }
    ParsedStatus {
        files,
        staged,
        truncated,
    }
}

/// Is `path` (a file or directory) inside a git work tree? Lets the
/// history pane explain a non-git vault instead of showing an empty
/// commit list. Background-thread use only (spawns git).
/// Whether note text carries git merge-conflict markers. Both fences
/// must appear at line starts, so prose quoting one marker (or a
/// `=======` heading underline) does not raise the banner.
pub fn has_conflict_markers(text: &str) -> bool {
    let mut open = false;
    for line in text.lines() {
        if line.starts_with("<<<<<<< ") || line == "<<<<<<<" {
            open = true;
        } else if open && (line.starts_with(">>>>>>> ") || line == ">>>>>>>") {
            return true;
        }
    }
    false
}

pub fn is_repo(path: &Path) -> bool {
    let dir = if path.is_dir() {
        path
    } else {
        match path.parent() {
            Some(parent) => parent,
            None => return false,
        }
    };
    repo_root(dir).is_some()
}

fn severity(status: GitFileStatus) -> u8 {
    match status {
        GitFileStatus::Conflict => 6,
        GitFileStatus::Modified => 5,
        GitFileStatus::Added => 4,
        GitFileStatus::Deleted => 3,
        GitFileStatus::Renamed => 2,
        GitFileStatus::Untracked => 1,
        GitFileStatus::Ignored => 0,
    }
}

fn more_severe(a: GitFileStatus, b: GitFileStatus) -> GitFileStatus {
    if severity(b) > severity(a) { b } else { a }
}

fn classify_status(x: char, y: char) -> Option<GitFileStatus> {
    if x == '?' && y == '?' {
        return Some(GitFileStatus::Untracked);
    }
    if x == '!' && y == '!' {
        return Some(GitFileStatus::Ignored);
    }
    if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
        return Some(GitFileStatus::Conflict);
    }
    if x == 'R' || y == 'R' {
        return Some(GitFileStatus::Renamed);
    }
    if x == 'A' || y == 'A' {
        return Some(GitFileStatus::Added);
    }
    if x == 'D' || y == 'D' {
        return Some(GitFileStatus::Deleted);
    }
    if x == 'M' || y == 'M' || x == 'T' || y == 'T' {
        return Some(GitFileStatus::Modified);
    }
    None
}

#[derive(Clone, Debug)]
pub struct FileCommit {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub date: String,
    pub summary: String,
}

pub fn file_history_count(path: &Path) -> Option<usize> {
    let dir = path.parent()?;
    // `git rev-list` has no --follow (it errors), so the count was
    // always None and the history header never knew the real total.
    // Count `git log --follow` hashes instead, matching file_history.
    let out = Command::new("git")
        .args(["log", "--follow", "--format=%H", "HEAD", "--"])
        .arg(path)
        .current_dir(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).lines().count())
}

pub fn file_history(path: &Path, limit: usize) -> Vec<FileCommit> {
    file_history_page(path, 0, limit)
}

/// One page of file history, newest first: `skip` commits past the
/// newest, then up to `limit`. Load-more in the history pane pages
/// with this instead of stopping at the first 200. `--follow` makes
/// each page re-walk from HEAD (measured ~0.3s at skip=4800 in a
/// 5k-commit repo) — acceptable on a background thread, and the
/// alternative (dropping --follow) loses rename history.
pub fn file_history_page(path: &Path, skip: usize, limit: usize) -> Vec<FileCommit> {
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let format = "%H%x1f%h%x1f%an%x1f%ad%x1f%s";
    let out = Command::new("git")
        .args([
            "log",
            "--follow",
            "--date=short",
            &format!("-n{}", limit.max(1)),
            &format!("--skip={skip}"),
            &format!("--pretty=format:{format}"),
            "--",
        ])
        .arg(path)
        .current_dir(dir)
        .output();
    let Ok(out) = out else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(5, '\x1f');
            Some(FileCommit {
                hash: parts.next()?.to_string(),
                short_hash: parts.next()?.to_string(),
                author: parts.next()?.to_string(),
                date: parts.next()?.to_string(),
                summary: parts.next()?.to_string(),
            })
        })
        .collect()
}

pub fn show_commit_file(path: &Path, commit: &str) -> Option<String> {
    let dir = path.parent()?;
    let root = repo_root(dir)?;
    let rel = path.strip_prefix(&root).ok()?;
    let spec = format!("{}:{}", commit, rel.to_string_lossy());
    let out = Command::new("git")
        .args(["show", &spec])
        .current_dir(&root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    // Uncapped on purpose: this is the history-restore source, and
    // truncating it would silently restore a partial note. Callers
    // that only display it cap via `cap_diff_text`/`cap_diff`.
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Bound a diff/snapshot string before it is parsed and painted, at
/// the panel's stricter `MAX_DIFF_BYTES` cap (the scenario audit's
/// 4MiB bound is superseded: `cap_diff` already cut displayed
/// history diffs to 512KiB, so one cap governs both paths). The
/// marker line is recognised by `diff_view::parse_unified_diff`, so
/// truncation is visible, never silent. Display only — never apply
/// this to text a restore will write back (see `show_commit_file`).
pub(crate) fn cap_diff_text(mut text: String) -> String {
    if text.len() > MAX_DIFF_BYTES {
        let mut end = MAX_DIFF_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\nmindvault: diff truncated\n");
    }
    text
}

pub fn show_commit_diff(path: &Path, commit: &str) -> Option<String> {
    let dir = path.parent()?;
    let root = repo_root(dir)?;
    let rel = path.strip_prefix(&root).ok()?;
    let out = Command::new("git")
        .args([
            "show",
            "--unified=5",
            "--format=",
            "--no-color",
            commit,
            "--",
        ])
        .arg(rel)
        .current_dir(&root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut text = cap_diff_text(String::from_utf8_lossy(&out.stdout).to_string());
    // A pathspec defeats git's rename detection: a pure rename shows
    // as a brand-new file. Ask diff-tree (no pathspec) whether this
    // commit renamed something onto this path, and say so.
    if let Some(from) = rename_source(&root, commit, rel) {
        // Re-run with both pathspecs: rename detection then fires and
        // a rename+edit shows the real edit, not the whole file added.
        if let Ok(out) = Command::new("git")
            .args([
                "show",
                "--unified=5",
                "--format=",
                "--no-color",
                "-M",
                commit,
                "--",
            ])
            .arg(&from)
            .arg(rel)
            .current_dir(&root)
            .output()
            && out.status.success()
        {
            text = cap_diff_text(String::from_utf8_lossy(&out.stdout).to_string());
        }
    }
    if text.trim().is_empty() {
        // First commit or no textual diff; fall back to file content.
        return show_commit_file(path, commit).map(|c| {
            format!(
                "(no diff output; showing file snapshot)\n\n{}",
                cap_diff_text(c)
            )
        });
    }
    Some(text)
}

// ---- source-control panel backend ------------------------------------------

/// When the vault commits itself. Opt-in, off by default, per vault
/// (persisted in `.mindvault/state.json` like the MCP switches): a
/// vault the user never opted in is never committed behind their back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoCommitMode {
    #[default]
    Off,
    /// A debounced commit shortly after a note save (see git_panel.rs).
    OnSave,
    /// A commit every `interval_minutes` while the vault is open.
    Interval,
}

impl AutoCommitMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::OnSave => "On save",
            Self::Interval => "Interval",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitAutoCommitSettings {
    #[serde(default)]
    pub mode: AutoCommitMode,
    /// Minutes between interval auto-commits (clamped 1..=1440).
    #[serde(default = "default_auto_commit_interval")]
    pub interval_minutes: u32,
}

fn default_auto_commit_interval() -> u32 {
    15
}

impl Default for GitAutoCommitSettings {
    fn default() -> Self {
        Self {
            mode: AutoCommitMode::Off,
            interval_minutes: default_auto_commit_interval(),
        }
    }
}

impl GitAutoCommitSettings {
    pub fn sanitized(mut self) -> Self {
        self.interval_minutes = self.interval_minutes.clamp(1, 1440);
        self
    }
}

/// Which list a panel row belongs to; also decides what its actions mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeSection {
    Conflicted,
    Staged,
    Unstaged,
    Untracked,
}

/// One changed path in the panel. `path` is repo-root-relative (the
/// form every git pathspec below wants); `display` is vault-relative
/// when the vault is a subdirectory of the repo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeEntry {
    pub path: String,
    pub display: String,
    /// Rename/copy source, when porcelain reported one.
    pub original: Option<String>,
    /// The porcelain code for this section (`M`, `A`, `D`, `R`, `?`, `U`…).
    pub code: char,
    pub status: GitFileStatus,
}

/// An in-progress multi-step operation, detected from `.git` state
/// files. The panel must say so honestly instead of pretending the
/// conflicted files are ordinary changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitOperation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    Bisect,
}

impl GitOperation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
            Self::Bisect => "bisect",
        }
    }

    fn abort_args(self) -> &'static [&'static str] {
        match self {
            Self::Merge => &["merge", "--abort"],
            Self::Rebase => &["rebase", "--abort"],
            Self::CherryPick => &["cherry-pick", "--abort"],
            Self::Revert => &["revert", "--abort"],
            Self::Bisect => &["bisect", "reset"],
        }
    }
}

/// Everything the panel paints, from one status pass. Entries are
/// scoped to the vault (a vault inside a larger repo only ever stages
/// or auto-commits its own subtree); branch/ahead/behind are the
/// repo's, because that is what pull/push act on.
#[derive(Clone, Debug)]
pub struct RepoSnapshot {
    pub root: PathBuf,
    /// Vault path relative to `root` (`""` when the vault is the root).
    pub vault_prefix: String,
    pub branch: Option<String>,
    pub detached: bool,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub conflicted: Vec<ChangeEntry>,
    pub staged: Vec<ChangeEntry>,
    pub unstaged: Vec<ChangeEntry>,
    pub untracked: Vec<ChangeEntry>,
    pub branches: Vec<String>,
    pub remotes: Vec<String>,
    pub operation: Option<GitOperation>,
    /// `"<short hash> <summary>"` of HEAD, `None` before the first commit.
    pub head_summary: Option<String>,
}

impl RepoSnapshot {
    pub fn is_clean(&self) -> bool {
        self.conflicted.is_empty()
            && self.staged.is_empty()
            && self.unstaged.is_empty()
            && self.untracked.is_empty()
    }

    pub fn change_count(&self) -> usize {
        self.conflicted.len() + self.staged.len() + self.unstaged.len() + self.untracked.len()
    }
}

/// Run git non-interactively in `dir`. Success returns trimmed stdout
/// (falling back to stderr, where pull/push put their report); failure
/// returns git's own message, trimmed and bounded, so the panel can
/// surface it verbatim instead of inventing a vaguer one.
fn run_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    run_git_paths(dir, args, &[])
}

fn run_git_paths(dir: &Path, args: &[&str], paths: &[String]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .args(paths)
        .current_dir(dir)
        // Never wait for a credential/editor prompt the UI cannot show.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "Git executable not found on PATH. Install git to use the Git panel.".to_string()
            } else {
                format!("Could not run git: {error}")
            }
        })?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(if stdout.is_empty() { stderr } else { stdout })
    } else {
        let message = if stderr.is_empty() { stdout } else { stderr };
        Err(bound_message(&message, args))
    }
}

fn bound_message(message: &str, args: &[&str]) -> String {
    let message = message.trim();
    if message.is_empty() {
        return format!("git {} failed", args.first().copied().unwrap_or(""));
    }
    // Keep the whole story for ordinary errors; only bound runaway
    // output (a hook spewing pages) so the banner stays paintable.
    const MAX: usize = 2000;
    if message.chars().count() <= MAX {
        message.to_string()
    } else {
        let kept: String = message.chars().take(MAX).collect();
        format!("{kept}…")
    }
}

/// The vault's repo snapshot, `Ok(None)` when the vault is not in a
/// git repository at all (the panel then offers to initialise one).
pub fn snapshot(vault: &Path) -> Result<Option<RepoSnapshot>, String> {
    // Distinguish "no git" from "not a repo": repo_root swallows both.
    run_git(vault, &["--version"])?;
    let Some(root) = repo_root(vault) else {
        return Ok(None);
    };
    let vault_prefix = vault
        .strip_prefix(&root)
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let scope: Vec<String> = if vault_prefix.is_empty() {
        vec![".".to_string()]
    } else {
        vec![vault_prefix.clone()]
    };
    let raw = run_git_paths(
        &root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--branch",
            "--untracked-files=all",
            "--",
        ],
        &scope,
    )?;
    // run_git trims; -z records are NUL-separated and trimming only
    // touches the outer ends, which are record boundaries.
    let mut snap = parse_panel_status_z(&raw, &vault_prefix);
    snap.root = root.clone();
    snap.vault_prefix = vault_prefix;
    snap.branches = run_git(
        &root,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .map(|text| {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default();
    snap.remotes = run_git(&root, &["remote"])
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    snap.head_summary = run_git(&root, &["log", "-1", "--pretty=format:%h %s"])
        .ok()
        .filter(|text| !text.is_empty());
    snap.operation = detect_operation(&root);
    Ok(Some(snap))
}

fn detect_operation(root: &Path) -> Option<GitOperation> {
    let git_dir = run_git(root, &["rev-parse", "--git-dir"]).ok()?;
    let git_dir = {
        let path = PathBuf::from(&git_dir);
        if path.is_absolute() {
            path
        } else {
            root.join(path)
        }
    };
    if git_dir.join("MERGE_HEAD").exists() {
        Some(GitOperation::Merge)
    } else if git_dir.join("rebase-merge").is_dir() || git_dir.join("rebase-apply").is_dir() {
        Some(GitOperation::Rebase)
    } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
        Some(GitOperation::CherryPick)
    } else if git_dir.join("REVERT_HEAD").exists() {
        Some(GitOperation::Revert)
    } else if git_dir.join("BISECT_LOG").exists() {
        Some(GitOperation::Bisect)
    } else {
        None
    }
}

/// Parse `git status --porcelain=v1 -z --branch` output. With `-z`,
/// rename/copy records carry the *new* path in the record and the
/// original as the following NUL-separated field (no ` -> `), and
/// paths are never quoted, so spaces/unicode survive intact.
fn parse_panel_status_z(raw: &str, vault_prefix: &str) -> RepoSnapshot {
    let mut snap = RepoSnapshot {
        root: PathBuf::new(),
        vault_prefix: String::new(),
        branch: None,
        detached: false,
        upstream: None,
        ahead: 0,
        behind: 0,
        conflicted: Vec::new(),
        staged: Vec::new(),
        unstaged: Vec::new(),
        untracked: Vec::new(),
        branches: Vec::new(),
        remotes: Vec::new(),
        operation: None,
        head_summary: None,
    };
    let display = |path: &str| -> String {
        if vault_prefix.is_empty() {
            path.to_string()
        } else {
            path.strip_prefix(vault_prefix)
                .and_then(|rest| rest.strip_prefix('/'))
                .unwrap_or(path)
                .to_string()
        }
    };
    let mut records = raw
        .split('\0')
        .filter(|record| !record.is_empty())
        .peekable();
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix("## ") {
            parse_branch_header(header, &mut snap);
            continue;
        }
        let bytes = record.as_bytes();
        if bytes.len() < 4 {
            continue;
        }
        let (x, y) = (bytes[0] as char, bytes[1] as char);
        let path = record[3..].to_string();
        // App-internal state (.mindvault/state.json, snapshots) is
        // rewritten on every layout change; listing it would keep
        // the panel permanently dirty and auto-commit would churn
        // on it. It is never the user's change to stage here.
        let shown = display(&path);
        if shown == ".mindvault" || shown.starts_with(".mindvault/") {
            if x == 'R' || x == 'C' || y == 'R' || y == 'C' {
                records.next();
            }
            continue;
        }
        // Rename/copy in either column: the next field is the source.
        let original = if x == 'R' || x == 'C' || y == 'R' || y == 'C' {
            records.next().map(str::to_string)
        } else {
            None
        };
        let entry = |code: char, status: GitFileStatus| ChangeEntry {
            display: display(&path),
            path: path.clone(),
            original: original.clone(),
            code,
            status,
        };
        if x == '?' && y == '?' {
            snap.untracked.push(entry('?', GitFileStatus::Untracked));
            continue;
        }
        if is_conflict(x, y) {
            snap.conflicted.push(entry('U', GitFileStatus::Conflict));
            continue;
        }
        if x != ' ' && x != '!' {
            if let Some(status) = classify_status(x, ' ') {
                snap.staged.push(entry(x, status));
            }
        }
        if y != ' ' && y != '!' {
            if let Some(status) = classify_status(' ', y) {
                snap.unstaged.push(entry(y, status));
            }
        }
    }
    for list in [
        &mut snap.conflicted,
        &mut snap.staged,
        &mut snap.unstaged,
        &mut snap.untracked,
    ] {
        list.sort_by(|a, b| a.display.cmp(&b.display));
    }
    snap
}

fn is_conflict(x: char, y: char) -> bool {
    x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D')
}

/// `main...origin/main [ahead 1, behind 2]`, `No commits yet on main`,
/// `HEAD (no branch)`.
fn parse_branch_header(header: &str, snap: &mut RepoSnapshot) {
    let header = header.trim();
    if let Some(branch) = header.strip_prefix("No commits yet on ") {
        snap.branch = Some(branch.trim().to_string());
        return;
    }
    if header.starts_with("HEAD") {
        snap.detached = true;
        return;
    }
    let (names, counts) = match header.split_once(" [") {
        Some((names, counts)) => (names, Some(counts.trim_end_matches(']'))),
        None => (header, None),
    };
    match names.split_once("...") {
        Some((branch, upstream)) => {
            snap.branch = Some(branch.to_string());
            snap.upstream = Some(upstream.to_string());
        }
        None => snap.branch = Some(names.to_string()),
    }
    if let Some(counts) = counts {
        for part in counts.split(", ") {
            if let Some(n) = part.strip_prefix("ahead ") {
                snap.ahead = n.trim().parse().unwrap_or(0);
            } else if let Some(n) = part.strip_prefix("behind ") {
                snap.behind = n.trim().parse().unwrap_or(0);
            } else if part == "gone" {
                // Upstream branch was deleted on the remote; say so by
                // dropping it, so Push re-creates tracking honestly.
                snap.upstream = None;
            }
        }
    }
}

fn paths_arg(paths: &[String]) -> Vec<String> {
    paths.to_vec()
}

pub fn stage(root: &Path, paths: &[String]) -> Result<String, String> {
    run_git_paths(root, &["add", "--"], &paths_arg(paths))
}

/// Stage every vault change (including deletions and untracked).
pub fn stage_all(root: &Path, vault_prefix: &str) -> Result<String, String> {
    let scope = if vault_prefix.is_empty() {
        "."
    } else {
        vault_prefix
    };
    let exclude = mindvault_exclude(vault_prefix);
    run_git(root, &["add", "-A", "--", scope, &exclude])
}

/// Pathspec excluding the app-internal `.mindvault/` directory.
fn mindvault_exclude(vault_prefix: &str) -> String {
    if vault_prefix.is_empty() {
        ":(exclude).mindvault".to_string()
    } else {
        format!(":(exclude){vault_prefix}/.mindvault")
    }
}

pub fn unstage(root: &Path, paths: &[String]) -> Result<String, String> {
    // `reset --` (not `restore --staged`) also works before the first
    // commit, when there is no HEAD to restore from.
    run_git_paths(root, &["reset", "-q", "--"], &paths_arg(paths))
}

pub fn unstage_all(root: &Path, vault_prefix: &str) -> Result<String, String> {
    let scope = if vault_prefix.is_empty() {
        "."
    } else {
        vault_prefix
    };
    run_git(root, &["reset", "-q", "--", scope])
}

/// Discard one file's changes. The caller confirms first: for an
/// untracked file this moves it to the OS trash, for a tracked file it restores the
/// committed/index version over the working copy. Single-file only —
/// there is deliberately no discard-everything.
pub fn discard(root: &Path, section: ChangeSection, entry: &ChangeEntry) -> Result<String, String> {
    match section {
        ChangeSection::Untracked => {
            // Data-safety guarantee: deletes go to the OS trash,
            // never a permanent delete (see context/data-safety.md).
            let file = root.join(&entry.path);
            crate::trash::move_to_trash(&file)
                .map_err(|error| format!("Could not trash {}: {error}", entry.display))?;
            Ok(format!("Moved untracked {} to the trash", entry.display))
        }
        ChangeSection::Staged => run_git(
            root,
            &["restore", "--staged", "--worktree", "--", &entry.path],
        ),
        ChangeSection::Unstaged | ChangeSection::Conflicted => {
            run_git(root, &["restore", "--worktree", "--", &entry.path])
        }
    }
}

pub fn commit(root: &Path, message: &str) -> Result<String, String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("Write a commit message first.".to_string());
    }
    run_git(root, &["commit", "-m", message])
}

/// Pull the current branch. Explicit `--no-rebase` (merge): without
/// it, a diverged pull on a machine with no `pull.rebase` config
/// fails outright ("Need to specify how to reconcile divergent
/// branches") instead of merging — found by the Wave 12 git-sync
/// tests. No force: a conflicting pull stops and git's message
/// (plus the conflict state on the next snapshot) is what the user
/// sees.
pub fn pull(root: &Path) -> Result<String, String> {
    run_git(root, &["pull", "--no-rebase", "--no-edit"])
}

/// Push the current branch. Never forced. With no upstream but an
/// `origin` remote, the first push sets tracking (`-u origin HEAD`)
/// so the panel is usable on a fresh clone/init; with no remote at
/// all git's own error says so.
pub fn push(snap: &RepoSnapshot) -> Result<String, String> {
    if snap.upstream.is_none() && snap.remotes.iter().any(|remote| remote == "origin") {
        run_git(&snap.root, &["push", "-u", "origin", "HEAD"])
    } else {
        run_git(&snap.root, &["push"])
    }
}

pub fn switch_branch(root: &Path, branch: &str) -> Result<String, String> {
    run_git(root, &["switch", branch])
}

pub fn create_branch(root: &Path, branch: &str) -> Result<String, String> {
    let branch = branch.trim();
    if branch.is_empty() {
        return Err("Name the new branch first.".to_string());
    }
    run_git(root, &["check-ref-format", "--branch", branch])
        .map_err(|_| format!("“{branch}” is not a valid branch name."))?;
    run_git(root, &["switch", "-c", branch])
}

pub fn init_repo(vault: &Path) -> Result<String, String> {
    run_git(vault, &["init"])
}

pub fn abort_operation(root: &Path, operation: GitOperation) -> Result<String, String> {
    run_git(root, operation.abort_args())
}

/// One auto-commit pass over the vault subtree. `Ok(None)` when there
/// was nothing to commit. Refuses — loudly, via the returned error —
/// during conflicts or an in-progress operation, and never touches
/// changes outside the vault or anything the user staged elsewhere:
/// the commit is pathspec-scoped to the vault.
pub fn auto_commit(vault: &Path, message: &str) -> Result<Option<String>, String> {
    let Some(snap) = snapshot(vault)? else {
        return Ok(None);
    };
    if let Some(operation) = snap.operation {
        return Err(format!(
            "Auto-commit paused: a {} is in progress. Finish or abort it in the Git panel.",
            operation.label()
        ));
    }
    if !snap.conflicted.is_empty() {
        return Err(
            "Auto-commit paused: unresolved conflicts. Resolve them in the Git panel.".to_string(),
        );
    }
    if snap.is_clean() {
        return Ok(None);
    }
    stage_all(&snap.root, &snap.vault_prefix)?;
    // Staging may have produced nothing (e.g. only ignored files).
    let scope = if snap.vault_prefix.is_empty() {
        ".".to_string()
    } else {
        snap.vault_prefix.clone()
    };
    let exclude = mindvault_exclude(&snap.vault_prefix);
    if run_git(
        &snap.root,
        &["diff", "--cached", "--quiet", "--", &scope, &exclude],
    )
    .is_ok()
    {
        return Ok(None);
    }
    let out = run_git(
        &snap.root,
        &["commit", "-m", message, "--", &scope, &exclude],
    )?;
    Ok(Some(out))
}

/// The auto-commit message: recognisable in `git log`, timestamped so
/// a run of them reads as the snapshot history it is.
pub fn auto_commit_message() -> String {
    format!(
        "MindVault auto-commit {}",
        chrono::Local::now().format("%Y-%m-%d %H:%M")
    )
}

/// Cap on diff text handed to the parser/renderer. A generated file
/// or a vendored blob can produce megabytes of diff; parsing and
/// painting all of it would freeze the pane for text nobody reads.
/// The cap is honest: callers prepend the returned notice so the
/// truncation is visible, never silent.
pub const MAX_DIFF_BYTES: usize = 512 * 1024;
pub const MAX_DIFF_LINES: usize = 20_000;

/// Truncate diff text to the caps above, on a line boundary.
/// Returns the (possibly truncated) text and a notice when cut.
pub fn cap_diff(text: &str) -> (String, Option<String>) {
    let total_lines = text.lines().count();
    if text.len() <= MAX_DIFF_BYTES && total_lines <= MAX_DIFF_LINES {
        return (text.to_string(), None);
    }
    let mut kept = String::new();
    for line in text.lines().take(MAX_DIFF_LINES) {
        if kept.len() + line.len() + 1 > MAX_DIFF_BYTES {
            break;
        }
        kept.push_str(line);
        kept.push('\n');
    }
    let kept_lines = kept.lines().count();
    (
        kept,
        Some(format!(
            "Diff truncated for performance: showing the first {kept_lines} of {total_lines} lines.              Open the file or use git in a terminal for the full diff."
        )),
    )
}

/// The working diff for one panel row: staged rows diff the index,
/// unstaged/conflicted rows diff the working tree, untracked rows
/// diff against /dev/null so a new file reads as all-additions.
/// Binary files yield git's "Binary files differ" line and no hunks;
/// the caller turns that into an honest notice.
pub fn working_diff(
    root: &Path,
    section: ChangeSection,
    entry: &ChangeEntry,
) -> Result<(String, Option<String>), String> {
    let args: Vec<&str> = match section {
        ChangeSection::Staged => vec!["diff", "--cached", "--no-color", "--", &entry.path],
        ChangeSection::Unstaged | ChangeSection::Conflicted => {
            vec!["diff", "--no-color", "--", &entry.path]
        }
        ChangeSection::Untracked => {
            vec![
                "diff",
                "--no-index",
                "--no-color",
                "--",
                "/dev/null",
                &entry.path,
            ]
        }
    };
    let out = Command::new("git")
        .args(&args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|error| format!("Could not run git: {error}"))?;
    // `diff --no-index` exits 1 when the files differ: that is the
    // success case here, not an error.
    let ok = out.status.success()
        || (section == ChangeSection::Untracked && out.status.code() == Some(1));
    if !ok {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(bound_message(&stderr, &args));
    }
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    Ok(cap_diff(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_markers_need_both_fences() {
        assert!(has_conflict_markers(
            "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> branch\n"
        ));
        assert!(!has_conflict_markers("<<<<<<< HEAD\nonly open\n"));
        assert!(!has_conflict_markers("Title\n=======\nprose\n"));
        assert!(!has_conflict_markers("a <<<<<<< b\n>>>>>>> c\n"));
    }

    #[test]
    fn branch_header_variants() {
        let mut snap = parse_panel_status_z("## main...origin/main [ahead 2, behind 3]\0", "");
        assert_eq!(snap.branch.as_deref(), Some("main"));
        assert_eq!(snap.upstream.as_deref(), Some("origin/main"));
        assert_eq!((snap.ahead, snap.behind), (2, 3));

        snap = parse_panel_status_z("## feature\0", "");
        assert_eq!(snap.branch.as_deref(), Some("feature"));
        assert_eq!(snap.upstream, None);

        snap = parse_panel_status_z("## No commits yet on main\0?? new.md\0", "");
        assert_eq!(snap.branch.as_deref(), Some("main"));
        assert_eq!(snap.untracked.len(), 1);

        snap = parse_panel_status_z("## HEAD (no branch)\0", "");
        assert!(snap.detached);
        assert_eq!(snap.branch, None);

        snap = parse_panel_status_z("## main...origin/main [gone]\0", "");
        assert_eq!(snap.upstream, None);
    }

    #[test]
    fn status_sections_and_renames() {
        // Staged+unstaged same file, rename with source record,
        // untracked with spaces, conflict, vault-subdir display paths.
        let raw = "## main\0MM vault/a.md\0R  vault/b.md\0vault/old b.md\0\
                   ?? vault/new note.md\0UU vault/clash.md\0 D vault/gone.md\0\
                   ?? vault/.mindvault/state.json\0";
        let snap = parse_panel_status_z(raw, "vault");
        assert_eq!(snap.staged.len(), 2);
        assert_eq!(snap.staged[0].display, "a.md");
        assert_eq!(snap.staged[1].display, "b.md");
        assert_eq!(snap.staged[1].original.as_deref(), Some("vault/old b.md"));
        assert_eq!(snap.unstaged.len(), 2);
        assert_eq!(snap.untracked[0].display, "new note.md");
        assert_eq!(snap.conflicted[0].display, "clash.md");
        assert_eq!(snap.change_count(), 6);
    }

    #[test]
    fn auto_commit_settings_default_off_and_clamp() {
        let settings = GitAutoCommitSettings::default();
        assert_eq!(settings.mode, AutoCommitMode::Off);
        assert_eq!(
            GitAutoCommitSettings {
                mode: AutoCommitMode::Interval,
                interval_minutes: 0
            }
            .sanitized()
            .interval_minutes,
            1
        );
        assert_eq!(
            GitAutoCommitSettings {
                mode: AutoCommitMode::Interval,
                interval_minutes: 99_999
            }
            .sanitized()
            .interval_minutes,
            1440
        );
    }

    #[test]
    fn cap_diff_truncates_honestly() {
        let small = "diff --git a/a b/a\n@@ -1 +1 @@\n-x\n+y\n";
        let (text, notice) = cap_diff(small);
        assert_eq!(text, small);
        assert!(notice.is_none());
        let huge = "+line\n".repeat(MAX_DIFF_LINES + 5);
        let (text, notice) = cap_diff(&huge);
        assert_eq!(text.lines().count(), MAX_DIFF_LINES);
        assert!(notice.expect("notice").contains("truncated"));
    }

    /// End-to-end against a real repo in a temp dir: init, stage,
    /// unstage, commit, branch, discard, untracked delete, auto-commit.
    #[test]
    fn repo_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "mindvault-git-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp vault");
        let result = (|| -> Result<(), String> {
            init_repo(&dir)?;
            run_git(&dir, &["config", "user.email", "test@example.com"])?;
            run_git(&dir, &["config", "user.name", "MindVault Test"])?;
            std::fs::write(dir.join("a.md"), "one\n").map_err(|e| e.to_string())?;
            std::fs::write(dir.join("b.md"), "two\n").map_err(|e| e.to_string())?;

            let snap = snapshot(&dir)?.ok_or("repo expected")?;
            assert_eq!(snap.untracked.len(), 2);

            stage(&snap.root, &["a.md".to_string()])?;
            let snap = snapshot(&dir)?.ok_or("repo expected")?;
            assert_eq!(snap.staged.len(), 1);
            unstage(&snap.root, &["a.md".to_string()])?;
            let snap = snapshot(&dir)?.ok_or("repo expected")?;
            assert_eq!(snap.staged.len(), 0);

            stage_all(&snap.root, &snap.vault_prefix)?;
            commit(&snap.root, "initial")?;
            let snap = snapshot(&dir)?.ok_or("repo expected")?;
            assert!(snap.is_clean());
            assert!(
                snap.head_summary
                    .as_deref()
                    .unwrap_or("")
                    .contains("initial")
            );

            // Modify + discard restores the committed content.
            std::fs::write(dir.join("a.md"), "changed\n").map_err(|e| e.to_string())?;
            std::fs::write(dir.join("c.md"), "new\n").map_err(|e| e.to_string())?;
            let snap = snapshot(&dir)?.ok_or("repo expected")?;
            assert_eq!(snap.unstaged.len(), 1);
            assert_eq!(snap.untracked.len(), 1);
            discard(&snap.root, ChangeSection::Unstaged, &snap.unstaged[0])?;
            discard(&snap.root, ChangeSection::Untracked, &snap.untracked[0])?;
            assert_eq!(
                std::fs::read_to_string(dir.join("a.md")).map_err(|e| e.to_string())?,
                "one\n"
            );
            assert!(!dir.join("c.md").exists());

            // Branch create + switch back.
            let first_branch = snap.branch.clone().ok_or("branch expected")?;
            create_branch(&snap.root, "feature/x")?;
            let snap = snapshot(&dir)?.ok_or("repo expected")?;
            assert_eq!(snap.branch.as_deref(), Some("feature/x"));
            switch_branch(&snap.root, &first_branch)?;

            // Auto-commit commits the vault subtree, then is a no-op.
            std::fs::write(dir.join("a.md"), "auto\n").map_err(|e| e.to_string())?;
            assert!(auto_commit(&dir, "auto test")?.is_some());
            assert!(auto_commit(&dir, "auto test")?.is_none());
            let snap = snapshot(&dir)?.ok_or("repo expected")?;
            assert!(snap.is_clean());
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.expect("repo round trip");
    }

    #[test]
    fn status_z_handles_unicode_and_renames() {
        let root = Path::new("/vault");
        let text = " M café 🚀.md\0R  new name.md\0old name.md\0?? untracked.md\0UU clash.md\0";
        let parsed = parse_status_z(text, root);
        let files = &parsed.files;
        // " M" is worktree-only, "R " is staged, "UU" is neither.
        assert!(!parsed.staged.contains(&root.join("café 🚀.md")));
        assert!(parsed.staged.contains(&root.join("new name.md")));
        assert!(!parsed.staged.contains(&root.join("clash.md")));
        assert!(!parsed.truncated);
        assert_eq!(
            files.get(&root.join("café 🚀.md")),
            Some(&GitFileStatus::Modified)
        );
        assert_eq!(
            files.get(&root.join("new name.md")),
            Some(&GitFileStatus::Renamed)
        );
        assert!(!files.contains_key(&root.join("old name.md")));
        assert_eq!(
            files.get(&root.join("untracked.md")),
            Some(&GitFileStatus::Untracked)
        );
        assert_eq!(
            files.get(&root.join("clash.md")),
            Some(&GitFileStatus::Conflict)
        );
    }

    #[test]
    fn history_pages_beyond_first_page_and_is_repo() {
        let dir = std::env::temp_dir().join(format!(
            "mindvault-git-page-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp vault");
        let result = (|| -> Result<(), String> {
            assert!(!is_repo(&dir.join("a.md")));
            init_repo(&dir)?;
            run_git(&dir, &["config", "user.email", "test@example.com"])?;
            run_git(&dir, &["config", "user.name", "MindVault Test"])?;
            for i in 0..7 {
                std::fs::write(dir.join("a.md"), format!("v{i}\n")).map_err(|e| e.to_string())?;
                stage_all(&dir, "")?;
                commit(&dir, &format!("c{i}"))?;
            }
            assert!(is_repo(&dir.join("a.md")));
            let path = dir.join("a.md");
            assert_eq!(file_history_count(&path), Some(7));
            let page1 = file_history_page(&path, 0, 3);
            let page2 = file_history_page(&path, 3, 3);
            let page3 = file_history_page(&path, 6, 3);
            assert_eq!((page1.len(), page2.len(), page3.len()), (3, 3, 1));
            assert_eq!(page1[0].summary, "c6");
            assert_eq!(page3[0].summary, "c0");
            let hashes: HashSet<_> = page1
                .iter()
                .chain(&page2)
                .chain(&page3)
                .map(|c| &c.hash)
                .collect();
            assert_eq!(hashes.len(), 7, "pages must not overlap");
            assert!(file_history_page(&path, 7, 3).is_empty());
            // Staged badge data: modify + stage.
            std::fs::write(dir.join("a.md"), "staged\n").map_err(|e| e.to_string())?;
            stage_all(&dir, "")?;
            let map = load_status(&dir);
            assert!(map.is_staged(&path));
            assert!(map.folder_has_staged(&dir));
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.expect("history paging");
    }

    #[test]
    fn diff_text_is_capped_on_char_boundary() {
        let capped = cap_diff_text("é".repeat(3 * 1024 * 1024));
        assert!(capped.len() <= MAX_DIFF_BYTES + 64);
        assert!(capped.ends_with("mindvault: diff truncated\n"));
    }
}

/// If `commit` renamed a file onto `rel`, the source path. Uses
/// `diff-tree -M` without a pathspec (a pathspec disables rename
/// detection for the renamed-away side).
fn rename_source(root: &Path, commit: &str, rel: &Path) -> Option<String> {
    let out = Command::new("git")
        .args([
            "diff-tree",
            "--no-commit-id",
            "--name-status",
            "-M",
            "-r",
            commit,
        ])
        .current_dir(root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let rel = rel.to_string_lossy();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.split('\t');
        let status = parts.next()?;
        if status.starts_with('R') {
            let from = parts.next()?;
            let to = parts.next()?;
            if to == rel {
                return Some(from.to_string());
            }
        }
    }
    None
}
