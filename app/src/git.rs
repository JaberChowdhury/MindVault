//! Lightweight git integration for vaults (status + file history).
//! Uses git CLI to avoid adding heavy dependencies.

use std::collections::HashMap;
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
}

impl GitStatusMap {
    pub fn status_for_path(&self, path: &Path) -> Option<GitFileStatus> {
        self.files.get(path).copied()
    }

    /// Folder status is derived from descendants (most severe/visible wins).
    pub fn status_for_folder(&self, folder: &Path) -> Option<GitFileStatus> {
        self.folders.get(folder).copied()
    }

    fn rebuild_folders(&mut self) {
        self.folders.clear();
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
    if root.is_empty() { None } else { Some(PathBuf::from(root)) }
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
    let mut map = GitStatusMap { _root: Some(root.clone()), files: HashMap::new(), folders: HashMap::new() };
    let Ok(out) = out else { return map; };
    if !out.status.success() {
        return map;
    }
    map.files = parse_status_z(&String::from_utf8_lossy(&out.stdout), &root);
    map.rebuild_folders();
    map
}

/// Parse `git status --porcelain=v1 -z` output. Rename/copy entries are
/// followed by a second NUL field holding the *source* path.
pub(crate) fn parse_status_z(text: &str, root: &Path) -> HashMap<PathBuf, GitFileStatus> {
    let mut files = HashMap::new();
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
            files.insert(root.join(path_part), status);
        }
    }
    files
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
    let Some(dir) = path.parent() else { return Vec::new(); };
    let format = "%H%x1f%h%x1f%an%x1f%ad%x1f%s";
    let out = Command::new("git")
        .args([
            "log",
            "--follow",
            "--date=short",
            &format!("-n{}", limit.max(1)),
            &format!("--pretty=format:{format}"),
            "--",
        ])
        .arg(path)
        .current_dir(dir)
        .output();
    let Ok(out) = out else { return Vec::new(); };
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
    Some(cap_diff_text(String::from_utf8_lossy(&out.stdout).to_string()))
}

/// Bound a diff/snapshot string before it is parsed and painted. The
/// marker line is recognised by `diff_view::parse_unified_diff`.
pub(crate) fn cap_diff_text(mut text: String) -> String {
    const MAX_DIFF_BYTES: usize = 4 * 1024 * 1024;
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
            .args(["show", "--unified=5", "--format=", "--no-color", "-M", commit, "--"])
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
        return show_commit_file(path, commit).map(|c| format!("(no diff output; showing file snapshot)

{c}"));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_z_handles_unicode_and_renames() {
        let root = Path::new("/vault");
        let text = " M café 🚀.md\0R  new name.md\0old name.md\0?? untracked.md\0UU clash.md\0";
        let files = parse_status_z(text, root);
        assert_eq!(files.get(&root.join("café 🚀.md")), Some(&GitFileStatus::Modified));
        assert_eq!(files.get(&root.join("new name.md")), Some(&GitFileStatus::Renamed));
        assert!(!files.contains_key(&root.join("old name.md")));
        assert_eq!(files.get(&root.join("untracked.md")), Some(&GitFileStatus::Untracked));
        assert_eq!(files.get(&root.join("clash.md")), Some(&GitFileStatus::Conflict));
    }

    #[test]
    fn diff_text_is_capped_on_char_boundary() {
        let capped = cap_diff_text("é".repeat(3 * 1024 * 1024));
        assert!(capped.len() <= 4 * 1024 * 1024 + 64);
        assert!(capped.ends_with("mindvault: diff truncated\n"));
    }
}

/// If `commit` renamed a file onto `rel`, the source path. Uses
/// `diff-tree -M` without a pathspec (a pathspec disables rename
/// detection for the renamed-away side).
fn rename_source(root: &Path, commit: &str, rel: &Path) -> Option<String> {
    let out = Command::new("git")
        .args(["diff-tree", "--no-commit-id", "--name-status", "-M", "-r", commit])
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
