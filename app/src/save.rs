//! Atomic file writes: a save either lands whole or not at all.
//!
//! The contents go to a fresh temp file in the target's own directory
//! (so the final rename stays on one filesystem), are flushed and
//! `sync_all`ed, then renamed over the target. A crash or a failed write
//! therefore leaves the previous file untouched instead of truncated,
//! and callers get the `io::Error` instead of a silent `let _ =`.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Distinguishes temp files created by concurrent saves in one process;
/// the pid in the name distinguishes processes.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Atomically replace `path` with `contents` (see module docs).
pub fn atomic_write(path: &Path, contents: &str) -> io::Result<()> {
    atomic_write_bytes(path, contents.as_bytes())
}

/// Atomically replace `path` with `contents` (see module docs).
///
/// If `path` already exists its permissions are carried over to the
/// replacement. On any error the temp file is removed and the original
/// (if any) is left as it was.
///
/// `fs::rename` replaces an existing destination on Unix and, via
/// `MoveFileEx` with `MOVEFILE_REPLACE_EXISTING`, on Windows too; that
/// is as atomic as std allows there (a destination held open by another
/// process can still make the rename fail, which is reported, not hidden).
pub fn atomic_write_bytes(path: &Path, contents: &[u8]) -> io::Result<()> {
    // Renaming over a symlink would replace the link itself with a
    // regular file; `fs::write` follows it, so resolve to the target
    // and replace that instead. A dangling link cannot be resolved and
    // is replaced as-is.
    let resolved;
    let path = if fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        match fs::canonicalize(path) {
            Ok(target) => {
                resolved = target;
                &resolved
            }
            Err(_) => path,
        }
    } else {
        path
    };
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("cannot save to {}: no file name", path.display()),
        )
    })?;
    let dir: &Path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    // Captured before the rename so the replacement keeps the old mode
    // instead of the temp file's umask default.
    let permissions = fs::metadata(path).ok().map(|meta| meta.permissions());

    let (temp_path, temp) = create_temp(dir, file_name)?;
    let result = write_and_replace(temp, &temp_path, path, dir, contents, permissions);
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

/// Create the temp file next to the target. `create_new` refuses to
/// follow a pre-planted symlink or clobber another save's temp file;
/// on a name collision (stale temp from a crashed run) try the next name.
fn create_temp(dir: &Path, file_name: &std::ffi::OsStr) -> io::Result<(PathBuf, fs::File)> {
    let mut last_err = None;
    for _ in 0..16 {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = dir.join(format!(
            ".{}.mindvault-tmp-{}-{n}",
            file_name.to_string_lossy(),
            std::process::id(),
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => return Ok((temp_path, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => last_err = Some(err),
            Err(err) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::AlreadyExists, "could not create a temp file")
    }))
}

fn write_and_replace(
    mut temp: fs::File,
    temp_path: &Path,
    path: &Path,
    dir: &Path,
    contents: &[u8],
    permissions: Option<fs::Permissions>,
) -> io::Result<()> {
    temp.write_all(contents)?;
    temp.flush()?;
    if let Some(permissions) = permissions {
        temp.set_permissions(permissions)?;
    }
    // Durable before it becomes the real file: after the rename a crash
    // must not resurrect the name with zeroed or partial contents.
    temp.sync_all()?;
    // Close before renaming: required on Windows, harmless elsewhere.
    drop(temp);
    fs::rename(temp_path, path)?;
    sync_dir(dir);
    Ok(())
}

/// Best-effort fsync of the directory so the rename itself survives a
/// crash. Failure here does not undo a completed save, so it is not
/// reported as one.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    {
        if let Ok(handle) = fs::File::open(dir) {
            let _ = handle.sync_all();
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory per test, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> io::Result<Self> {
            let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "mindvault-save-test-{label}-{}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&dir)?;
            Ok(Self(dir))
        }

        fn entries(&self) -> io::Result<Vec<String>> {
            let mut names = Vec::new();
            for entry in fs::read_dir(&self.0)? {
                names.push(entry?.file_name().to_string_lossy().into_owned());
            }
            names.sort();
            Ok(names)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
            }
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn writes_a_new_file() -> io::Result<()> {
        let dir = TempDir::new("new")?;
        let path = dir.0.join("note.md");
        atomic_write(&path, "# Hello\n")?;
        assert_eq!(fs::read_to_string(&path)?, "# Hello\n");
        Ok(())
    }

    #[test]
    fn overwrites_an_existing_file() -> io::Result<()> {
        let dir = TempDir::new("overwrite")?;
        let path = dir.0.join("note.md");
        fs::write(&path, "old contents, longer than the new")?;
        atomic_write(&path, "new")?;
        assert_eq!(fs::read_to_string(&path)?, "new");
        atomic_write_bytes(&path, b"\x00\x01binary")?;
        assert_eq!(fs::read(&path)?, b"\x00\x01binary");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn preserves_existing_permissions() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("perms")?;
        let path = dir.0.join("note.md");
        fs::write(&path, "old")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
        atomic_write(&path, "new")?;
        let mode = fs::metadata(&path)?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn writes_through_a_symlink_instead_of_replacing_it() -> io::Result<()> {
        let dir = TempDir::new("symlink")?;
        let target = dir.0.join("real.md");
        let link = dir.0.join("link.md");
        fs::write(&target, "old")?;
        std::os::unix::fs::symlink(&target, &link)?;
        atomic_write(&link, "new")?;
        assert!(fs::symlink_metadata(&link)?.file_type().is_symlink());
        assert_eq!(fs::read_to_string(&target)?, "new");
        Ok(())
    }

    #[test]
    fn leaves_no_temp_file_behind() -> io::Result<()> {
        let dir = TempDir::new("clean")?;
        let path = dir.0.join("note.md");
        atomic_write(&path, "one")?;
        atomic_write(&path, "two")?;
        assert_eq!(dir.entries()?, vec!["note.md".to_string()]);
        Ok(())
    }

    #[test]
    fn errors_when_the_directory_does_not_exist() -> io::Result<()> {
        let dir = TempDir::new("missing")?;
        let path = dir.0.join("no-such-dir").join("note.md");
        assert!(atomic_write(&path, "nope").is_err());
        assert_eq!(dir.entries()?, Vec::<String>::new());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn errors_in_an_unwritable_directory_and_keeps_the_original() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("readonly")?;
        let path = dir.0.join("note.md");
        fs::write(&path, "original")?;
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o555))?;
        let result = atomic_write(&path, "replacement");
        // Restore before asserting so cleanup works even on failure.
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o755))?;
        assert!(result.is_err(), "save into a read-only dir must fail");
        assert_eq!(fs::read_to_string(&path)?, "original");
        assert_eq!(dir.entries()?, vec!["note.md".to_string()]);
        Ok(())
    }
}
