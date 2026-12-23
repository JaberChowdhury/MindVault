//! Importers: bring notes in from other apps without ever clobbering
//! the vault (Wave 10, Obsidian Importer parity).
//!
//! Every importer is two-phase. [`plan_from_path`] reads the source
//! (a folder, a zip, a single export file) and produces an
//! [`ImportPlan`] — the exact relative paths and bytes that would
//! land in the vault, plus warnings for anything lossy. Nothing is
//! written. The wizard shows [`preview`] (dry-run: create / skip /
//! rename per item under the chosen [`ConflictPolicy`]) and only on
//! confirm does [`apply`] write, with `create_new` semantics: an
//! existing file is never overwritten silently — it is skipped or
//! the import is renamed (`Name (2).md`), per policy. [`apply`]
//! reports progress through a callback and returns an
//! [`ImportReport`] the wizard shows verbatim.
//!
//! Supported sources:
//! - generic markdown folder (notes + assets, structure kept,
//!   relative links rewritten to wikilinks where the target imports)
//! - Notion export (zip or folder: `.md` pages, `.csv` databases →
//!   a table note plus a `.base` view, assets copied, Notion's
//!   `Title <32-hex>` file names and percent-encoded links cleaned)
//! - Evernote `.enex` (ENML → markdown, resources decoded from
//!   base64 into attachments, tags/dates into frontmatter)
//! - Bear backup (`.bear2bk` zip of TextBundle-ish folders, or a
//!   folder of `.md`/`.txt`; `#tags` kept, assets copied)
//! - Roam JSON export (pages + nested blocks → outline notes,
//!   `[[uid]]` block refs resolved to page links where possible)
//! - Google Keep Takeout (folder/zip of per-note JSON + images,
//!   labels → tags, checklists → task lists, archived/trashed noted)
//! - Zotero (`.bib` BibTeX or CSL/Zotero JSON → one literature note
//!   per item with frontmatter, abstract and annotations section)
//!
//! No new crates: zip reading is a small central-directory reader
//! over the already-present `flate2` (stored + deflate entries,
//! which is what every exporter above writes), base64 and CSV are
//! hand-rolled, JSON is `serde_json`. Zip entries are treated as
//! hostile: absolute paths, `..` components and oversized entries
//! are rejected, never written outside the destination folder.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

/// Which app an import came from (detected, or chosen in the wizard).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceKind {
    MarkdownFolder,
    Notion,
    Evernote,
    Bear,
    Roam,
    GoogleKeep,
    Zotero,
}

impl SourceKind {
    pub(crate) const ALL: [SourceKind; 7] = [
        SourceKind::MarkdownFolder,
        SourceKind::Notion,
        SourceKind::Evernote,
        SourceKind::Bear,
        SourceKind::Roam,
        SourceKind::GoogleKeep,
        SourceKind::Zotero,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            SourceKind::MarkdownFolder => "Markdown folder",
            SourceKind::Notion => "Notion",
            SourceKind::Evernote => "Evernote (.enex)",
            SourceKind::Bear => "Bear",
            SourceKind::Roam => "Roam (JSON)",
            SourceKind::GoogleKeep => "Google Keep (Takeout)",
            SourceKind::Zotero => "Zotero (BibTeX / JSON)",
        }
    }

    /// What the wizard's picker hint says to choose.
    pub(crate) fn hint(self) -> &'static str {
        match self {
            SourceKind::MarkdownFolder => "a folder of .md files (assets come along)",
            SourceKind::Notion => "Notion's export .zip (Markdown & CSV) or its folder",
            SourceKind::Evernote => "an .enex notebook export",
            SourceKind::Bear => "a .bear2bk backup, or a folder of Bear notes",
            SourceKind::Roam => "Roam's JSON export file",
            SourceKind::GoogleKeep => "the Takeout Keep folder or its .zip",
            SourceKind::Zotero => "a .bib file or Zotero/CSL JSON export",
        }
    }
}

/// What to do when an imported path already exists in the vault
/// (or two imported items want the same path). There is deliberately
/// no "overwrite" policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum ConflictPolicy {
    #[default]
    Rename,
    Skip,
}

impl ConflictPolicy {
    pub(crate) fn label(self) -> &'static str {
        match self {
            ConflictPolicy::Rename => "Rename imported copy",
            ConflictPolicy::Skip => "Skip existing",
        }
    }
}

/// One file an import would write, vault-relative.
#[derive(Clone, Debug)]
pub(crate) struct ImportItem {
    pub(crate) rel_path: PathBuf,
    pub(crate) contents: Vec<u8>,
    /// `note`, `asset`, `table`, `base` — shown in the preview.
    pub(crate) kind: &'static str,
}

/// A dry-run import: everything [`apply`] would write, plus what
/// the conversion could not carry over faithfully.
#[derive(Clone, Debug)]
pub(crate) struct ImportPlan {
    pub(crate) source: SourceKind,
    pub(crate) source_label: String,
    /// Destination folder inside the vault, vault-relative.
    pub(crate) dest_folder: PathBuf,
    pub(crate) items: Vec<ImportItem>,
    pub(crate) warnings: Vec<String>,
}

impl ImportPlan {
    pub(crate) fn note_count(&self) -> usize {
        self.items.iter().filter(|i| i.kind == "note").count()
    }
    pub(crate) fn total_bytes(&self) -> usize {
        self.items.iter().map(|i| i.contents.len()).sum()
    }
}

/// One row of the dry-run preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PreviewAction {
    Create,
    SkipConflict,
    RenameTo(PathBuf),
}

#[derive(Clone, Debug)]
pub(crate) struct PreviewEntry {
    pub(crate) rel_path: PathBuf,
    pub(crate) kind: &'static str,
    pub(crate) bytes: usize,
    pub(crate) action: PreviewAction,
}

/// The outcome of [`apply`], shown as the import report.
#[derive(Clone, Debug, Default)]
pub(crate) struct ImportReport {
    pub(crate) created: Vec<PathBuf>,
    pub(crate) renamed: Vec<(PathBuf, PathBuf)>,
    pub(crate) skipped: Vec<PathBuf>,
    pub(crate) failed: Vec<(PathBuf, String)>,
    pub(crate) warnings: Vec<String>,
}

impl ImportReport {
    pub(crate) fn summary(&self) -> String {
        format!(
            "{} created ({} renamed), {} skipped, {} failed",
            self.created.len(),
            self.renamed.len(),
            self.skipped.len(),
            self.failed.len()
        )
    }
}

/// Largest single entry an import will read (zip bomb / runaway file
/// guard). Notes are far smaller; big attachments still fit.
const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
/// Most items one import will plan.
const MAX_ITEMS: usize = 50_000;

// ---- entry points -----------------------------------------------------------

/// Detect the source kind from a path's shape. `None` when nothing
/// matches; the wizard then asks the user to pick a kind explicitly.
pub(crate) fn detect(path: &Path) -> Option<SourceKind> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .unwrap_or_default();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_lowercase();
    if ext == "enex" {
        return Some(SourceKind::Evernote);
    }
    if ext == "bib" || ext == "bibtex" {
        return Some(SourceKind::Zotero);
    }
    if name.ends_with(".bear2bk") {
        return Some(SourceKind::Bear);
    }
    if path.is_dir() {
        // Keep Takeout folders hold per-note JSON with Keep's keys;
        // a Notion folder holds .md + .csv side by side.
        let mut json = 0usize;
        let mut csv = 0usize;
        let mut md = 0usize;
        let mut keep_json = false;
        for file in walk_files(path).into_iter().take(400) {
            match ext_of(&file).as_str() {
                "json" => {
                    json += 1;
                    if !keep_json
                        && std::fs::read_to_string(&file).is_ok_and(|t| {
                            t.contains("\"textContent\"") || t.contains("\"listContent\"")
                        })
                    {
                        keep_json = true;
                    }
                }
                "csv" => csv += 1,
                "md" | "markdown" => md += 1,
                _ => {}
            }
        }
        if keep_json {
            return Some(SourceKind::GoogleKeep);
        }
        if csv > 0 && md > 0 {
            return Some(SourceKind::Notion);
        }
        if md > 0 || json == 0 {
            return Some(SourceKind::MarkdownFolder);
        }
        return None;
    }
    if ext == "zip" {
        // Peek at entry names: Notion zips hold .md/.csv, Keep zips
        // hold Keep/*.json, Bear backups hold .textbundle folders.
        if let Ok(names) = zip_entry_names(path) {
            let lower: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
            if lower.iter().any(|n| n.contains(".textbundle/")) {
                return Some(SourceKind::Bear);
            }
            if lower.iter().any(|n| n.ends_with(".csv")) && lower.iter().any(|n| n.ends_with(".md"))
            {
                return Some(SourceKind::Notion);
            }
            if lower
                .iter()
                .any(|n| n.contains("keep/") && n.ends_with(".json"))
            {
                return Some(SourceKind::GoogleKeep);
            }
            if lower.iter().any(|n| n.ends_with(".md")) {
                return Some(SourceKind::MarkdownFolder);
            }
        }
        return None;
    }
    if ext == "json" {
        if let Ok(text) = std::fs::read_to_string(path) {
            let head = &text[..text.len().min(8192)];
            if head.contains("\"children\"") && head.contains("\"title\"") {
                return Some(SourceKind::Roam);
            }
            if head.contains("\"citation-key\"") || head.contains("\"itemType\"") {
                return Some(SourceKind::Zotero);
            }
            if head.contains("\"textContent\"") || head.contains("\"listContent\"") {
                return Some(SourceKind::GoogleKeep);
            }
        }
        return None;
    }
    None
}

/// Plan an import from `path` into `dest_folder` (vault-relative).
/// `kind` overrides detection (the wizard's explicit choice).
/// Reads only; writes nothing.
pub(crate) fn plan_from_path(
    path: &Path,
    kind: Option<SourceKind>,
    dest_folder: &Path,
) -> Result<ImportPlan, String> {
    let kind = match kind.or_else(|| detect(path)) {
        Some(kind) => kind,
        None => {
            return Err(format!(
                "Could not tell what {} is — pick the source app explicitly.",
                path.display()
            ));
        }
    };
    let mut plan = match kind {
        SourceKind::MarkdownFolder => plan_markdown_folder(path)?,
        SourceKind::Notion => plan_notion(path)?,
        SourceKind::Evernote => plan_evernote(path)?,
        SourceKind::Bear => plan_bear(path)?,
        SourceKind::Roam => plan_roam(path)?,
        SourceKind::GoogleKeep => plan_keep(path)?,
        SourceKind::Zotero => plan_zotero(path)?,
    };
    plan.source = kind;
    // Destination stays inside the vault: only normal components
    // survive (`../elsewhere` becomes `elsewhere`).
    plan.dest_folder = dest_folder
        .components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => None,
        })
        .collect();
    if plan.items.is_empty() {
        return Err(format!(
            "No importable notes found in {} ({}).",
            path.display(),
            kind.label()
        ));
    }
    if plan.items.len() > MAX_ITEMS {
        plan.warnings.push(format!(
            "Import capped at {MAX_ITEMS} files; {} more were left out.",
            plan.items.len() - MAX_ITEMS
        ));
        plan.items.truncate(MAX_ITEMS);
    }
    Ok(plan)
}

/// Dry-run: what [`apply`] would do against the vault at
/// `vault_root`, under `policy`. Pure apart from existence checks.
pub(crate) fn preview(
    plan: &ImportPlan,
    vault_root: &Path,
    policy: ConflictPolicy,
) -> Vec<PreviewEntry> {
    let mut taken: HashSet<PathBuf> = HashSet::new();
    plan.items
        .iter()
        .map(|item| {
            let rel = plan.dest_folder.join(&item.rel_path);
            let exists = vault_root.join(&rel).exists() || taken.contains(&rel);
            let action = if !exists {
                taken.insert(rel.clone());
                PreviewAction::Create
            } else {
                match policy {
                    ConflictPolicy::Skip => PreviewAction::SkipConflict,
                    ConflictPolicy::Rename => {
                        let renamed = unique_rel(&rel, vault_root, &taken);
                        taken.insert(renamed.clone());
                        PreviewAction::RenameTo(renamed)
                    }
                }
            };
            PreviewEntry {
                rel_path: rel,
                kind: item.kind,
                bytes: item.contents.len(),
                action,
            }
        })
        .collect()
}

/// Write the plan into the vault. Never overwrites: each file is
/// created with `create_new`, and a path that appeared between
/// preview and apply is treated as a fresh conflict under `policy`.
/// `progress(done, total, rel_path)` fires after each item.
pub(crate) fn apply(
    plan: &ImportPlan,
    vault_root: &Path,
    policy: ConflictPolicy,
    progress: &mut dyn FnMut(usize, usize, &Path),
) -> ImportReport {
    let mut report = ImportReport {
        warnings: plan.warnings.clone(),
        ..ImportReport::default()
    };
    let total = plan.items.len();
    let mut taken: HashSet<PathBuf> = HashSet::new();
    for (ix, item) in plan.items.iter().enumerate() {
        let rel = plan.dest_folder.join(&item.rel_path);
        // Defence in depth: a planned path must stay inside the vault.
        if !is_safe_rel(&rel) {
            report
                .failed
                .push((rel.clone(), "unsafe destination path".to_string()));
            progress(ix + 1, total, &rel);
            continue;
        }
        let mut target = rel.clone();
        if vault_root.join(&target).exists() || taken.contains(&target) {
            match policy {
                ConflictPolicy::Skip => {
                    report.skipped.push(rel.clone());
                    progress(ix + 1, total, &rel);
                    continue;
                }
                ConflictPolicy::Rename => {
                    target = unique_rel(&rel, vault_root, &taken);
                }
            }
        }
        taken.insert(target.clone());
        let abs = vault_root.join(&target);
        let written = abs
            .parent()
            .map(|parent| std::fs::create_dir_all(parent))
            .unwrap_or(Ok(()))
            .and_then(|()| {
                use std::io::Write as _;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&abs)?;
                file.write_all(&item.contents)
            });
        match written {
            Ok(()) => {
                if target != rel {
                    report.renamed.push((rel.clone(), target.clone()));
                }
                report.created.push(target);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                // Appeared after the check above: still never overwrite.
                report.skipped.push(rel.clone());
            }
            Err(error) => report.failed.push((rel.clone(), error.to_string())),
        }
        progress(ix + 1, total, &rel);
    }
    report
}

/// `Name (2).md`, `Name (3).md`, … — first variant that neither
/// exists on disk nor is already claimed by this import.
fn unique_rel(rel: &Path, vault_root: &Path, taken: &HashSet<PathBuf>) -> PathBuf {
    let stem = rel
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .to_string();
    let ext = rel.extension().and_then(|e| e.to_str()).map(str::to_string);
    let parent = rel.parent().map(Path::to_path_buf).unwrap_or_default();
    for n in 2..10_000 {
        let name = match &ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = parent.join(name);
        if !taken.contains(&candidate) && !vault_root.join(&candidate).exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem} (imported)"))
}

/// A relative path with no `..`, no root, no prefix — safe to join
/// onto the vault root.
fn is_safe_rel(rel: &Path) -> bool {
    !rel.as_os_str().is_empty()
        && rel
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Sanitize one path component into a file name every OS accepts,
/// keeping it recognisable. Empty results become `Untitled`.
pub(crate) fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#' | '^' | '[' | ']' => '-',
            c if (c as u32) < 0x20 => ' ',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim().to_string();
    // Collapse the runs of spaces/dashes the replacement creates at
    // the edges, but keep interior spacing as authored.
    let cleaned = cleaned.trim_matches([' ', '-']).trim().to_string();
    if cleaned.is_empty() {
        "Untitled".to_string()
    } else {
        cleaned.chars().take(180).collect()
    }
}

fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .unwrap_or_default()
}

fn is_asset_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "svg"
            | "bmp"
            | "avif"
            | "mp3"
            | "wav"
            | "ogg"
            | "m4a"
            | "mp4"
            | "mov"
            | "webm"
            | "pdf"
    )
}

/// Every file under `root`, sorted, hidden dirs skipped (`.git`,
/// `.obsidian`, `.mindvault`, … never import).
fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for entry in entries {
            let name = entry
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if entry.is_dir() {
                if !name.starts_with('.') {
                    stack.push(entry);
                }
            } else if entry.is_file() && !name.starts_with('.') {
                out.push(entry);
            }
        }
    }
    out.sort();
    out
}

/// Read a source that may be a folder or a zip into
/// `(relative path, bytes)` pairs, sorted by path.
fn read_source_tree(path: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    if path.is_dir() {
        let mut out = Vec::new();
        for file in walk_files(path) {
            let Ok(rel) = file.strip_prefix(path) else {
                continue;
            };
            match read_capped(&file) {
                Ok(bytes) => out.push((rel.to_path_buf(), bytes)),
                Err(_) => continue,
            }
        }
        return Ok(out);
    }
    if ext_of(path) == "zip" || path.to_string_lossy().to_lowercase().ends_with(".bear2bk") {
        let bytes =
            read_capped(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        return read_zip(&bytes);
    }
    Err(format!(
        "{} is neither a folder nor a .zip export.",
        path.display()
    ))
}

fn read_capped(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_ENTRY_BYTES {
        return Err(format!(
            "{} is larger than the import size cap",
            path.display()
        ));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

fn empty_plan(source: SourceKind, label: String) -> ImportPlan {
    ImportPlan {
        source,
        source_label: label,
        dest_folder: PathBuf::new(),
        items: Vec::new(),
        warnings: Vec::new(),
    }
}

fn source_label(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("import")
        .to_string()
}

/// YAML-quote a frontmatter scalar when it needs it.
fn yaml_scalar(value: &str) -> String {
    let needs = value.is_empty()
        || value.contains([
            ':', '#', '[', ']', '{', '}', ',', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`',
        ])
        || value.starts_with(['-', '?', ' '])
        || value.ends_with(' ');
    if needs {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value.to_string()
    }
}

fn tags_frontmatter(tags: &[String]) -> String {
    if tags.is_empty() {
        return String::new();
    }
    let list = tags
        .iter()
        .map(|t| yaml_scalar(t))
        .collect::<Vec<_>>()
        .join(", ");
    format!("tags: [{list}]\n")
}

// ---- zip (stored + deflate, central directory) ------------------------------

fn zip_entry_names(path: &Path) -> Result<Vec<String>, String> {
    let bytes = read_capped(path)?;
    let entries = zip_central(&bytes)?;
    Ok(entries.into_iter().map(|e| e.name).collect())
}

struct ZipEntry {
    name: String,
    method: u16,
    compressed_size: usize,
    local_offset: usize,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    bytes
        .get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// Parse the central directory. ZIP64 archives (exports past 4 GiB)
/// are refused with a clear message rather than misread.
fn zip_central(bytes: &[u8]) -> Result<Vec<ZipEntry>, String> {
    // End of central directory: scan back over the optional comment.
    let mut eocd = None;
    if bytes.len() >= 22 {
        let start = bytes.len().saturating_sub(22 + 65_535);
        for at in (start..=bytes.len() - 22).rev() {
            if u32_at(bytes, at) == Some(0x0605_4b50) {
                eocd = Some(at);
                break;
            }
        }
    }
    let eocd = eocd.ok_or("not a zip file (no end-of-central-directory record)")?;
    let count = u16_at(bytes, eocd + 10).unwrap_or(0) as usize;
    let cd_offset = u32_at(bytes, eocd + 16).unwrap_or(0) as usize;
    if count == 0xFFFF || cd_offset == 0xFFFF_FFFF {
        return Err("ZIP64 export — unzip it first and import the folder".to_string());
    }
    let mut entries = Vec::new();
    let mut at = cd_offset;
    for _ in 0..count {
        if u32_at(bytes, at) != Some(0x0201_4b50) {
            return Err("corrupt zip central directory".to_string());
        }
        let method = u16_at(bytes, at + 10).unwrap_or(0);
        let compressed_size = u32_at(bytes, at + 20).unwrap_or(0) as usize;
        let name_len = u16_at(bytes, at + 28).unwrap_or(0) as usize;
        let extra_len = u16_at(bytes, at + 30).unwrap_or(0) as usize;
        let comment_len = u16_at(bytes, at + 32).unwrap_or(0) as usize;
        let local_offset = u32_at(bytes, at + 42).unwrap_or(0) as usize;
        let name_bytes = bytes
            .get(at + 46..at + 46 + name_len)
            .ok_or("corrupt zip entry name")?;
        let name = String::from_utf8_lossy(name_bytes).replace('\\', "/");
        entries.push(ZipEntry {
            name,
            method,
            compressed_size,
            local_offset,
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

/// Read every file entry of a zip. Directory entries, `__MACOSX`
/// noise and unsafe paths (`..`, absolute) are dropped.
fn read_zip(bytes: &[u8]) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    let mut out = Vec::new();
    for entry in zip_central(bytes)? {
        if entry.name.ends_with('/') || entry.name.starts_with("__MACOSX/") {
            continue;
        }
        let rel = PathBuf::from(&entry.name);
        if !is_safe_rel(&rel) {
            continue;
        }
        let at = entry.local_offset;
        if u32_at(bytes, at) != Some(0x0403_4b50) {
            return Err(format!("corrupt zip local header for {}", entry.name));
        }
        let name_len = u16_at(bytes, at + 26).unwrap_or(0) as usize;
        let extra_len = u16_at(bytes, at + 28).unwrap_or(0) as usize;
        let data_at = at + 30 + name_len + extra_len;
        let data = bytes
            .get(data_at..data_at + entry.compressed_size)
            .ok_or_else(|| format!("truncated zip entry {}", entry.name))?;
        let contents = match entry.method {
            0 => data.to_vec(),
            8 => {
                let mut decoder = flate2::read::DeflateDecoder::new(data);
                let mut buf = Vec::new();
                let mut limited = decoder.by_ref().take(MAX_ENTRY_BYTES + 1);
                limited
                    .read_to_end(&mut buf)
                    .map_err(|e| format!("could not inflate {}: {e}", entry.name))?;
                if buf.len() as u64 > MAX_ENTRY_BYTES {
                    return Err(format!("{} exceeds the import size cap", entry.name));
                }
                buf
            }
            other => {
                return Err(format!(
                    "{} uses zip compression method {other}, which MindVault cannot read — unzip it first and import the folder",
                    entry.name
                ));
            }
        };
        out.push((rel, contents));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

// ---- small decoders ---------------------------------------------------------

/// Standard base64 (ENEX resources), whitespace-tolerant.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for byte in text.bytes() {
        if byte == b'=' {
            break;
        }
        let Some(v) = value(byte) else {
            if byte.is_ascii_whitespace() {
                continue;
            }
            return None;
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// RFC-4180-ish CSV: quoted fields, `""` escapes, CRLF or LF rows.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
        } else {
            match c {
                '"' if field.is_empty() => quoted = true,
                ',' => row.push(std::mem::take(&mut field)),
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                '\r' => {}
                _ => field.push(c),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.into_iter()
        .filter(|r| r.iter().any(|c| !c.trim().is_empty()))
        .collect()
}

/// Percent-decode a link target (`My%20Note.md` → `My Note.md`).
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Rewrite relative markdown links whose target is being imported
/// into wikilinks (`[text](Folder/Note.md)` → `[[Note|text]]`,
/// `![alt](img.png)` → `![[img.png]]`). External URLs, anchors and
/// links to files outside the import are left exactly as authored.
/// `resolve` maps a decoded link target (relative to the note) to
/// the imported note/asset stem, when it imports.
fn rewrite_links(text: &str, resolve: &dyn Fn(&str) -> Option<(String, bool)>) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Find `](` … `)` with a preceding `[label]`.
        if bytes[i] == b']'
            && bytes.get(i + 1) == Some(&b'(')
            && let Some(close) = text[i + 2..].find(')')
        {
            let raw_target = &text[i + 2..i + 2 + close];
            let target = raw_target
                .trim()
                .trim_matches(['<', '>'])
                .split_whitespace()
                .next()
                .unwrap_or_default();
            let is_external =
                target.contains("://") || target.starts_with("mailto:") || target.starts_with('#');
            if !is_external && !target.is_empty() {
                let decoded = percent_decode(target);
                let (path_part, _anchor) = match decoded.split_once('#') {
                    Some((p, a)) => (p.to_string(), Some(a.to_string())),
                    None => (decoded.clone(), None),
                };
                if let Some((stem, is_asset)) = resolve(&path_part) {
                    // Recover the label: scan back to the matching `[`.
                    let label_start = out.rfind('[');
                    if let Some(start) = label_start {
                        let label = out[start + 1..].to_string();
                        let embed = start > 0 && out.as_bytes()[start - 1] == b'!';
                        out.truncate(if embed { start - 1 } else { start });
                        if is_asset || embed {
                            out.push_str(&format!("![[{stem}]]"));
                        } else if label.trim().is_empty() || label.trim() == stem {
                            out.push_str(&format!("[[{stem}]]"));
                        } else {
                            out.push_str(&format!("[[{stem}|{}]]", label.trim()));
                        }
                        i += 2 + close + 1;
                        continue;
                    }
                }
            }
        }
        // Push one full char.
        let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Normalise a link target relative to a note's folder into a
/// vault-style relative path string for lookup (`a/../b.md` → `b.md`).
fn normalise_rel(base_dir: &Path, target: &str) -> String {
    let mut parts: Vec<String> = base_dir
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => None,
        })
        .collect();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other.to_string()),
        }
    }
    parts.join("/")
}

// ---- generic markdown folder ------------------------------------------------

fn plan_markdown_folder(path: &Path) -> Result<ImportPlan, String> {
    let tree = read_source_tree(path)?;
    let mut plan = empty_plan(SourceKind::MarkdownFolder, source_label(path));
    // Lookup for link rewriting: normalised source path -> stem.
    let mut by_path: HashMap<String, (String, bool)> = HashMap::new();
    for (rel, _) in &tree {
        let ext = ext_of(rel);
        let stem = rel
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        if ext == "md" || ext == "markdown" {
            by_path.insert(
                normalise_rel(Path::new(""), &rel.to_string_lossy()),
                (stem, false),
            );
        } else if is_asset_ext(&ext) {
            let name = rel
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string();
            by_path.insert(
                normalise_rel(Path::new(""), &rel.to_string_lossy()),
                (name, true),
            );
        }
    }
    for (rel, bytes) in tree {
        let ext = ext_of(&rel);
        if ext == "md" || ext == "markdown" || ext == "txt" {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let base = rel.parent().map(Path::to_path_buf).unwrap_or_default();
            let rewritten = rewrite_links(&text, &|target| {
                by_path
                    .get(&normalise_rel(&base, target))
                    .cloned()
                    .or_else(|| {
                        // Bare file name links (`[x](Note.md)`).
                        let name = target.rsplit('/').next().unwrap_or(target);
                        by_path
                            .iter()
                            .find(|(k, _)| k.rsplit('/').next() == Some(name))
                            .map(|(_, v)| v.clone())
                    })
            });
            let mut dest = rel;
            dest.set_extension("md");
            plan.items.push(ImportItem {
                rel_path: dest,
                contents: rewritten.into_bytes(),
                kind: "note",
            });
        } else if is_asset_ext(&ext) || ext == "base" || ext == "canvas" || ext == "todo" {
            plan.items.push(ImportItem {
                rel_path: rel,
                contents: bytes,
                kind: "asset",
            });
        } else {
            plan.warnings
                .push(format!("Skipped {} (unsupported file type)", rel.display()));
        }
    }
    Ok(plan)
}

// ---- Notion -----------------------------------------------------------------

/// Notion appends ` <32 hex chars>` to exported file names; strip it.
fn notion_clean_stem(stem: &str) -> String {
    if let Some((head, tail)) = stem.rsplit_once(' ')
        && tail.len() == 32
        && tail.chars().all(|c| c.is_ascii_hexdigit())
    {
        return head.trim().to_string();
    }
    stem.to_string()
}

fn plan_notion(path: &Path) -> Result<ImportPlan, String> {
    let tree = read_source_tree(path)?;
    let mut plan = empty_plan(SourceKind::Notion, source_label(path));
    // Source path (normalised) -> cleaned destination path.
    let mut dest_of: HashMap<String, PathBuf> = HashMap::new();
    for (rel, _) in &tree {
        let ext = ext_of(rel);
        if !matches!(ext.as_str(), "md" | "csv") && !is_asset_ext(&ext) {
            continue;
        }
        let parent = rel.parent().map(Path::to_path_buf).unwrap_or_default();
        let cleaned_parent: PathBuf = parent
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => {
                    Some(sanitize_name(&notion_clean_stem(&s.to_string_lossy())))
                }
                Component::Prefix(_)
                | Component::RootDir
                | Component::CurDir
                | Component::ParentDir => None,
            })
            .collect();
        let stem = rel.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let dest = cleaned_parent.join(format!(
            "{}.{}",
            sanitize_name(&notion_clean_stem(stem)),
            if ext == "csv" { "md" } else { &ext }
        ));
        dest_of.insert(normalise_rel(Path::new(""), &rel.to_string_lossy()), dest);
    }
    let lookup = |base: &Path, target: &str| -> Option<(String, bool)> {
        let key = normalise_rel(base, target);
        let dest = dest_of.get(&key).or_else(|| {
            // Notion links sometimes drop the hash or the folder.
            let name = target.rsplit('/').next().unwrap_or(target);
            let stem_of = |file: &str| {
                let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
                notion_clean_stem(stem)
            };
            let clean = stem_of(name);
            dest_of
                .iter()
                .find(|(k, _)| {
                    let kname = k.rsplit('/').next().unwrap_or(k);
                    stem_of(kname) == clean || kname == name
                })
                .map(|(_, v)| v)
        })?;
        let ext = ext_of(dest);
        if is_asset_ext(&ext) {
            Some((
                dest.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_string(),
                true,
            ))
        } else {
            Some((
                dest.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string(),
                false,
            ))
        }
    };
    for (rel, bytes) in tree {
        let ext = ext_of(&rel);
        let key = normalise_rel(Path::new(""), &rel.to_string_lossy());
        match ext.as_str() {
            "md" => {
                let Some(dest) = dest_of.get(&key).cloned() else {
                    continue;
                };
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let base = rel.parent().map(Path::to_path_buf).unwrap_or_default();
                let rewritten = rewrite_links(&text, &|t| lookup(&base, t));
                plan.items.push(ImportItem {
                    rel_path: dest,
                    contents: rewritten.into_bytes(),
                    kind: "note",
                });
            }
            "csv" => {
                let Some(dest) = dest_of.get(&key).cloned() else {
                    continue;
                };
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let rows = parse_csv(&text);
                let title = dest
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Database")
                    .to_string();
                plan.items.push(ImportItem {
                    rel_path: dest.clone(),
                    contents: csv_table_note(&title, &rows).into_bytes(),
                    kind: "table",
                });
                // Bases-ish: a `.base` table view over the folder the
                // database rows would live in, so the import opens as
                // a database, not only as a static table.
                let mut base_path = dest;
                base_path.set_extension("base");
                plan.items.push(ImportItem {
                    rel_path: base_path,
                    contents: notion_base_yaml(&title).into_bytes(),
                    kind: "base",
                });
            }
            _ if is_asset_ext(&ext) => {
                if let Some(dest) = dest_of.get(&key).cloned() {
                    plan.items.push(ImportItem {
                        rel_path: dest,
                        contents: bytes,
                        kind: "asset",
                    });
                }
            }
            _ => plan
                .warnings
                .push(format!("Skipped {} (unsupported file type)", rel.display())),
        }
    }
    Ok(plan)
}

/// A Notion database CSV as a markdown table note. Cell pipes and
/// newlines are escaped so the table stays one row per record.
fn csv_table_note(title: &str, rows: &[Vec<String>]) -> String {
    let mut out = format!("# {title}\n\n");
    if rows.is_empty() {
        out.push_str("_(empty database)_\n");
        return out;
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let cell = |row: &[String], ix: usize| -> String {
        row.get(ix)
            .map(|c| c.trim().replace('|', "\\|").replace(['\n', '\r'], "<br>"))
            .unwrap_or_default()
    };
    let header: Vec<String> = (0..width).map(|ix| cell(&rows[0], ix)).collect();
    out.push_str(&format!("| {} |\n", header.join(" | ")));
    out.push_str(&format!("|{}|\n", " --- |".repeat(width)));
    for row in &rows[1..] {
        let cells: Vec<String> = (0..width).map(|ix| cell(row, ix)).collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
    }
    out
}

fn notion_base_yaml(title: &str) -> String {
    format!(
        "filters:\n  and:\n    - file.inFolder(\"{}\")\nviews:\n  - type: table\n    name: {}\n    order:\n      - file.name\n",
        title.replace('"', "'"),
        yaml_scalar(title)
    )
}

// ---- Evernote (.enex) -------------------------------------------------------

/// Extract `<tag>…</tag>` bodies (CDATA unwrapped) from ENEX XML.
/// ENEX is machine-written with a fixed shape, so a scanner beats
/// pulling in an XML parser; nested same-name tags do not occur in
/// the fields read here.
fn xml_bodies<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    // Open tag may carry attributes (`<data encoding="base64">`).
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after_open = &rest[start + open.len()..];
        // The next char must end the tag name (not `<resource-…`).
        if !after_open.starts_with(['>', ' ', '\t', '\n', '\r']) {
            rest = after_open;
            continue;
        }
        let Some(tag_end) = after_open.find('>') else {
            break;
        };
        if after_open[..tag_end].ends_with('/') {
            rest = &after_open[tag_end + 1..];
            continue;
        }
        let after = &after_open[tag_end + 1..];
        let Some(end) = after.find(&close) else {
            break;
        };
        out.push(unwrap_cdata(after[..end].trim()));
        rest = &after[end + close.len()..];
    }
    out
}

fn xml_first<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    xml_bodies(xml, tag).into_iter().next()
}

fn unwrap_cdata(text: &str) -> &str {
    text.strip_prefix("<![CDATA[")
        .and_then(|t| t.strip_suffix("]]>"))
        .unwrap_or(text)
        .trim()
}

/// Split ENEX into `<note>…</note>` chunks.
fn enex_notes(xml: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<note>") {
        let after = &rest[start..];
        let Some(end) = after.find("</note>") else {
            break;
        };
        out.push(&after[..end + "</note>".len()]);
        rest = &after[end + "</note>".len()..];
    }
    out
}

/// ENML/XHTML → markdown: block tags become blank lines, lists keep
/// their bullets, links and emphasis survive, everything else is
/// stripped to its text. `<en-media hash="…">` becomes an embed of
/// the decoded resource named by `media` (hash → file name).
fn enml_to_markdown(enml: &str, media: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = enml;
    let mut list_depth = 0usize;
    while let Some(open) = rest.find('<') {
        out.push_str(&decode_entities(&rest[..open]));
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        let tag = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        let (closing, name, attrs) = parse_tag(tag);
        match (closing, name.as_str()) {
            (false, "br") => out.push('\n'),
            (false, "p" | "div") => {
                if !out.ends_with("\n\n") && !out.is_empty() {
                    out.push_str("\n\n");
                }
            }
            (true, "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote") => {
                out.push_str("\n\n");
            }
            (false, "h1") => out.push_str("\n\n# "),
            (false, "h2") => out.push_str("\n\n## "),
            (false, "h3") => out.push_str("\n\n### "),
            (false, "h4" | "h5" | "h6") => out.push_str("\n\n#### "),
            (false, "ul" | "ol") => list_depth += 1,
            (true, "ul" | "ol") => list_depth = list_depth.saturating_sub(1),
            (false, "li") => {
                out.push('\n');
                out.push_str(&"  ".repeat(list_depth.saturating_sub(1)));
                out.push_str("- ");
            }
            (false, "b" | "strong") => out.push_str("**"),
            (true, "b" | "strong") => out.push_str("**"),
            (false, "i" | "em") => out.push('*'),
            (true, "i" | "em") => out.push('*'),
            (false, "code") => out.push('`'),
            (true, "code") => out.push('`'),
            (false, "a") => {
                if let Some(href) = attr_value(attrs, "href") {
                    out.push('[');
                    // Link text follows as normal text; the closing
                    // tag appends the target. Stash via a marker the
                    // closer replaces — simpler: emit inline now by
                    // peeking the text up to </a>.
                    if let Some(end) = rest.find("</a>") {
                        let label = strip_tags(&rest[..end]);
                        out.push_str(&decode_entities(label.trim()));
                        out.push_str(&format!("]({href})"));
                        rest = &rest[end + "</a>".len()..];
                    } else {
                        out.push_str(&format!("]({href})"));
                    }
                }
            }
            (false, "en-media") => {
                if let Some(hash) = attr_value(attrs, "hash")
                    && let Some(file) = media.get(&hash)
                {
                    out.push_str(&format!("\n\n![[{file}]]\n\n"));
                }
            }
            (false, "en-todo") => {
                let checked = attr_value(attrs, "checked").as_deref() == Some("true");
                out.push_str(if checked { "- [x] " } else { "- [ ] " });
            }
            _ => {}
        }
    }
    out.push_str(&decode_entities(rest));
    // Collapse 3+ blank lines; trim the ends.
    let mut cleaned = String::new();
    let mut blank_run = 0;
    for line in out.lines() {
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue;
            }
        } else {
            blank_run = 0;
        }
        cleaned.push_str(line.trim_end());
        cleaned.push('\n');
    }
    cleaned.trim().to_string()
}

fn parse_tag(tag: &str) -> (bool, String, &str) {
    let tag = tag.trim();
    let (closing, tag) = match tag.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, tag),
    };
    let name_end = tag
        .find(|c: char| c.is_whitespace() || c == '/')
        .unwrap_or(tag.len());
    (
        closing,
        tag[..name_end].to_lowercase(),
        tag[name_end..].trim(),
    )
}

fn attr_value(attrs: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{name}={quote}");
        if let Some(start) = attrs.find(&needle) {
            let after = &attrs[start + needle.len()..];
            if let Some(end) = after.find(quote) {
                return Some(decode_entities(&after[..end]));
            }
        }
    }
    None
}

fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        match rest[open..].find('>') {
            Some(close) => rest = &rest[open + close + 1..],
            None => break,
        }
    }
    out.push_str(rest);
    out
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp..];
        let Some(semi) = after.find(';').filter(|at| *at <= 10) else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        let entity = &after[1..semi];
        let decoded = match entity {
            "amp" => Some("&".to_string()),
            "lt" => Some("<".to_string()),
            "gt" => Some(">".to_string()),
            "quot" => Some("\"".to_string()),
            "apos" => Some("'".to_string()),
            "nbsp" => Some(" ".to_string()),
            _ => entity
                .strip_prefix("#x")
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32)
                .map(|c| c.to_string()),
        };
        match decoded {
            Some(text) => out.push_str(&text),
            None => out.push_str(&after[..=semi]),
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    out
}

/// Evernote timestamps are `20240102T030405Z`.
fn enex_date(raw: &str) -> String {
    let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    if digits.len() >= 8 {
        format!("{}-{}-{}", &digits[0..4], &digits[4..6], &digits[6..8])
    } else {
        String::new()
    }
}

fn plan_evernote(path: &Path) -> Result<ImportPlan, String> {
    let xml = std::fs::read_to_string(path)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let mut plan = empty_plan(SourceKind::Evernote, source_label(path));
    for note in enex_notes(&xml) {
        let title = xml_first(note, "title")
            .map(|t| decode_entities(t))
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Untitled".to_string());
        let stem = sanitize_name(&title);
        // Resources first, so en-media hashes resolve to file names.
        let mut media: HashMap<String, String> = HashMap::new();
        for resource in xml_bodies(note, "resource") {
            let Some(data) = xml_first(resource, "data") else {
                continue;
            };
            let mime = xml_first(resource, "mime").unwrap_or("application/octet-stream");
            let file_name = xml_first(resource, "file-name")
                .map(|n| sanitize_name(&decode_entities(n)))
                .unwrap_or_else(|| {
                    let ext = mime.rsplit('/').next().unwrap_or("bin");
                    format!("{stem} attachment.{ext}")
                });
            // en-media references the resource by MD5 of its bytes
            // (matched below); unmatched resources embed after the body.
            match base64_decode(data) {
                Some(bytes) => {
                    // en-media names the resource by MD5 of its bytes.
                    media.insert(md5_hex(&bytes), file_name.clone());
                    plan.items.push(ImportItem {
                        rel_path: PathBuf::from("attachments").join(&file_name),
                        contents: bytes,
                        kind: "asset",
                    });
                }
                None => plan
                    .warnings
                    .push(format!("{title}: attachment {file_name} did not decode")),
            }
            // Remember for the embed-after-body fallback.
            media
                .entry(format!("__file__{file_name}"))
                .or_insert(file_name);
        }
        let content = xml_first(note, "content").unwrap_or_default();
        let mut body = enml_to_markdown(content, &media);
        // Resources whose en-media hash could not be matched still
        // belong to the note: embed them at the end.
        let files: Vec<String> = media
            .iter()
            .filter(|(k, _)| k.starts_with("__file__"))
            .map(|(_, v)| v.clone())
            .collect();
        for file in files {
            if !body.contains(&format!("![[{file}]]")) {
                body.push_str(&format!("\n\n![[{file}]]"));
            }
        }
        let tags: Vec<String> = xml_bodies(note, "tag")
            .into_iter()
            .map(|t| decode_entities(t).trim().replace(' ', "-"))
            .filter(|t| !t.is_empty())
            .collect();
        let mut head = String::from("---\n");
        if !tags.is_empty() {
            head.push_str(&tags_frontmatter(&tags));
        }
        let created = xml_first(note, "created")
            .map(enex_date)
            .unwrap_or_default();
        let updated = xml_first(note, "updated")
            .map(enex_date)
            .unwrap_or_default();
        if !created.is_empty() {
            head.push_str(&format!("created: {created}\n"));
        }
        if !updated.is_empty() {
            head.push_str(&format!("updated: {updated}\n"));
        }
        if head == "---\n" {
            head.clear();
        } else {
            head.push_str("---\n\n");
        }
        plan.items.push(ImportItem {
            rel_path: PathBuf::from(format!("{stem}.md")),
            contents: format!("{head}# {title}\n\n{body}\n").into_bytes(),
            kind: "note",
        });
    }
    if plan.items.iter().all(|i| i.kind != "note") {
        return Err("No <note> entries found — is this an Evernote .enex export?".to_string());
    }
    Ok(plan)
}

// ---- Bear -------------------------------------------------------------------

fn plan_bear(path: &Path) -> Result<ImportPlan, String> {
    let tree = read_source_tree(path)?;
    let mut plan = empty_plan(SourceKind::Bear, source_label(path));
    // Bear backup: `<Title>.textbundle/text.md` + `assets/…`.
    // Plain export: loose `.md`/`.txt` with sibling assets.
    let mut bundles: BTreeMap<String, Vec<(PathBuf, Vec<u8>)>> = BTreeMap::new();
    let mut loose: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for (rel, bytes) in tree {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if let Some(at) = rel_str.find(".textbundle/") {
            bundles
                .entry(rel_str[..at].to_string())
                .or_default()
                .push((rel, bytes));
        } else {
            loose.push((rel, bytes));
        }
    }
    for (bundle, files) in bundles {
        let title = bundle.rsplit('/').next().unwrap_or(&bundle).to_string();
        let stem = sanitize_name(&title);
        let mut body = String::new();
        for (rel, bytes) in &files {
            let name = rel.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if name == "text.md" || name == "text.txt" {
                body = String::from_utf8_lossy(bytes).into_owned();
            } else if is_asset_ext(&ext_of(rel)) {
                plan.items.push(ImportItem {
                    rel_path: PathBuf::from("attachments").join(name),
                    contents: bytes.clone(),
                    kind: "asset",
                });
            }
            // info.json (Bear metadata) is intentionally not imported.
        }
        if body.is_empty() {
            plan.warnings
                .push(format!("{title}: empty Bear note skipped"));
            continue;
        }
        // Bear asset links are `![](assets/name.png)`; point them at
        // the copied attachment.
        let body = rewrite_links(&body, &|target| {
            let name = target.rsplit('/').next().unwrap_or(target);
            is_asset_ext(&ext_of(Path::new(name))).then(|| (name.to_string(), true))
        });
        plan.items.push(ImportItem {
            rel_path: PathBuf::from(format!("{stem}.md")),
            contents: body.into_bytes(),
            kind: "note",
        });
    }
    if plan.items.is_empty() {
        // Loose folder: same shape as a markdown folder, but Bear
        // `.txt` notes and `#tag` lines need no conversion.
        for (rel, bytes) in loose {
            let ext = ext_of(&rel);
            if ext == "md" || ext == "txt" {
                let mut dest = rel;
                dest.set_extension("md");
                plan.items.push(ImportItem {
                    rel_path: dest,
                    contents: bytes,
                    kind: "note",
                });
            } else if is_asset_ext(&ext) {
                plan.items.push(ImportItem {
                    rel_path: rel,
                    contents: bytes,
                    kind: "asset",
                });
            }
        }
    }
    Ok(plan)
}

// ---- Roam -------------------------------------------------------------------

fn plan_roam(path: &Path) -> Result<ImportPlan, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("Roam JSON did not parse: {e}"))?;
    let pages = value
        .as_array()
        .ok_or("Roam export should be a JSON array of pages")?;
    let mut plan = empty_plan(SourceKind::Roam, source_label(path));
    // uid -> page title, for ((block refs)) that name a page uid.
    let mut uid_title: HashMap<String, String> = HashMap::new();
    for page in pages {
        if let (Some(uid), Some(title)) = (
            page.get("uid").and_then(|v| v.as_str()),
            page.get("title").and_then(|v| v.as_str()),
        ) {
            uid_title.insert(uid.to_string(), title.to_string());
        }
    }
    for page in pages {
        let Some(title) = page.get("title").and_then(|v| v.as_str()) else {
            continue;
        };
        let mut body = String::new();
        if let Some(children) = page.get("children").and_then(|v| v.as_array()) {
            for child in children {
                roam_block(child, 0, &uid_title, &mut body);
            }
        }
        let stem = sanitize_name(title);
        plan.items.push(ImportItem {
            rel_path: PathBuf::from(format!("{stem}.md")),
            contents: format!("# {title}\n\n{body}").into_bytes(),
            kind: "note",
        });
    }
    Ok(plan)
}

fn roam_block(
    block: &serde_json::Value,
    depth: usize,
    uid_title: &HashMap<String, String>,
    out: &mut String,
) {
    let raw = block
        .get("string")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let text = roam_text(raw, uid_title);
    let indent = "  ".repeat(depth);
    if text.trim().is_empty() {
        // Keep structure: an empty block still parents its children.
        if block.get("children").is_some() {
            out.push_str(&format!("{indent}- \n"));
        }
    } else if depth == 0 && !text.starts_with(['-', '#']) {
        out.push_str(&format!("{text}\n\n"));
    } else {
        out.push_str(&format!("{indent}- {text}\n"));
    }
    if let Some(children) = block.get("children").and_then(|v| v.as_array()) {
        for child in children {
            roam_block(child, depth + 1, uid_title, out);
        }
    }
}

/// Roam inline syntax → markdown: `((uid))` refs, `{{[[TODO]]}}`,
/// `^^highlight^^`, `__italic__`. `[[page]]` links already match.
fn roam_text(raw: &str, uid_title: &HashMap<String, String>) -> String {
    let mut text = raw.to_string();
    text = text.replace("{{[[TODO]]}}", "- [ ]");
    text = text.replace("{{[[DONE]]}}", "- [x]");
    text = text.replace("^^", "==");
    // ((uid)) -> [[Title]] when the uid is a page, else keep visible.
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("((") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("))") {
            Some(end) => {
                let uid = &after[..end];
                match uid_title.get(uid) {
                    Some(title) => out.push_str(&format!("[[{title}]]")),
                    None => out.push_str(&format!("(({}))", uid)),
                }
                rest = &after[end + 2..];
            }
            None => {
                out.push_str("((");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

// ---- Google Keep ------------------------------------------------------------

fn plan_keep(path: &Path) -> Result<ImportPlan, String> {
    let tree = read_source_tree(path)?;
    let mut plan = empty_plan(SourceKind::GoogleKeep, source_label(path));
    // Attachments first so notes can embed by file name.
    let mut asset_names: HashSet<String> = HashSet::new();
    for (rel, bytes) in &tree {
        if is_asset_ext(&ext_of(rel)) {
            let name = rel
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string();
            asset_names.insert(name.clone());
            plan.items.push(ImportItem {
                rel_path: PathBuf::from("attachments").join(&name),
                contents: bytes.clone(),
                kind: "asset",
            });
        }
    }
    let mut trashed = 0usize;
    for (rel, bytes) in &tree {
        if ext_of(rel) != "json" {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
            plan.warnings
                .push(format!("Skipped {} (not valid JSON)", rel.display()));
            continue;
        };
        if value.get("isTrashed").and_then(|v| v.as_bool()) == Some(true) {
            trashed += 1;
            continue;
        }
        let title = value
            .get("title")
            .and_then(|v| v.as_str())
            .filter(|t| !t.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                rel.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Keep note")
                    .to_string()
            });
        let mut body = String::new();
        if let Some(text) = value.get("textContent").and_then(|v| v.as_str()) {
            body.push_str(text.trim());
            body.push('\n');
        }
        if let Some(list) = value.get("listContent").and_then(|v| v.as_array()) {
            for item in list {
                let text = item
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let checked = item
                    .get("isChecked")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                body.push_str(&format!("- [{}] {text}\n", if checked { "x" } else { " " }));
            }
        }
        if let Some(attachments) = value.get("attachments").and_then(|v| v.as_array()) {
            for attachment in attachments {
                if let Some(file) = attachment.get("filePath").and_then(|v| v.as_str()) {
                    let name = file.rsplit('/').next().unwrap_or(file);
                    if asset_names.contains(name) {
                        body.push_str(&format!("\n![[{name}]]\n"));
                    } else {
                        plan.warnings
                            .push(format!("{title}: attachment {name} missing from export"));
                    }
                }
            }
        }
        let tags: Vec<String> = value
            .get("labels")
            .and_then(|v| v.as_array())
            .map(|labels| {
                labels
                    .iter()
                    .filter_map(|l| l.get("name").and_then(|n| n.as_str()))
                    .map(|n| n.trim().replace(' ', "-"))
                    .filter(|n| !n.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let pinned = value.get("isPinned").and_then(|v| v.as_bool()) == Some(true);
        let archived = value.get("isArchived").and_then(|v| v.as_bool()) == Some(true);
        let mut head = String::from("---\n");
        head.push_str(&tags_frontmatter(&tags));
        if pinned {
            head.push_str("pinned: true\n");
        }
        if archived {
            head.push_str("archived: true\n");
        }
        if head == "---\n" {
            head.clear();
        } else {
            head.push_str("---\n\n");
        }
        plan.items.push(ImportItem {
            rel_path: PathBuf::from(format!("{}.md", sanitize_name(&title))),
            contents: format!("{head}# {title}\n\n{}\n", body.trim()).into_bytes(),
            kind: "note",
        });
    }
    if trashed > 0 {
        plan.warnings
            .push(format!("{trashed} trashed Keep note(s) not imported"));
    }
    Ok(plan)
}

// ---- Zotero -----------------------------------------------------------------

fn plan_zotero(path: &Path) -> Result<ImportPlan, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let entries = if ext_of(path) == "json" || text.trim_start().starts_with(['[', '{']) {
        zotero_json_entries(&text)?
    } else {
        bibtex_entries(&text)
    };
    let mut plan = empty_plan(SourceKind::Zotero, source_label(path));
    for entry in entries {
        let title = entry
            .fields
            .get("title")
            .cloned()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| entry.key.clone());
        let authors = entry
            .fields
            .get("author")
            .map(|a| {
                a.split(" and ")
                    .map(|name| name.trim().replace(',', ""))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let year = entry
            .fields
            .get("year")
            .or_else(|| entry.fields.get("date"))
            .map(|d| d.chars().take(4).collect::<String>())
            .unwrap_or_default();
        let stem = if year.is_empty() {
            sanitize_name(&entry.key)
        } else {
            sanitize_name(&format!("{} {}", entry.key, year))
        };
        let mut note = String::from("---\n");
        note.push_str(&format!("citekey: {}\n", yaml_scalar(&entry.key)));
        note.push_str(&format!("type: {}\n", yaml_scalar(&entry.kind)));
        if !authors.is_empty() {
            note.push_str(&format!("authors: {}\n", yaml_scalar(&authors)));
        }
        if !year.is_empty() {
            note.push_str(&format!("year: {year}\n"));
        }
        for field in ["doi", "url", "journal", "booktitle", "publisher"] {
            if let Some(value) = entry.fields.get(field).filter(|v| !v.trim().is_empty()) {
                note.push_str(&format!("{field}: {}\n", yaml_scalar(value.trim())));
            }
        }
        note.push_str("tags: [literature]\n---\n\n");
        note.push_str(&format!("# {title}\n\n"));
        if !authors.is_empty() || !year.is_empty() {
            note.push_str(&format!("{authors} ({year})\n\n"));
        }
        if let Some(abstract_text) = entry
            .fields
            .get("abstract")
            .filter(|a| !a.trim().is_empty())
        {
            note.push_str(&format!("## Abstract\n\n{}\n\n", abstract_text.trim()));
        }
        note.push_str("## Notes\n\n");
        plan.items.push(ImportItem {
            rel_path: PathBuf::from(format!("{stem}.md")),
            contents: note.into_bytes(),
            kind: "note",
        });
    }
    if plan.items.is_empty() {
        return Err("No bibliography entries found in the Zotero export.".to_string());
    }
    Ok(plan)
}

struct BibEntry {
    key: String,
    kind: String,
    fields: BTreeMap<String, String>,
}

/// BibTeX: `@type{key, field = {value}, …}` with brace nesting and
/// quoted values. `@string`/`@comment`/`@preamble` are skipped.
fn bibtex_entries(text: &str) -> Vec<BibEntry> {
    let mut entries = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'@' {
            i += 1;
            continue;
        }
        let rest = &text[i + 1..];
        let Some(open) = rest.find('{') else {
            break;
        };
        let kind = rest[..open].trim().to_lowercase();
        // Find the matching close brace.
        let mut depth = 0i32;
        let mut end = None;
        for (at, c) in rest[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(open + at);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            break;
        };
        let inner = &rest[open + 1..end];
        i += 1 + end + 1;
        if matches!(kind.as_str(), "string" | "comment" | "preamble") || kind.is_empty() {
            continue;
        }
        let Some((key, fields_text)) = inner.split_once(',') else {
            continue;
        };
        let mut fields = BTreeMap::new();
        for (name, value) in bibtex_fields(fields_text) {
            fields.insert(name, value);
        }
        entries.push(BibEntry {
            key: key.trim().to_string(),
            kind,
            fields,
        });
    }
    entries
}

fn bibtex_fields(text: &str) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches([',', ' ', '\n', '\r', '\t']);
        if rest.is_empty() {
            break;
        }
        let Some(eq) = rest.find('=') else {
            break;
        };
        let name = rest[..eq].trim().to_lowercase();
        let after = rest[eq + 1..].trim_start();
        let (value, consumed) = if let Some(stripped) = after.strip_prefix('{') {
            let mut depth = 1i32;
            let mut end = stripped.len();
            for (at, c) in stripped.char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = at;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            (stripped[..end].to_string(), 1 + end + 1)
        } else if let Some(stripped) = after.strip_prefix('"') {
            match stripped.find('"') {
                Some(end) => (stripped[..end].to_string(), 1 + end + 1),
                None => (stripped.to_string(), after.len()),
            }
        } else {
            let end = after.find(',').unwrap_or(after.len());
            (after[..end].trim().to_string(), end)
        };
        if !name.is_empty() {
            fields.push((name, clean_bibtex_value(&value)));
        }
        rest = &after[consumed.min(after.len())..];
    }
    fields
}

fn clean_bibtex_value(value: &str) -> String {
    value
        .replace(['{', '}'], "")
        .replace("\\&", "&")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Zotero JSON (native export) and CSL JSON, normalised into the
/// same entry shape as BibTeX.
fn zotero_json_entries(text: &str) -> Result<Vec<BibEntry>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("Zotero JSON did not parse: {e}"))?;
    let items: Vec<&serde_json::Value> = match &value {
        serde_json::Value::Array(items) => items.iter().collect(),
        serde_json::Value::Object(_) => vec![&value],
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => {
            return Err("Zotero JSON should be an array of items".to_string());
        }
    };
    let mut entries = Vec::new();
    for item in items {
        let get = |keys: &[&str]| -> Option<String> {
            keys.iter()
                .find_map(|k| item.get(k).and_then(|v| v.as_str()))
                .map(str::to_string)
        };
        let key = get(&["citation-key", "citationKey", "key", "id"])
            .unwrap_or_else(|| "untitled".to_string());
        let kind = get(&["type", "itemType"]).unwrap_or_else(|| "misc".to_string());
        let mut fields = BTreeMap::new();
        if let Some(title) = get(&["title"]) {
            fields.insert("title".to_string(), title);
        }
        // CSL authors: [{family, given}]; Zotero: creators [{lastName, firstName}].
        let authors = item
            .get("author")
            .or_else(|| item.get("creators"))
            .and_then(|v| v.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|person| {
                        let family = person
                            .get("family")
                            .or_else(|| person.get("lastName"))
                            .or_else(|| person.get("name"))
                            .and_then(|v| v.as_str())?;
                        let given = person
                            .get("given")
                            .or_else(|| person.get("firstName"))
                            .and_then(|v| v.as_str())
                            .unwrap_or_default();
                        Some(
                            format!("{family}, {given}")
                                .trim_end_matches(", ")
                                .to_string(),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" and ")
            });
        if let Some(authors) = authors.filter(|a| !a.is_empty()) {
            fields.insert("author".to_string(), authors);
        }
        let year = item
            .get("issued")
            .and_then(|v| v.get("date-parts"))
            .and_then(|v| v.as_array())
            .and_then(|parts| parts.first())
            .and_then(|parts| parts.as_array())
            .and_then(|parts| parts.first())
            .and_then(|y| y.as_i64())
            .map(|y| y.to_string())
            .or_else(|| get(&["date", "year"]));
        if let Some(year) = year {
            fields.insert("year".to_string(), year);
        }
        for (field, keys) in [
            ("doi", &["DOI", "doi"][..]),
            ("url", &["URL", "url"][..]),
            ("journal", &["container-title", "publicationTitle"][..]),
            ("abstract", &["abstract", "abstractNote"][..]),
            ("publisher", &["publisher"][..]),
        ] {
            if let Some(value) = get(keys) {
                fields.insert(field.to_string(), value);
            }
        }
        entries.push(BibEntry { key, kind, fields });
    }
    Ok(entries)
}

/// MD5 hex digest — only to match ENEX `<en-media hash="…">` to its
/// resource (the hash is MD5 of the decoded bytes). Not for security.
fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    let (mut a0, mut b0, mut c0, mut d0) =
        (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            m[i] = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let tmp = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(tmp.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mindvault-import-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, contents: impl AsRef<[u8]>) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, contents).unwrap();
    }

    fn item<'a>(plan: &'a ImportPlan, suffix: &str) -> &'a ImportItem {
        plan.items
            .iter()
            .find(|i| i.rel_path.to_string_lossy().ends_with(suffix))
            .unwrap_or_else(|| {
                panic!(
                    "no item ending {suffix}: {:?}",
                    plan.items.iter().map(|i| &i.rel_path).collect::<Vec<_>>()
                )
            })
    }

    fn text(item: &ImportItem) -> String {
        String::from_utf8_lossy(&item.contents).into_owned()
    }

    /// Minimal zip writer (stored or deflate) for fixtures.
    fn make_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        for (name, data, deflate) in entries {
            let (method, stored): (u16, Vec<u8>) = if *deflate {
                let mut encoder =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
                encoder.write_all(data).unwrap();
                (8, encoder.finish().unwrap())
            } else {
                (0, data.to_vec())
            };
            let offset = out.len() as u32;
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0u8; 4]); // time/date
            out.extend_from_slice(&0u32.to_le_bytes()); // crc (reader ignores)
            out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&stored);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[0u8; 6]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0u8; 4]);
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&(stored.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0u8; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn markdown_folder_rewrites_links_and_copies_assets() {
        let src = temp_dir("md-src");
        write(
            &src.join("Alpha.md"),
            "# Alpha\n\nSee [the beta](sub/Beta.md) and ![pic](img/cat.png) and [web](https://example.com).\n",
        );
        write(
            &src.join("sub/Beta.md"),
            "# Beta\n\nBack to [Alpha](../Alpha.md).\n",
        );
        write(&src.join("img/cat.png"), [0x89, b'P', b'N', b'G']);
        write(&src.join("notes.txt"), "plain text note");
        write(&src.join(".hidden/secret.md"), "nope");
        let plan = plan_from_path(&src, None, Path::new("Imported")).unwrap();
        assert_eq!(plan.source, SourceKind::MarkdownFolder);
        let alpha = text(item(&plan, "Alpha.md"));
        assert!(alpha.contains("[[Beta|the beta]]"), "{alpha}");
        assert!(alpha.contains("![[cat.png]]"), "{alpha}");
        assert!(alpha.contains("[web](https://example.com)"), "{alpha}");
        assert!(text(item(&plan, "Beta.md")).contains("[[Alpha]]"));
        assert!(plan.items.iter().any(|i| i.kind == "asset"));
        assert!(
            plan.items
                .iter()
                .all(|i| !i.rel_path.to_string_lossy().contains("secret"))
        );
        // .txt becomes .md
        assert!(plan.items.iter().any(|i| i.rel_path.ends_with("notes.md")));
    }

    #[test]
    fn notion_zip_cleans_hashes_csv_and_links() {
        let dir = temp_dir("notion");
        let hash = "0123456789abcdef0123456789abcdef";
        let zip = make_zip(&[
            (
                &format!("Home {hash}.md"),
                format!(
                    "# Home\n\n[Tasks](Tasks%20{hash}.md)\n\n![shot](Home%20{hash}/shot.png)\n"
                )
                .as_bytes(),
                true,
            ),
            (
                &format!("Tasks {hash}.csv"),
                b"Name,Status\nWrite spec,Done\nShip it,\"In progress, soon\"\n",
                true,
            ),
            (&format!("Home {hash}/shot.png"), b"\x89PNG", false),
        ]);
        let path = dir.join("notion.zip");
        write(&path, &zip);
        let plan = plan_from_path(&path, None, Path::new("Notion")).unwrap();
        assert_eq!(plan.source, SourceKind::Notion);
        let home = text(item(&plan, "Home.md"));
        assert!(home.contains("[[Tasks]]"), "{home}");
        assert!(home.contains("![[shot.png]]"), "{home}");
        let table = text(item(&plan, "Tasks.md"));
        assert!(table.contains("| Name | Status |"), "{table}");
        assert!(table.contains("In progress, soon"), "{table}");
        assert!(
            plan.items
                .iter()
                .any(|i| i.kind == "base" && i.rel_path.ends_with("Tasks.base"))
        );
        assert!(plan.items.iter().any(|i| i.kind == "asset"));
        assert!(
            plan.items
                .iter()
                .all(|i| !i.rel_path.to_string_lossy().contains(hash))
        );
    }

    #[test]
    fn evernote_enex_converts_enml_tags_and_resources() {
        let dir = temp_dir("enex");
        // "hello" base64; md5("hello") = 5d41402abc4b2a76b9719d911017c592
        let enex = concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><en-export>",
            "<note><title>Field &amp; Notes</title>",
            "<content><![CDATA[<?xml version=\"1.0\"?><en-note>",
            "<div>First <b>bold</b> line</div>",
            "<ul><li>one</li><li>two</li></ul>",
            "<div><a href=\"https://example.com\">a link</a></div>",
            "<en-media type=\"text/plain\" hash=\"5d41402abc4b2a76b9719d911017c592\"/>",
            "</en-note>]]></content>",
            "<created>20240102T030405Z</created><tag>field work</tag>",
            "<resource><data encoding=\"base64\">aGVsbG8=</data>",
            "<mime>text/plain</mime>",
            "<resource-attributes><file-name>hello.txt</file-name></resource-attributes>",
            "</resource></note></en-export>"
        );
        let path = dir.join("notes.enex");
        write(&path, enex);
        let plan = plan_from_path(&path, None, Path::new("Evernote")).unwrap();
        assert_eq!(plan.source, SourceKind::Evernote);
        let note = text(item(&plan, "Notes.md"));
        assert!(note.contains("tags: [field-work]"), "{note}");
        assert!(note.contains("created: 2024-01-02"), "{note}");
        assert!(note.contains("**bold**"), "{note}");
        assert!(note.contains("- one"), "{note}");
        assert!(note.contains("[a link](https://example.com)"), "{note}");
        assert!(note.contains("![[hello.txt]]"), "{note}");
        assert_eq!(item(&plan, "hello.txt").contents, b"hello");
    }

    #[test]
    fn bear_textbundle_zip() {
        let dir = temp_dir("bear");
        let zip = make_zip(&[
            (
                "Trip ideas.textbundle/text.md",
                b"# Trip ideas\n\n#travel\n\n![](assets/map.png)\n",
                true,
            ),
            ("Trip ideas.textbundle/assets/map.png", b"\x89PNG", false),
            ("Trip ideas.textbundle/info.json", b"{}", false),
        ]);
        let path = dir.join("backup.bear2bk");
        write(&path, &zip);
        let plan = plan_from_path(&path, None, Path::new("Bear")).unwrap();
        assert_eq!(plan.source, SourceKind::Bear);
        let note = text(item(&plan, "Trip ideas.md"));
        assert!(note.contains("#travel"), "{note}");
        assert!(note.contains("![[map.png]]"), "{note}");
        assert!(plan.items.iter().any(|i| i.kind == "asset"));
    }

    #[test]
    fn roam_json_outline_and_refs() {
        let dir = temp_dir("roam");
        let path = dir.join("roam.json");
        write(
            &path,
            r#"[
              {"title":"Atlas","uid":"atlas1","children":[
                {"string":"Intro ((beta22)) and {{[[TODO]]}} ship","uid":"a1","children":[
                  {"string":"nested point","uid":"a2"}]}]},
              {"title":"Beta","uid":"beta22","children":[{"string":"beta body","uid":"b1"}]}
            ]"#,
        );
        let plan = plan_from_path(&path, None, Path::new("Roam")).unwrap();
        assert_eq!(plan.source, SourceKind::Roam);
        let atlas = text(item(&plan, "Atlas.md"));
        assert!(atlas.contains("[[Beta]]"), "{atlas}");
        assert!(atlas.contains("- [ ] ship"), "{atlas}");
        assert!(atlas.contains("- nested point"), "{atlas}");
        assert!(text(item(&plan, "Beta.md")).contains("beta body"));
    }

    #[test]
    fn google_keep_takeout_folder() {
        let src = temp_dir("keep");
        write(
            &src.join("Groceries.json"),
            r#"{"title":"Groceries","listContent":[{"text":"milk","isChecked":true},{"text":"eggs","isChecked":false}],"labels":[{"name":"home life"}],"isPinned":true,"attachments":[{"filePath":"photo.png"}]}"#,
        );
        write(&src.join("photo.png"), [0x89, b'P', b'N', b'G']);
        write(
            &src.join("Old.json"),
            r#"{"title":"Old","textContent":"gone","isTrashed":true}"#,
        );
        let plan = plan_from_path(&src, None, Path::new("Keep")).unwrap();
        assert_eq!(plan.source, SourceKind::GoogleKeep);
        let note = text(item(&plan, "Groceries.md"));
        assert!(note.contains("- [x] milk"), "{note}");
        assert!(note.contains("- [ ] eggs"), "{note}");
        assert!(note.contains("tags: [home-life]"), "{note}");
        assert!(note.contains("pinned: true"), "{note}");
        assert!(note.contains("![[photo.png]]"), "{note}");
        assert!(plan.items.iter().all(|i| !i.rel_path.ends_with("Old.md")));
        assert!(plan.warnings.iter().any(|w| w.contains("trashed")));
    }

    #[test]
    fn zotero_bibtex_and_csl_json() {
        let dir = temp_dir("zotero");
        let bib = dir.join("library.bib");
        write(
            &bib,
            "@article{doe2024vaults,\n  title = {Vaults {Revisited}},\n  author = {Doe, Jane and Roe, Richard},\n  year = {2024},\n  journal = {J. Notes},\n  doi = {10.1000/xyz},\n  abstract = {A study of vaults.}\n}\n@book{smith2020,\n  title = \"Plain Title\",\n  author = {Smith, Sam},\n  year = 2020\n}\n",
        );
        let plan = plan_from_path(&bib, None, Path::new("Literature")).unwrap();
        assert_eq!(plan.source, SourceKind::Zotero);
        let note = text(item(&plan, "doe2024vaults 2024.md"));
        assert!(note.contains("citekey: doe2024vaults"), "{note}");
        assert!(note.contains("# Vaults Revisited"), "{note}");
        assert!(note.contains("Doe Jane, Roe Richard"), "{note}");
        assert!(note.contains("doi: 10.1000/xyz"), "{note}");
        assert!(note.contains("## Abstract"), "{note}");
        assert!(note.contains("tags: [literature]"), "{note}");

        let json = dir.join("library.json");
        write(
            &json,
            r#"[{"id":"lee2023","type":"article-journal","title":"CSL Paper","author":[{"family":"Lee","given":"Lin"}],"issued":{"date-parts":[[2023]]},"DOI":"10.1/abc"}]"#,
        );
        let plan =
            plan_from_path(&json, Some(SourceKind::Zotero), Path::new("Literature")).unwrap();
        let note = text(item(&plan, "lee2023 2023.md"));
        assert!(note.contains("# CSL Paper"), "{note}");
        assert!(note.contains("Lee Lin"), "{note}");
    }

    #[test]
    fn preview_and_apply_never_overwrite() {
        let src = temp_dir("conflict-src");
        write(&src.join("Alpha.md"), "imported alpha");
        write(&src.join("Beta.md"), "imported beta");
        let vault = temp_dir("conflict-vault");
        write(&vault.join("Imported/Alpha.md"), "original alpha");
        let plan = plan_from_path(&src, None, Path::new("Imported")).unwrap();

        // Dry-run preview under both policies.
        let rename_preview = preview(&plan, &vault, ConflictPolicy::Rename);
        assert!(rename_preview.iter().any(
            |e| matches!(&e.action, PreviewAction::RenameTo(p) if p.ends_with("Alpha (2).md"))
        ));
        assert!(
            rename_preview
                .iter()
                .any(|e| e.action == PreviewAction::Create)
        );
        let skip_preview = preview(&plan, &vault, ConflictPolicy::Skip);
        assert!(
            skip_preview
                .iter()
                .any(|e| e.action == PreviewAction::SkipConflict)
        );

        // Rename policy: original untouched, copy lands beside it.
        let mut progress = Vec::new();
        let report = apply(
            &plan,
            &vault,
            ConflictPolicy::Rename,
            &mut |done, total, _| {
                progress.push((done, total));
            },
        );
        assert_eq!(report.created.len(), 2);
        assert_eq!(report.renamed.len(), 1);
        assert_eq!(progress.len(), 2);
        assert_eq!(
            std::fs::read_to_string(vault.join("Imported/Alpha.md")).unwrap(),
            "original alpha"
        );
        assert_eq!(
            std::fs::read_to_string(vault.join("Imported/Alpha (2).md")).unwrap(),
            "imported alpha"
        );

        // Skip policy on a second run: everything exists now.
        let report = apply(&plan, &vault, ConflictPolicy::Skip, &mut |_, _, _| {});
        assert_eq!(report.created.len(), 0);
        assert_eq!(report.skipped.len(), 2);
    }

    #[test]
    fn zip_slip_entries_are_dropped() {
        let dir = temp_dir("zipslip");
        let zip = make_zip(&[
            ("../evil.md", b"evil", false),
            ("/abs.md", b"evil", false),
            ("good.md", b"# Good", false),
        ]);
        let path = dir.join("x.zip");
        write(&path, &zip);
        let plan =
            plan_from_path(&path, Some(SourceKind::MarkdownFolder), Path::new("In")).unwrap();
        assert_eq!(plan.items.len(), 1);
        assert!(plan.items[0].rel_path.ends_with("good.md"));
    }

    #[test]
    fn md5_and_base64_vectors() {
        assert_eq!(md5_hex(b"hello"), "5d41402abc4b2a76b9719d911017c592");
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVs\nbG8=").unwrap(), b"hello");
    }
}
