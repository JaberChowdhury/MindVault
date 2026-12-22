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
        crate::diagnostics::warn_on_err(
            &format!("removing failed-save temp file {}", temp_path.display()),
            fs::remove_file(&temp_path),
        );
    }
    result
}

/// Create the temp file next to the target. `create_new` refuses to
/// follow a pre-planted symlink or clobber another save's temp file;
/// on a name collision (stale temp from a crashed run) try the next name.
///
/// The temp name is deliberately short and does *not* embed the target
/// name: a note whose file name is already near the filesystem's
/// 255-byte component limit (long unicode titles do this easily) must
/// still save, and `.{name}.mindvault-tmp-…` would push it over.
fn create_temp(dir: &Path, _file_name: &std::ffi::OsStr) -> io::Result<(PathBuf, fs::File)> {
    let mut last_err = None;
    for _ in 0..16 {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = dir.join(format!(".mindvault-tmp-{}-{n}", std::process::id()));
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
    write_contents(&mut temp, contents)?;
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

/// Write the full contents and flush. Split out so the disk-full path
/// (a writer that fails part-way, e.g. ENOSPC) is unit-testable without
/// a full filesystem: any error here aborts before the rename, so the
/// original file is never touched by a partial write.
fn write_contents(writer: &mut impl Write, contents: &[u8]) -> io::Result<()> {
    writer.write_all(contents)?;
    writer.flush()
}

/// Best-effort fsync of the directory so the rename itself survives a
/// crash. Failure here does not undo a completed save, so it is not
/// reported as one.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    {
        match fs::File::open(dir) {
            Ok(handle) => crate::diagnostics::warn_on_err(
                &format!("syncing directory {} after save", dir.display()),
                handle.sync_all(),
            ),
            Err(error) => crate::diagnostics::warn(
                &format!("opening directory {} to sync after save", dir.display()),
                &error,
            ),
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
    fn concurrent_saves_never_leave_a_torn_file() -> io::Result<()> {
        // Many writers racing on one note (two app instances, a sync
        // client, autosave vs manual save): every read must observe
        // one writer's complete payload, never a torn mix, and no
        // temp files may be left behind.
        let dir = TempDir::new("concurrent")?;
        let path = dir.0.join("note.md");
        let payloads: Vec<String> = (0..8)
            .map(|i| format!("writer-{i}\n").repeat(4096))
            .collect();
        atomic_write(&path, &payloads[0])?;
        let mut handles = Vec::new();
        for payload in &payloads {
            let path = path.clone();
            let payload = payload.clone();
            handles.push(std::thread::spawn(move || -> io::Result<()> {
                for _ in 0..25 {
                    atomic_write(&path, &payload)?;
                }
                Ok(())
            }));
        }
        // Read while the writers race.
        for _ in 0..200 {
            let seen = fs::read_to_string(&path)?;
            assert!(
                payloads.contains(&seen),
                "torn read: {} bytes matching no writer",
                seen.len()
            );
        }
        for handle in handles {
            match handle.join() {
                Ok(result) => result?,
                Err(_) => panic!("writer thread panicked"),
            }
        }
        assert!(payloads.contains(&fs::read_to_string(&path)?));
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

    /// A writer that accepts `budget` bytes then fails like a full disk.
    struct FullDisk {
        budget: usize,
        written: Vec<u8>,
    }

    impl Write for FullDisk {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.budget == 0 {
                return Err(io::Error::from_raw_os_error(28)); // ENOSPC
            }
            let take = self.budget.min(buf.len());
            self.written.extend_from_slice(&buf[..take]);
            self.budget -= take;
            Ok(take)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn disk_full_mid_write_is_an_error_not_a_partial_success() {
        // The rename only happens after write_contents succeeds, so an
        // ENOSPC part-way leaves the original file as the only version.
        let mut disk = FullDisk {
            budget: 10,
            written: Vec::new(),
        };
        let result = write_contents(&mut disk, b"0123456789abcdef0123456789");
        let err = match result {
            Ok(()) => panic!("a full disk must fail the write"),
            Err(err) => err,
        };
        assert_eq!(err.raw_os_error(), Some(28));
        assert_eq!(disk.written.len(), 10);
    }

    #[test]
    fn unicode_rtl_emoji_name_and_content_round_trip() -> io::Result<()> {
        let dir = TempDir::new("unicode")?;
        // Arabic (RTL) + Hebrew + emoji ZWJ sequence + combining marks.
        let name = "\u{645}\u{644}\u{627}\u{62d}\u{638}\u{627}\u{62a} \
                    \u{5e9}\u{5dc}\u{5d5}\u{5dd} \
                    \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} e\u{301}.md";
        let path = dir.0.join(name);
        let content = "# \u{645}\u{631}\u{62d}\u{628}\u{627}\n\n\
                       \u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{1f600} \u{202e}rtl-override\n";
        atomic_write(&path, content)?;
        assert_eq!(fs::read_to_string(&path)?, content);
        atomic_write(&path, "second\n")?;
        assert_eq!(fs::read_to_string(&path)?, "second\n");
        assert_eq!(dir.entries()?, vec![name.to_string()]);
        Ok(())
    }

    #[test]
    fn near_name_max_file_name_still_saves() -> io::Result<()> {
        // Regression: the temp name used to embed the target name, so a
        // file name near the 255-byte component limit could never save.
        let dir = TempDir::new("longname")?;
        let name = format!("{}.md", "\u{00e9}".repeat(120)); // 243 bytes
        let path = dir.0.join(&name);
        atomic_write(&path, "long name\n")?;
        assert_eq!(fs::read_to_string(&path)?, "long name\n");
        atomic_write(&path, "again\n")?;
        assert_eq!(fs::read_to_string(&path)?, "again\n");
        Ok(())
    }

    #[test]
    fn saving_over_a_directory_fails_and_leaves_no_temp() -> io::Result<()> {
        let dir = TempDir::new("dirtarget")?;
        let target = dir.0.join("a-directory.md");
        fs::create_dir(&target)?;
        assert!(atomic_write(&target, "nope").is_err());
        assert!(target.is_dir());
        assert_eq!(dir.entries()?, vec!["a-directory.md".to_string()]);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn errors_in_an_unwritable_directory_and_keeps_the_original() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        // Root ignores directory mode bits, so a 0o555 directory is
        // still writable and this scenario cannot be constructed.
        // (The hostile-checks script covers read-only via a ro mount.)
        if std::fs::read_to_string("/proc/self/status")
            .map(|status| {
                status
                    .lines()
                    .any(|line| line.starts_with("Uid:\t0\t") || line == "Uid:\t0")
            })
            .unwrap_or(false)
        {
            return Ok(());
        }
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

    #[test]
    fn saving_over_a_directory_errors_and_leaves_no_temp() -> io::Result<()> {
        let dir = TempDir::new("is-dir")?;
        let path = dir.0.join("folder.md");
        fs::create_dir_all(&path)?;
        assert!(atomic_write(&path, "nope").is_err());
        assert!(path.is_dir(), "the directory must survive the failed save");
        assert_eq!(dir.entries()?, vec!["folder.md".to_string()]);
        Ok(())
    }

    #[test]
    fn empty_and_large_contents_round_trip() -> io::Result<()> {
        let dir = TempDir::new("sizes")?;
        let path = dir.0.join("note.md");
        atomic_write(&path, "")?;
        assert_eq!(fs::read_to_string(&path)?, "");
        let large = "line of text\n".repeat(200_000);
        atomic_write(&path, &large)?;
        assert_eq!(fs::read_to_string(&path)?, large);
        Ok(())
    }

    #[test]
    fn save_recreates_a_note_deleted_externally() -> io::Result<()> {
        let dir = TempDir::new("recreate")?;
        let path = dir.0.join("note.md");
        atomic_write(&path, "first")?;
        fs::remove_file(&path)?;
        atomic_write(&path, "restored")?;
        assert_eq!(fs::read_to_string(&path)?, "restored");
        assert_eq!(dir.entries()?, vec!["note.md".to_string()]);
        Ok(())
    }
}
