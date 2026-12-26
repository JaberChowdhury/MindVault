//! Attachments: the non-markdown files that live in a vault, and where
//! pasted or dropped pictures are stored.
//!
//! The explorer lists every regular file in the vault, not just `.md`
//! notes; [`classify`] decides the icon and what a click does. The editor
//! crate knows how to insert a picture but not where its bytes belong —
//! that is the app's decision, handed over as an [`editor::ImageStore`]
//! (see [`install`]). The store writes into the vault's attachments folder
//! (configurable in Settings, default `attachments/`) and returns the path
//! relative to the note, so the markdown link keeps working when the vault
//! is moved and renders against the editor's base directory.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use editor::{AppExt as _, Editor, ImageStore, Source};
use gpui::{App, Entity, EntityId, Global};

/// The attachments folder used when the setting is empty of a usable value
/// or has never been touched, relative to the vault root.
pub const DEFAULT_FOLDER: &str = "attachments";

/// Largest attachment the store will copy/write. Generous (a vault is
/// the user's own files), but bounded: an accidental drop of a disk
/// image or a runaway paste must fail with a clear error instead of
/// filling the vault's disk or OOMing on the in-memory bytes.
pub const MAX_ATTACHMENT_BYTES: u64 = 512 * 1024 * 1024;

fn check_attachment_size(bytes: u64) -> std::io::Result<()> {
    if bytes > MAX_ATTACHMENT_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "attachment is {} MiB; the limit is {} MiB — link it instead of copying it into the vault",
                bytes / (1024 * 1024),
                MAX_ATTACHMENT_BYTES / (1024 * 1024),
            ),
        ));
    }
    Ok(())
}

/// What a non-markdown vault file is, by extension. This decides the
/// explorer icon and whether a click previews it in-app (images) or hands
/// it to the system's default application (everything else).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An Obsidian `.canvas` board: opens in the canvas pane, not as a
    /// preview or in the default app.
    Canvas,
    /// An Obsidian `.base` database view: opens in the base pane.
    Base,
    /// A MindVault `.todo` board: opens in the todo board pane.
    Todo,
    Image,
    Pdf,
    Audio,
    Video,
    Archive,
    Other,
}

impl Kind {
    /// Whether MindVault can open this file itself (Obsidian's
    /// "supported" set): notes are not attachments, and of the rest
    /// canvases, bases, images, PDFs, audio and video open in-app.
    /// Archives and everything else are "unsupported" — the explorer
    /// can hide them (Settings → General), and clicking one hands it
    /// to the system's default application.
    pub fn is_supported(self) -> bool {
        !matches!(self, Kind::Archive | Kind::Other)
    }

    /// A short human name, for the preview header and notices.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Canvas => "Canvas",
            Kind::Base => "Base",
            Kind::Todo => "Todo board",
            Kind::Image => "Image",
            Kind::Pdf => "PDF",
            Kind::Audio => "Audio",
            Kind::Video => "Video",
            Kind::Archive => "Archive",
            Kind::Other => "File",
        }
    }
}

/// Classify a file by its extension (case-insensitive). Images are the
/// formats the editor can paint, plus SVG.
pub fn classify(path: &Path) -> Kind {
    let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
        return Kind::Other;
    };
    match extension.to_ascii_lowercase().as_str() {
        "canvas" => Kind::Canvas,
        "base" => Kind::Base,
        "todo" => Kind::Todo,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" | "avif"
        | "svg" => Kind::Image,
        "pdf" => Kind::Pdf,
        "mp3" | "wav" | "ogg" | "oga" | "flac" | "m4a" | "aac" | "opus" | "wma" | "aif"
        | "aiff" => Kind::Audio,
        "mp4" | "mov" | "webm" | "mkv" | "avi" | "m4v" | "wmv" | "mpg" | "mpeg" => Kind::Video,
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" => Kind::Archive,
        _ => Kind::Other,
    }
}

/// Whether the editor should offer this file as a picture on paste/drop.
pub fn is_image(path: &Path) -> bool {
    classify(path) == Kind::Image
}

/// The attachments folder a settings value names, relative to the vault
/// root. Empty means the vault root itself. Absolute paths and `..`
/// escapes are rejected (`None`) so a setting can never point the store
/// outside the vault; callers fall back to [`DEFAULT_FOLDER`].
pub fn sanitize_folder(setting: &str) -> Option<PathBuf> {
    let trimmed = setting.trim().trim_end_matches('/');
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return None;
    }
    if trimmed.is_empty() {
        return Some(PathBuf::new());
    }
    let mut folder = PathBuf::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(part) => folder.push(part),
            Component::CurDir => {}
            // Root, prefix, or parent: outside the vault.
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => {
                return None;
            }
        }
    }
    Some(folder)
}

/// The folder actually used for a settings value: the sanitized value, or
/// the default when the value tries to escape the vault.
pub fn effective_folder(setting: &str) -> PathBuf {
    sanitize_folder(setting).unwrap_or_else(|| PathBuf::from(DEFAULT_FOLDER))
}

/// The markdown link target for `target` as seen from a note in
/// `from_dir`: `attachments/pic.png`, `../attachments/pic.png`, and so on,
/// always with forward slashes. `None` when the two paths share no root
/// to be relative to (one absolute, one not).
pub fn relative_link(from_dir: &Path, target: &Path) -> Option<String> {
    let from: Vec<_> = from_dir.components().collect();
    let to: Vec<_> = target.components().collect();
    if from.first().map(|c| c.as_os_str()) != to.first().map(|c| c.as_os_str())
        && (from_dir.is_absolute() || target.is_absolute())
    {
        return None;
    }
    let mut common = 0;
    while common < from.len()
        && common < to.len()
        && from[common].as_os_str() == to[common].as_os_str()
    {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from.len() {
        parts.push("..".to_string());
    }
    for component in &to[common..] {
        parts.push(component.as_os_str().to_string_lossy().into_owned());
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

/// A file name that is safe to create and to link to: path separators and
/// other characters markdown or filesystems choke on become `-`, and a
/// name that is only dots/spaces gets a plain fallback.
fn sanitize_stem(stem: &str) -> String {
    let cleaned: String = stem
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim().to_string();
    if cleaned.is_empty() {
        "attachment".to_string()
    } else {
        cleaned
    }
}

/// `dir/file_name`, or `dir/stem 2.ext`, `dir/stem 3.ext`, … — the first
/// name nothing on disk already uses, so storing never overwrites.
pub fn unique_path(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("attachment");
    let extension = path.extension().and_then(|ext| ext.to_str());
    let mut n = 2usize;
    loop {
        let name = match extension {
            Some(extension) => format!("{stem} {n}.{extension}"),
            None => format!("{stem} {n}"),
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// Write `bytes` into `dir` (created if needed) under a uniquified
/// `stem.extension` name, and return where they landed.
pub fn store_bytes(
    dir: &Path,
    stem: &str,
    extension: &str,
    bytes: &[u8],
) -> std::io::Result<PathBuf> {
    check_attachment_size(bytes.len() as u64)?;
    std::fs::create_dir_all(dir)?;
    let extension = extension.trim_start_matches('.').to_ascii_lowercase();
    let file_name = if extension.is_empty() {
        sanitize_stem(stem)
    } else {
        format!("{}.{}", sanitize_stem(stem), extension)
    };
    let path = unique_path(dir, &file_name);
    // Atomic like note saves: a crash mid-write must not leave a truncated
    // picture the note already links to.
    crate::save::atomic_write_bytes(&path, bytes)?;
    Ok(path)
}

/// Copy `source` into `dir` (created if needed) under its own name,
/// uniquified so nothing is overwritten, and return where it landed. A
/// source already sitting in `dir` is returned as it stands.
pub fn store_file(dir: &Path, source: &Path) -> std::io::Result<PathBuf> {
    if source.parent() == Some(dir) {
        return Ok(source.to_path_buf());
    }
    // Size-check before copying a single byte, so an oversized drop
    // leaves neither a partial copy nor a filled disk behind.
    check_attachment_size(std::fs::metadata(source)?.len())?;
    std::fs::create_dir_all(dir)?;
    let file_name = source
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("attachment");
    let path = unique_path(dir, file_name);
    // Copy through a temp name in the same folder so a failed copy never
    // leaves a half-written file under the final name.
    let tmp = unique_path(dir, &format!(".{file_name}.mindvault-tmp"));
    let copied = std::fs::copy(source, &tmp).and_then(|_| std::fs::rename(&tmp, &path));
    if copied.is_err() {
        crate::diagnostics::warn_on_err(
            &format!("removing failed attachment copy {}", tmp.display()),
            std::fs::remove_file(&tmp),
        );
    }
    copied.map(|()| path)
}

/// The stem for a pasted screenshot, which arrives with no name of its own:
/// `Pasted image 20261221145530`, uniquified by [`store_bytes`] on repeats.
fn pasted_stem() -> String {
    format!(
        "Pasted image {}",
        chrono::Local::now().format("%Y%m%d%H%M%S")
    )
}

/// Where one editor's pictures belong: its vault, the attachments folder
/// inside it (already sanitized, relative), and the note's own folder,
/// which relative links are computed from.
#[derive(Clone, Debug)]
pub struct Target {
    pub vault: PathBuf,
    pub folder: PathBuf,
    pub note_dir: PathBuf,
}

#[derive(Default)]
struct Inner {
    targets: HashMap<EntityId, Target>,
    /// Files the store created, waiting for the app to list them in the
    /// explorer. The store runs inside the editor's update with only
    /// `&App`, so it cannot touch the app's state directly; the app drains
    /// this when the resulting edit lands.
    created: Vec<PathBuf>,
    /// Why a store failed, drained the same way so the app can say so
    /// instead of the picture silently going nowhere.
    failures: Vec<String>,
    use_wikilinks: bool,
}

/// The app-wide attachment registry, held as a gpui global because the
/// editor's store hook is a plain `fn` that receives only `&App`.
#[derive(Default)]
struct Registry(Mutex<Inner>);

impl Global for Registry {}

fn with_registry<R>(cx: &App, f: impl FnOnce(&mut Inner) -> R) -> Option<R> {
    let registry = cx.try_global::<Registry>()?;
    let mut inner = registry.0.lock().ok()?;
    Some(f(&mut inner))
}

/// Install the image store. Call once per app, before any editor pastes;
/// installing again replaces it with the same store.
pub fn install(cx: &mut App) {
    if cx.try_global::<Registry>().is_none() {
        cx.set_global(Registry::default());
    }
    cx.set_image_store(ImageStore {
        keep,
        accepts: is_image,
        keep_file,
    });
}

/// Tell the store where `editor`'s pictures belong. The app calls this
/// when an editor is created and whenever the vault, the attachments
/// setting, or the note's location changes.
pub fn register(cx: &mut App, editor: EntityId, target: Target) {
    if cx.try_global::<Registry>().is_none() {
        cx.set_global(Registry::default());
    }
    let _ = with_registry(cx, |inner| {
        inner.targets.insert(editor, target);
    });
}

/// Forget one editor's target. Called when its tab closes (or the
/// editor is replaced): without this the registry grows by one entry
/// per editor ever created, for the life of the process.
pub fn unregister(cx: &App, editor: EntityId) {
    let _ = with_registry(cx, |inner| {
        inner.targets.remove(&editor);
    });
}

/// How many editor targets are registered. Leak-check accounting:
/// this must track open editors, not every editor ever created.
pub fn target_count(cx: &App) -> usize {
    with_registry(cx, |inner| inner.targets.len()).unwrap_or(0)
}

/// Take the files the store created inside `vault` since the last drain,
/// for the explorer to list. Files for other vaults (a second window)
/// stay queued for their own app.
pub fn take_created(cx: &App, vault: &Path) -> Vec<PathBuf> {
    with_registry(cx, |inner| {
        let mut taken = Vec::new();
        inner.created.retain(|path| {
            if path.starts_with(vault) {
                taken.push(path.clone());
                false
            } else {
                true
            }
        });
        taken
    })
    .unwrap_or_default()
}

/// Take the store-failure messages since the last drain.
pub fn take_failures(cx: &App) -> Vec<String> {
    with_registry(cx, |inner| std::mem::take(&mut inner.failures)).unwrap_or_default()
}

/// The store itself: bytes are written into the attachments folder, a
/// dropped file outside the vault is copied in, and a file already in the
/// vault is linked where it stands. The answer is always the path
/// relative to the note, which is what the markdown should say.
fn keep(source: Source, editor: &Entity<Editor>, base: Option<&Path>, cx: &App) -> Option<String> {
    let target = with_registry(cx, |inner| inner.targets.get(&editor.entity_id()).cloned())??;
    let note_dir = base.unwrap_or(&target.note_dir);
    let dir = target.vault.join(&target.folder);
    let already_in_vault = matches!(source, Source::File(path) if path.starts_with(&target.vault));
    let stored = match source {
        Source::Bytes(image) => {
            store_bytes(&dir, &pasted_stem(), image.format.extension(), &image.bytes)
        }
        Source::File(path) if path.starts_with(&target.vault) => Ok(path.to_path_buf()),
        Source::File(path) => store_file(&dir, path),
    };
    match stored {
        Ok(path) => {
            let link = relative_link(note_dir, &path);
            if link.is_some() && !already_in_vault {
                let _ = with_registry(cx, |inner| {
                    // Bounded: drained on the next edit; if no edit
                    // ever comes, do not queue paths forever.
                    if inner.created.len() >= 256 {
                        inner.created.remove(0);
                    }
                    inner.created.push(path);
                });
            }
            link
        }
        Err(error) => {
            let _ = with_registry(cx, |inner| {
                if inner.failures.len() >= 32 {
                    inner.failures.remove(0);
                }
                inner
                    .failures
                    .push(format!("Could not store the image in the vault: {error}"));
            });
            None
        }
    }
}

/// The store for non-picture files dropped/pasted into a note: copy
/// into the attachments folder (or link in place when already in the
/// vault) and answer with the embed/link spelling the explorer drag
/// uses, in the user's link style. The wikilink setting lives in the
/// app entity, which the store cannot read mid-update, so it is
/// mirrored into the registry by [`set_use_wikilinks`].
fn keep_file(
    path: &Path,
    editor: &Entity<Editor>,
    base: Option<&Path>,
    cx: &App,
) -> Option<String> {
    let link = keep(Source::File(path), editor, base, cx)?;
    let name = Path::new(&link)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file")
        .to_string();
    let wikilinks = with_registry(cx, |inner| inner.use_wikilinks).unwrap_or(true);
    Some(if wikilinks {
        crate::explorer_drag::attachment_markdown(&name, classify(path), true)
    } else {
        // Standard-link form needs the relative path, not the bare name.
        match classify(path) {
            Kind::Pdf | Kind::Audio | Kind::Video | Kind::Canvas | Kind::Base | Kind::Todo => {
                format!("![{name}]({})", link.replace(' ', "%20"))
            }
            Kind::Image | Kind::Archive | Kind::Other => {
                format!("[{name}]({})", link.replace(' ', "%20"))
            }
        }
    })
}

/// Mirror the user's link-style setting for [`keep_file`].
pub fn set_use_wikilinks(cx: &App, use_wikilinks: bool) {
    let _ = with_registry(cx, |inner| inner.use_wikilinks = use_wikilinks);
}

/// Attachments that only the deleting notes reference: embedded or
/// linked by one of `deleting`, and by no other indexed note.
/// `references` is (note path, link targets as written) from the
/// vault index; `attachments` are the vault's attachment paths.
/// A target resolves by vault-relative path, by path suffix, or
/// by a unique file name — the spellings embeds actually use.
/// Ambiguous name matches resolve to nothing: deleting the wrong
/// file is worse than keeping an orphan.
pub(crate) fn orphan_attachments(
    vault: &Path,
    deleting: &[PathBuf],
    references: &[(PathBuf, Vec<String>)],
    attachments: &[PathBuf],
) -> Vec<PathBuf> {
    let resolve = |target: &str| -> Option<PathBuf> {
        let target = target.trim().trim_start_matches('/').replace('\\', "/");
        if target.is_empty() || target.contains("://") {
            return None;
        }
        let mut by_suffix: Vec<&PathBuf> = Vec::new();
        for attachment in attachments {
            let Ok(relative) = attachment.strip_prefix(vault) else {
                continue;
            };
            let relative = relative.to_string_lossy().replace('\\', "/");
            if relative == target {
                return Some(attachment.clone());
            }
            // Suffix and bare-name spellings only resolve when
            // they name exactly one attachment.
            if relative.ends_with(&format!("/{target}"))
                || attachment
                    .file_name()
                    .is_some_and(|name| name == target.as_str())
            {
                by_suffix.push(attachment);
            }
        }
        match by_suffix.as_slice() {
            [only] => Some((*only).clone()),
            _ => None,
        }
    };
    let mut orphans: Vec<PathBuf> = Vec::new();
    for (note, targets) in references {
        if !deleting.contains(note) {
            continue;
        }
        for target in targets {
            if let Some(path) = resolve(target)
                && !orphans.contains(&path)
                && !deleting.contains(&path)
            {
                orphans.push(path);
            }
        }
    }
    orphans.retain(|orphan| {
        !references.iter().any(|(note, targets)| {
            !deleting.contains(note)
                && targets
                    .iter()
                    .any(|target| resolve(target).as_ref() == Some(orphan))
        })
    });
    orphans.sort();
    orphans
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod orphan_tests {
    use super::*;

    #[test]
    fn only_unshared_attachments_are_orphans() {
        let vault = Path::new("/vault");
        let deleting = vec![PathBuf::from("/vault/a.md")];
        let references = vec![
            (
                PathBuf::from("/vault/a.md"),
                vec![
                    "pic.png".to_string(),
                    "shared.png".to_string(),
                    "attachments/deep.png".to_string(),
                ],
            ),
            (PathBuf::from("/vault/b.md"), vec!["shared.png".to_string()]),
        ];
        let attachments = vec![
            PathBuf::from("/vault/attachments/pic.png"),
            PathBuf::from("/vault/attachments/shared.png"),
            PathBuf::from("/vault/attachments/deep.png"),
            PathBuf::from("/vault/other/pic.png"),
        ];
        // pic.png is ambiguous by name (two copies) and deep.png
        // resolves by path; shared.png is still used by b.md.
        assert_eq!(
            orphan_attachments(vault, &deleting, &references, &attachments),
            vec![PathBuf::from("/vault/attachments/deep.png")]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> io::Result<Self> {
            let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "mindvault-attachments-test-{label}-{}-{n}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir)?;
            Ok(Self(dir))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn classify_by_extension() {
        assert_eq!(classify(Path::new("a/pic.PNG")), Kind::Image);
        assert_eq!(classify(Path::new("a/diagram.svg")), Kind::Image);
        assert_eq!(classify(Path::new("a/paper.pdf")), Kind::Pdf);
        assert_eq!(classify(Path::new("a/Board.TODO")), Kind::Todo);
        assert_eq!(classify(Path::new("a/song.flac")), Kind::Audio);
        assert_eq!(classify(Path::new("a/clip.webm")), Kind::Video);
        assert_eq!(classify(Path::new("a/bundle.zip")), Kind::Archive);
        assert_eq!(classify(Path::new("a/data.csv")), Kind::Other);
        assert_eq!(classify(Path::new("a/Makefile")), Kind::Other);
        assert!(is_image(Path::new("x.jpeg")));
        assert!(!is_image(Path::new("x.pdf")));
    }

    #[test]
    fn sanitize_folder_keeps_inside_the_vault() {
        assert_eq!(
            sanitize_folder("attachments"),
            Some(PathBuf::from("attachments"))
        );
        assert_eq!(
            sanitize_folder(" assets/imgs "),
            Some(PathBuf::from("assets/imgs"))
        );
        assert_eq!(sanitize_folder(""), Some(PathBuf::new()));
        assert_eq!(sanitize_folder("./media"), Some(PathBuf::from("media")));
        assert_eq!(sanitize_folder("../outside"), None);
        assert_eq!(sanitize_folder("a/../../outside"), None);
        assert_eq!(sanitize_folder("/etc"), None);
        assert_eq!(
            effective_folder("../outside"),
            PathBuf::from(DEFAULT_FOLDER)
        );
        assert_eq!(effective_folder("media"), PathBuf::from("media"));
    }

    #[test]
    fn relative_links_from_the_note() {
        let cases = [
            (
                "/vault",
                "/vault/attachments/pic.png",
                "attachments/pic.png",
            ),
            (
                "/vault/notes",
                "/vault/attachments/pic.png",
                "../attachments/pic.png",
            ),
            (
                "/vault/notes/deep",
                "/vault/attachments/pic.png",
                "../../attachments/pic.png",
            ),
            ("/vault/notes", "/vault/notes/pic.png", "pic.png"),
            ("/vault/notes", "/vault/notes/img/pic.png", "img/pic.png"),
            ("/vault", "/vault/pic.png", "pic.png"),
        ];
        for (from, target, expected) in cases {
            assert_eq!(
                relative_link(Path::new(from), Path::new(target)).as_deref(),
                Some(expected),
                "from {from} to {target}"
            );
        }
        assert_eq!(
            relative_link(Path::new("/vault"), Path::new("pic.png")),
            None
        );
    }

    #[test]
    fn unique_path_never_overwrites() -> io::Result<()> {
        let dir = TempDir::new("unique")?;
        assert_eq!(unique_path(&dir.0, "pic.png"), dir.0.join("pic.png"));
        std::fs::write(dir.0.join("pic.png"), b"one")?;
        assert_eq!(unique_path(&dir.0, "pic.png"), dir.0.join("pic 2.png"));
        std::fs::write(dir.0.join("pic 2.png"), b"two")?;
        assert_eq!(unique_path(&dir.0, "pic.png"), dir.0.join("pic 3.png"));
        std::fs::write(dir.0.join("README"), b"x")?;
        assert_eq!(unique_path(&dir.0, "README"), dir.0.join("README 2"));
        Ok(())
    }

    #[test]
    fn store_bytes_writes_and_uniquifies() -> io::Result<()> {
        let dir = TempDir::new("bytes")?;
        let attachments = dir.0.join("attachments");
        let first = store_bytes(&attachments, "Pasted image 1", "png", b"first")?;
        assert_eq!(first, attachments.join("Pasted image 1.png"));
        assert_eq!(std::fs::read(&first)?, b"first");
        let second = store_bytes(&attachments, "Pasted image 1", "png", b"second")?;
        assert_eq!(second, attachments.join("Pasted image 1 2.png"));
        assert_eq!(std::fs::read(&first)?, b"first");
        assert_eq!(std::fs::read(&second)?, b"second");
        Ok(())
    }

    #[test]
    fn store_file_copies_and_uniquifies() -> io::Result<()> {
        let dir = TempDir::new("file")?;
        let outside = dir.0.join("photo.jpg");
        std::fs::write(&outside, b"jpeg-bytes")?;
        let attachments = dir.0.join("vault").join("attachments");
        let stored = store_file(&attachments, &outside)?;
        assert_eq!(stored, attachments.join("photo.jpg"));
        assert_eq!(std::fs::read(&stored)?, b"jpeg-bytes");
        // The original stays where it was.
        assert_eq!(std::fs::read(&outside)?, b"jpeg-bytes");
        let again = store_file(&attachments, &outside)?;
        assert_eq!(again, attachments.join("photo 2.jpg"));
        // Already in the attachments folder: linked in place, no copy.
        let in_place = store_file(&attachments, &stored)?;
        assert_eq!(in_place, stored);
        Ok(())
    }

    #[test]
    fn oversized_attachment_is_refused_before_copying() -> io::Result<()> {
        let dir = TempDir::new("oversized")?;
        let outside = dir.0.join("disk-image.bin");
        // Sparse: claims to be over the cap without allocating it.
        std::fs::File::create(&outside)?.set_len(MAX_ATTACHMENT_BYTES + 1)?;
        let attachments = dir.0.join("vault").join("attachments");
        let err =
            store_file(&attachments, &outside).expect_err("oversized attachment must be refused");
        assert!(
            err.to_string().contains("limit"),
            "error should name the limit: {err}"
        );
        // Nothing was copied and the source is untouched.
        assert!(!attachments.exists());
        assert_eq!(std::fs::metadata(&outside)?.len(), MAX_ATTACHMENT_BYTES + 1);
        // The byte-slice path shares the same guard.
        assert!(check_attachment_size(MAX_ATTACHMENT_BYTES).is_ok());
        assert!(check_attachment_size(MAX_ATTACHMENT_BYTES + 1).is_err());
        Ok(())
    }

    #[test]
    fn sanitize_stem_replaces_hostile_characters() {
        assert_eq!(sanitize_stem("a/b:c"), "a-b-c");
        assert_eq!(sanitize_stem("  spaced name  "), "spaced name");
        assert_eq!(sanitize_stem("..."), "attachment");
        assert_eq!(sanitize_stem(""), "attachment");
    }
}
