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
}

impl GitStatusMap {
    pub fn status_for_path(&self, path: &Path) -> Option<GitFileStatus> {
        self.files.get(path).copied()
    }

    /// Folder status is derived from descendants (most severe/visible wins).
    pub fn status_for_folder(&self, folder: &Path) -> Option<GitFileStatus> {
        let mut best: Option<GitFileStatus> = None;
        for (path, status) in &self.files {
            if path.starts_with(folder) {
                best = Some(match (best, *status) {
                    (_, GitFileStatus::Conflict) => GitFileStatus::Conflict,
                    (Some(GitFileStatus::Conflict), _) => GitFileStatus::Conflict,
                    (_, GitFileStatus::Modified) => GitFileStatus::Modified,
                    (Some(GitFileStatus::Modified), _) => GitFileStatus::Modified,
                    (_, GitFileStatus::Added) => GitFileStatus::Added,
                    (Some(GitFileStatus::Added), _) => GitFileStatus::Added,
                    (_, GitFileStatus::Deleted) => GitFileStatus::Deleted,
                    (Some(GitFileStatus::Deleted), _) => GitFileStatus::Deleted,
                    (_, GitFileStatus::Renamed) => GitFileStatus::Renamed,
                    (Some(GitFileStatus::Renamed), _) => GitFileStatus::Renamed,
                    (_, GitFileStatus::Untracked) => GitFileStatus::Untracked,
                    (Some(GitFileStatus::Untracked), _) => GitFileStatus::Untracked,
                    (Some(existing), _) => existing,
                    (None, s) => s,
                });
            }
        }
        best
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

    let out = Command::new("git")
        .args(["status", "--porcelain=v1", "--untracked-files=all"])
        .current_dir(&root)
        .output();
    let mut map = GitStatusMap { _root: Some(root.clone()), files: HashMap::new() };
    let Ok(out) = out else { return map; };
    if !out.status.success() {
        return map;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let mut path_part = line[3..].trim().to_string();
        // Rename format: "old -> new"
        if let Some((_, newp)) = path_part.split_once(" -> ") {
            path_part = newp.to_string();
        }
        if path_part.is_empty() {
            continue;
        }
        let abs = root.join(&path_part);
        let status = classify_status(x, y);
        if let Some(status) = status {
            map.files.insert(abs, status);
        }
    }
    map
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
    let out = Command::new("git")
        .args(["rev-list", "--count", "--follow", "HEAD", "--"])
        .arg(path)
        .current_dir(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse::<usize>().ok()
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
    Some(String::from_utf8_lossy(&out.stdout).to_string())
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
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if text.trim().is_empty() {
        // First commit or no textual diff; fall back to file content.
        return show_commit_file(path, commit).map(|c| format!("(no diff output; showing file snapshot)

{c}"));
    }
    Some(text)
}
