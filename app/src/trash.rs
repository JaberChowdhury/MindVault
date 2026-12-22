//! Move a file or folder to the operating system's trash / recycle bin.
//!
//! Deleting a note must never be a silent permanent delete: the file has to
//! stay recoverable from the system trash (Finder Trash on macOS, Recycle
//! Bin on Windows, the freedesktop.org trash on Linux) until the user
//! empties it themselves. The `trash` crate implements those platform
//! mechanisms; this module is the thin, checked wrapper the app calls.
//!
//! The wrapper's job is to fail loudly rather than lose data:
//! - a path that does not exist is an error, not a no-op success;
//! - a path with no final component (`/`, `..`, the empty path) is refused
//!   outright, so a bug upstream can never trash a parent directory;
//! - after the platform call, the path is checked again — if it is still
//!   there, that is reported as an error and the caller keeps the note.

use std::fmt;
use std::path::{Path, PathBuf};

/// Why a path could not be moved to the trash. The file is untouched in
/// every case except [`TrashError::StillExists`], where the platform call
/// claimed success but the path remained; callers must keep the note either
/// way and surface the message.
#[derive(Debug)]
pub enum TrashError {
    /// Nothing exists at the path (a dangling symlink counts as existing:
    /// it can and should be trashed).
    NotFound(PathBuf),
    /// The path has no final component to trash (`/`, `..`, ``).
    InvalidPath(PathBuf),
    /// The platform trash mechanism refused or failed.
    Failed { path: PathBuf, message: String },
    /// The platform call reported success but the path is still present.
    StillExists(PathBuf),
}

impl fmt::Display for TrashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(path) => write!(f, "{} does not exist", path.display()),
            Self::InvalidPath(path) => {
                write!(
                    f,
                    "{} is not a file or folder that can be trashed",
                    path.display()
                )
            }
            Self::Failed { path, message } => {
                write!(
                    f,
                    "could not move {} to the trash: {message}",
                    path.display()
                )
            }
            Self::StillExists(path) => {
                write!(
                    f,
                    "{} is still present after moving it to the trash",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for TrashError {}

/// Move `path` — a file, a symlink, or a whole folder tree — to the OS
/// trash. On error the path is left where it was; this never falls back to
/// permanently deleting anything.
pub fn move_to_trash(path: &Path) -> Result<(), TrashError> {
    if path.file_name().is_none() {
        return Err(TrashError::InvalidPath(path.to_path_buf()));
    }
    match path.symlink_metadata() {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(TrashError::NotFound(path.to_path_buf()));
        }
        Err(error) => {
            return Err(TrashError::Failed {
                path: path.to_path_buf(),
                message: error.to_string(),
            });
        }
    }
    trash::delete(path).map_err(|error| TrashError::Failed {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    if path.symlink_metadata().is_ok() {
        return Err(TrashError::StillExists(path.to_path_buf()));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fresh directory under the system temp dir. The files created in it
    /// are the only things these tests ever trash — never user files. Run
    /// with `XDG_DATA_HOME` pointed at a scratch dir on Linux to keep even
    /// those out of the real trash.
    fn scratch_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mindvault-trash-test-{}-{label}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn trashes_a_file() {
        let dir = scratch_dir("file");
        let file = dir.join("note.md");
        std::fs::write(&file, "# hello\n").unwrap();

        move_to_trash(&file).unwrap();

        assert!(
            !file.exists(),
            "trashed file should be gone from its folder"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The point of trashing: the content survives in the OS trash
    /// and can be recovered from there, byte-identical. Linux-only:
    /// the freedesktop trash location is well-defined
    /// (`$XDG_DATA_HOME/Trash/files`, default `~/.local/share/Trash`).
    #[cfg(target_os = "linux")]
    #[test]
    fn trashed_file_is_recoverable_from_the_trash() {
        let dir = scratch_dir("recoverable");
        let unique = format!(
            "mindvault-trash-recover-{}-{}.md",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let file = dir.join(&unique);
        std::fs::write(&file, "recover me\n").unwrap();

        move_to_trash(&file).unwrap();
        assert!(!file.exists());

        let data_home = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            })
            .expect("a data home for the trash");
        // Freedesktop trash: home trash, or per-mount `.Trash-<uid>`
        // when the file lived on another filesystem (e.g. /tmp).
        let home_trashed = data_home.join("Trash/files").join(&unique);
        let trashed = if home_trashed.exists() {
            home_trashed
        } else {
            let uid = std::fs::read_to_string("/proc/self/status")
                .ok()
                .and_then(|status| {
                    status
                        .lines()
                        .find(|line| line.starts_with("Uid:"))
                        .and_then(|line| line.split_whitespace().nth(1).map(str::to_string))
                })
                .unwrap_or_else(|| "1000".to_string());
            dir.ancestors()
                .map(|ancestor| {
                    ancestor
                        .join(format!(".Trash-{uid}"))
                        .join("files")
                        .join(&unique)
                })
                .find(|candidate| candidate.exists())
                .unwrap_or(home_trashed)
        };
        assert_eq!(
            std::fs::read_to_string(&trashed).expect("trashed copy in Trash/files"),
            "recover me\n",
            "trashed content must be recoverable byte-identical"
        );
        // Clean up our own test file from the trash (file + info).
        let _ = std::fs::remove_file(&trashed);
        if let Some(trash_root) = trashed.parent().and_then(|files| files.parent()) {
            let _ = std::fs::remove_file(
                trash_root
                    .join("info")
                    .join(format!("{unique}.trashinfo")),
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn trashes_a_folder_with_its_contents() {
        let dir = scratch_dir("folder");
        let folder = dir.join("subfolder");
        std::fs::create_dir_all(folder.join("nested")).unwrap();
        std::fs::write(folder.join("a.md"), "a").unwrap();
        std::fs::write(folder.join("nested").join("b.md"), "b").unwrap();

        move_to_trash(&folder).unwrap();

        assert!(!folder.exists(), "trashed folder should be gone whole");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_path_is_an_error_not_a_silent_success() {
        let dir = scratch_dir("missing");
        let missing = dir.join("never-existed.md");

        let result = move_to_trash(&missing);

        assert!(
            matches!(result, Err(TrashError::NotFound(_))),
            "got {result:?}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn root_and_parent_paths_are_refused() {
        for path in [Path::new("/"), Path::new(".."), Path::new("")] {
            let result = move_to_trash(path);
            assert!(
                matches!(result, Err(TrashError::InvalidPath(_))),
                "{path:?} should be refused, got {result:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn trashes_a_dangling_symlink() {
        let dir = scratch_dir("symlink");
        let link = dir.join("dangling.md");
        std::os::unix::fs::symlink(dir.join("gone.md"), &link).unwrap();

        move_to_trash(&link).unwrap();

        assert!(
            link.symlink_metadata().is_err(),
            "trashed symlink should be gone"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn trashing_one_note_leaves_its_siblings() {
        let dir = scratch_dir("siblings");
        let gone = dir.join("gone.md");
        let kept = dir.join("kept.md");
        std::fs::write(&gone, "gone").unwrap();
        std::fs::write(&kept, "kept").unwrap();
        move_to_trash(&gone).unwrap();
        assert!(!gone.exists());
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "kept");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn trash_errors_name_the_path() {
        let missing = Path::new("/definitely/not/here.md");
        let message = TrashError::NotFound(missing.to_path_buf()).to_string();
        assert!(message.contains("/definitely/not/here.md"), "{message}");
        let message = TrashError::Failed {
            path: missing.to_path_buf(),
            message: "permission denied".to_string(),
        }
        .to_string();
        assert!(message.contains("permission denied"), "{message}");
    }
}
