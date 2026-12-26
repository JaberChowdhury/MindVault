//! Plugin registry / browser backend (Wave 12): discover, install,
//! update and uninstall QuickJS plugins without ever running them.
//!
//! Sources, all treated as untrusted input:
//! * a local folder (manifest.json + main.js + extras),
//! * a local `.zip` (stored/deflate entries, parsed here — no new
//!   dependency; `flate2` was already in the tree for Excalidraw),
//! * an https URL to a `.zip`, fetched with the system `curl` the
//!   same way `web.rs` fetches pages (no HTTP client in the lockfile),
//! * a registry index (JSON) at an https URL listing plugins with
//!   download URLs, for the browser UI in Settings → Community plugins.
//!
//! Installing only *copies files* into
//! `<vault>/.mindvault/plugins/<id>/` through a staging directory and
//! an atomic rename swap, so a failed or hostile package leaves the
//! previous install untouched. The plugin still starts disabled (or
//! keeps its previous enable/grant decisions on update, intersected
//! with the new manifest's declared permissions); safe mode is
//! unaffected. Manifest validation is shared with discovery
//! (`plugins::validate_manifest`), so what installs is exactly what
//! the host would later load.

use std::cmp::Ordering;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use crate::plugins::{Manifest, Permission, parse_manifest_text, plugins_dir};

/// Caps for an install package, whatever its source. A plugin is a
/// manifest + one JS file + docs; anything bigger is not a plugin.
const MAX_PACKAGE_FILES: usize = 128;
const MAX_PACKAGE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PACKAGE_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_MAIN_BYTES: u64 = 1024 * 1024;
const MAX_REGISTRY_BYTES: usize = 2 * 1024 * 1024;
const MAX_REGISTRY_ENTRIES: usize = 2_000;

static STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);

/// What an install/update did, for the notice + persisted source.
#[derive(Clone, Debug)]
pub(crate) struct InstallOutcome {
    pub(crate) manifest: Manifest,
    /// Version replaced by an update, `None` for a fresh install.
    pub(crate) replaced_version: Option<String>,
}

// ---- versions ---------------------------------------------------------------

/// Compare dotted numeric versions (`1.10.0` > `1.9.9`); a
/// `-prerelease` suffix sorts before the plain release, non-numeric
/// parts compare as text after numeric ones. Total and panic-free:
/// manifest versions are validated to this shape, registry entries
/// too, but comparison must never be the thing that breaks.
pub(crate) fn compare_versions(a: &str, b: &str) -> Ordering {
    fn split(version: &str) -> (Vec<&str>, Option<&str>) {
        match version.trim().trim_start_matches('v').split_once('-') {
            Some((core, pre)) => (core.split('.').collect(), Some(pre)),
            None => (
                version.trim().trim_start_matches('v').split('.').collect(),
                None,
            ),
        }
    }
    let (a_parts, a_pre) = split(a);
    let (b_parts, b_pre) = split(b);
    for index in 0..a_parts.len().max(b_parts.len()) {
        let a_part = a_parts.get(index).copied().unwrap_or("0");
        let b_part = b_parts.get(index).copied().unwrap_or("0");
        let ordering = match (a_part.parse::<u64>(), b_part.parse::<u64>()) {
            (Ok(a_num), Ok(b_num)) => a_num.cmp(&b_num),
            _ => a_part.cmp(b_part),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a_pre), Some(b_pre)) => a_pre.cmp(b_pre),
    }
}

/// Whether `version` is a shape we accept in a manifest / registry:
/// `x[.y[.z]][-prerelease]`, numeric core.
pub(crate) fn is_version(version: &str) -> bool {
    let version = version.trim();
    if version.is_empty() || version.len() > 32 {
        return false;
    }
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    (1..=4).contains(&parts.len())
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
        && pre.is_none_or(|pre| {
            !pre.is_empty()
                && pre
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-')
        })
}

// ---- registry index -----------------------------------------------------------

/// One plugin as a registry index lists it. `download_url` points at
/// a `.zip` package; permissions are what the package's manifest is
/// expected to declare (shown before install, re-checked from the
/// real manifest after download).
#[derive(Clone, Debug, serde::Deserialize)]
pub(crate) struct RegistryEntry {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) version: String,
    #[serde(default)]
    pub(crate) description: String,
    #[serde(default)]
    pub(crate) author: Option<String>,
    #[serde(default)]
    pub(crate) homepage: Option<String>,
    pub(crate) download_url: String,
    #[serde(default)]
    pub(crate) permissions: Vec<Permission>,
}

impl RegistryEntry {
    fn validate(&self) -> Result<(), String> {
        if !crate::plugins::is_slug(&self.id) {
            return Err(format!("registry entry id {:?} is not a slug", self.id));
        }
        if self.name.trim().is_empty() || self.name.len() > 120 {
            return Err(format!("registry entry {:?} has no usable name", self.id));
        }
        if !is_version(&self.version) {
            return Err(format!(
                "registry entry {:?} version {:?} is not x.y.z",
                self.id, self.version
            ));
        }
        if self.description.len() > 500 {
            return Err(format!(
                "registry entry {:?} description is too long",
                self.id
            ));
        }
        validate_fetch_url(&self.download_url)
            .map_err(|error| format!("registry entry {:?}: {error}", self.id))?;
        if let Some(homepage) = &self.homepage {
            validate_fetch_url(homepage)
                .map_err(|error| format!("registry entry {:?} homepage: {error}", self.id))?;
        }
        Ok(())
    }
}

/// A parsed registry index: usable entries plus why the rest were
/// skipped, so the UI can say "3 entries skipped" instead of failing
/// the whole registry over one bad row.
#[derive(Clone, Debug, Default)]
pub(crate) struct RegistryIndex {
    pub(crate) entries: Vec<RegistryEntry>,
    pub(crate) skipped: Vec<String>,
}

/// Parse a registry index: `{"plugins": [...]}` or a bare array.
pub(crate) fn parse_registry(text: &str) -> Result<RegistryIndex, String> {
    if text.len() > MAX_REGISTRY_BYTES {
        return Err("registry index is larger than 2 MB".to_string());
    }
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("registry index: {error}"))?;
    let rows = match &value {
        serde_json::Value::Array(rows) => rows.clone(),
        serde_json::Value::Object(map) => match map.get("plugins") {
            Some(serde_json::Value::Array(rows)) => rows.clone(),
            _ => return Err("registry index has no \"plugins\" array".to_string()),
        },
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => {
            return Err("registry index must be an object or array".to_string());
        }
    };
    if rows.len() > MAX_REGISTRY_ENTRIES {
        return Err(format!(
            "registry index lists more than {MAX_REGISTRY_ENTRIES} plugins"
        ));
    }
    let mut index = RegistryIndex::default();
    for row in rows {
        match serde_json::from_value::<RegistryEntry>(row) {
            Ok(entry) => match entry.validate() {
                Ok(()) => {
                    if index.entries.iter().any(|known| known.id == entry.id) {
                        index
                            .skipped
                            .push(format!("duplicate registry id {:?}", entry.id));
                    } else {
                        index.entries.push(entry);
                    }
                }
                Err(error) => index.skipped.push(error),
            },
            Err(error) => index.skipped.push(format!("registry entry: {error}")),
        }
    }
    index.entries.sort_by_key(|a| a.name.to_lowercase());
    Ok(index)
}

/// Browser search: every whitespace-separated term must appear in
/// id/name/description/author (case-insensitive). Empty query = all.
pub(crate) fn filter_entries<'a>(
    entries: &'a [RegistryEntry],
    query: &str,
) -> Vec<&'a RegistryEntry> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|term| term.to_lowercase())
        .collect();
    entries
        .iter()
        .filter(|entry| {
            if terms.is_empty() {
                return true;
            }
            let haystack = format!(
                "{} {} {} {}",
                entry.id,
                entry.name,
                entry.description,
                entry.author.as_deref().unwrap_or_default()
            )
            .to_lowercase();
            terms.iter().all(|term| haystack.contains(term))
        })
        .collect()
}

// ---- fetching (curl subprocess, like web.rs) ----------------------------------

/// URLs we will fetch a registry/package from: https anywhere, http
/// only on loopback (local registry development). Everything else —
/// `file:`, credentials in the URL, whitespace/control — is refused
/// before curl ever sees it.
pub(crate) fn validate_fetch_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    if url.is_empty() || url.len() > 2048 || url.chars().any(|ch| ch.is_control() || ch == ' ') {
        return Err(format!("not a usable URL: {url:?}"));
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(format!("URL must start with https:// : {url:?}"));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return Err("URLs with embedded credentials are refused".to_string());
    }
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .trim_matches(['[', ']']);
    if host.is_empty() {
        return Err(format!("URL has no host: {url:?}"));
    }
    let loopback = matches!(host, "localhost" | "127.0.0.1" | "::1");
    if scheme.eq_ignore_ascii_case("https") || (scheme.eq_ignore_ascii_case("http") && loopback) {
        Ok(())
    } else {
        Err(format!(
            "only https:// URLs are fetched (http:// on localhost for development): {url:?}"
        ))
    }
}

/// Fetch `url` as bytes with the system curl. Blocking — call on a
/// background executor. `--proto` pins redirects to http(s), `-f`
/// turns HTTP errors into failures, `--max-filesize` bounds the body.
pub(crate) fn fetch_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    validate_fetch_url(url)?;
    let max = max_bytes.to_string();
    let output = crate::platform::hidden_command("curl")
        .args([
            "-q",
            "-fsSL",
            "--compressed",
            "--max-time",
            "30",
            "--connect-timeout",
            "8",
            "--max-redirs",
            "5",
            "--max-filesize",
            &max,
            "--proto",
            "=http,https",
            "--proto-redir",
            "=http,https",
            "-A",
            "MindVault/0.1 (plugin registry)",
            "--",
            url.trim(),
        ])
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "curl is not installed; plugin downloads fetch with the system curl".to_string()
            } else {
                format!("Could not run curl: {error}")
            }
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim().lines().last().unwrap_or("network error");
        return Err(format!("Fetch failed: {detail}"));
    }
    if output.stdout.len() > max_bytes {
        return Err(format!("Download is larger than {max_bytes} bytes"));
    }
    Ok(output.stdout)
}

pub(crate) fn fetch_registry(url: &str) -> Result<RegistryIndex, String> {
    let bytes = fetch_bytes(url, MAX_REGISTRY_BYTES)?;
    let text = String::from_utf8(bytes).map_err(|_| "registry index is not UTF-8".to_string())?;
    parse_registry(&text)
}

// ---- packages -----------------------------------------------------------------

/// One file of a package: vault-plugin-relative path + contents.
type PackageFile = (PathBuf, Vec<u8>);

fn check_package(files: &[PackageFile]) -> Result<Manifest, String> {
    if files.len() > MAX_PACKAGE_FILES {
        return Err(format!("package has more than {MAX_PACKAGE_FILES} files"));
    }
    let mut total: u64 = 0;
    for (path, bytes) in files {
        if bytes.len() as u64 > MAX_PACKAGE_FILE_BYTES {
            return Err(format!("{} is larger than 4 MB", path.display()));
        }
        total += bytes.len() as u64;
        if total > MAX_PACKAGE_BYTES {
            return Err("package is larger than 8 MB unpacked".to_string());
        }
    }
    let manifest_bytes = files
        .iter()
        .find(|(path, _)| path == Path::new("manifest.json"))
        .map(|(_, bytes)| bytes)
        .ok_or_else(|| "package has no manifest.json at its root".to_string())?;
    let manifest_text = std::str::from_utf8(manifest_bytes)
        .map_err(|_| "manifest.json is not UTF-8".to_string())?;
    // Folder name is the manifest id by construction at install time,
    // so validate against the id itself here; discovery re-checks the
    // real folder later.
    let manifest = parse_manifest_text(manifest_text)?;
    let main = files
        .iter()
        .find(|(path, _)| path == Path::new(&manifest.main))
        .ok_or_else(|| format!("package is missing its main file {:?}", manifest.main))?;
    if main.1.len() as u64 > MAX_MAIN_BYTES {
        return Err(format!("{} is larger than 1 MB", manifest.main));
    }
    Ok(manifest)
}

/// Install `files` as one plugin. With `replace` false an existing
/// folder of the same id is an error; with it (update) the swap is
/// staged + renamed, and a failure mid-swap restores the old folder.
/// `expected_id` pins updates/downloads to the plugin the user picked,
/// so a package cannot silently install under a different id.
fn install_files(
    vault: &Path,
    files: &[PackageFile],
    replace: bool,
    expected_id: Option<&str>,
) -> Result<InstallOutcome, String> {
    let manifest = check_package(files)?;
    if let Some(expected) = expected_id
        && manifest.id != expected
    {
        return Err(format!(
            "package id {:?} does not match the selected plugin {expected:?}; nothing installed",
            manifest.id
        ));
    }
    let root = plugins_dir(vault);
    std::fs::create_dir_all(&root)
        .map_err(|error| format!("creating {}: {error}", root.display()))?;
    let dest = root.join(&manifest.id);
    let replaced_version = if dest.exists() {
        if !replace {
            return Err(format!(
                "plugin {:?} is already installed; use Update to replace it",
                manifest.id
            ));
        }
        crate::plugins::read_manifest_dir(&dest)
            .map(|old| old.version)
            .ok()
    } else {
        None
    };

    let unique = format!(
        "{}-{}",
        std::process::id(),
        STAGING_COUNTER.fetch_add(1, AtomicOrdering::Relaxed)
    );
    let staging = root.join(format!(".staging-{}-{unique}", manifest.id));
    let backup = root.join(format!(".backup-{}-{unique}", manifest.id));
    let staged = (|| -> Result<(), String> {
        for (relative, bytes) in files {
            let target = staging.join(relative);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("creating {}: {error}", parent.display()))?;
            }
            crate::save::atomic_write_bytes(&target, bytes)
                .map_err(|error| format!("writing {}: {error}", relative.display()))?;
        }
        Ok(())
    })();
    if let Err(error) = staged {
        crate::diagnostics::warn_on_err(
            "removing plugin staging folder",
            std::fs::remove_dir_all(&staging),
        );
        return Err(error);
    }

    if dest.exists()
        && let Err(error) = std::fs::rename(&dest, &backup)
    {
        crate::diagnostics::warn_on_err(
            "removing plugin staging folder",
            std::fs::remove_dir_all(&staging),
        );
        return Err(format!("replacing {}: {error}", dest.display()));
    }
    if let Err(error) = std::fs::rename(&staging, &dest) {
        // Roll the previous install back: an update must never leave
        // the user with no plugin (or half of one).
        if backup.exists() {
            crate::diagnostics::error_on_err(
                &format!("rolling back plugin install to {}", dest.display()),
                std::fs::rename(&backup, &dest),
            );
        }
        crate::diagnostics::warn_on_err(
            "removing plugin staging folder",
            std::fs::remove_dir_all(&staging),
        );
        return Err(format!("installing {}: {error}", dest.display()));
    }
    if backup.exists() {
        crate::diagnostics::warn_on_err(
            "removing plugin backup folder",
            std::fs::remove_dir_all(&backup),
        );
    }
    Ok(InstallOutcome {
        manifest,
        replaced_version,
    })
}

/// Collect a local plugin folder. Symlinks are refused (a package
/// must be self-contained), hidden files skipped, depth/count/size
/// bounded by `check_package` plus the walk caps here.
fn collect_folder(source: &Path) -> Result<Vec<PackageFile>, String> {
    if !source.is_dir() {
        return Err(format!("{} is not a folder", source.display()));
    }
    let mut files: Vec<PackageFile> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(source.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > 4 {
            return Err("plugin folder is nested too deeply".to_string());
        }
        let entries = std::fs::read_dir(&dir)
            .map_err(|error| format!("reading {}: {error}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("reading {}: {error}", dir.display()))?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|error| format!("reading {}: {error}", path.display()))?;
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "plugin folder contains a symlink ({}); packages must be self-contained",
                    path.display()
                ));
            }
            if meta.is_dir() {
                stack.push((path, depth + 1));
            } else if meta.is_file() {
                if files.len() >= MAX_PACKAGE_FILES {
                    return Err(format!("package has more than {MAX_PACKAGE_FILES} files"));
                }
                if meta.len() > MAX_PACKAGE_FILE_BYTES {
                    return Err(format!("{} is larger than 4 MB", path.display()));
                }
                let relative = path
                    .strip_prefix(source)
                    .map_err(|_| "plugin folder walk escaped its root".to_string())?
                    .to_path_buf();
                let bytes = std::fs::read(&path)
                    .map_err(|error| format!("reading {}: {error}", path.display()))?;
                files.push((relative, bytes));
            }
        }
    }
    Ok(files)
}

/// Install (or, with `replace`, update) from a local folder or `.zip`.
pub(crate) fn install_from_path(
    vault: &Path,
    source: &Path,
    replace: bool,
    expected_id: Option<&str>,
) -> Result<InstallOutcome, String> {
    let files = if source.is_dir() {
        collect_folder(source)?
    } else if source
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        let bytes = std::fs::read(source)
            .map_err(|error| format!("reading {}: {error}", source.display()))?;
        if bytes.len() as u64 > MAX_PACKAGE_BYTES {
            return Err("zip package is larger than 8 MB".to_string());
        }
        unzip_package(&bytes)?
    } else {
        return Err(format!(
            "{} is neither a plugin folder nor a .zip package",
            source.display()
        ));
    };
    install_files(vault, &files, replace, expected_id)
}

/// Install (or update) from zip bytes already in memory (URL path).
pub(crate) fn install_from_zip_bytes(
    vault: &Path,
    bytes: &[u8],
    replace: bool,
    expected_id: Option<&str>,
) -> Result<InstallOutcome, String> {
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err("zip package is larger than 8 MB".to_string());
    }
    install_files(vault, &unzip_package(bytes)?, replace, expected_id)
}

/// Download a `.zip` from `url` and install/update it. Blocking.
pub(crate) fn install_from_url(
    vault: &Path,
    url: &str,
    replace: bool,
    expected_id: Option<&str>,
) -> Result<InstallOutcome, String> {
    let bytes = fetch_bytes(url, MAX_PACKAGE_BYTES as usize)?;
    install_from_zip_bytes(vault, &bytes, replace, expected_id)
}

/// Remove an installed plugin folder. The id must be a slug (it is a
/// folder name under `.mindvault/plugins/`, never a path), and the
/// canonical target must stay inside the plugins directory.
pub(crate) fn uninstall(vault: &Path, plugin_id: &str) -> Result<(), String> {
    if !crate::plugins::is_slug(plugin_id) {
        return Err(format!("{plugin_id:?} is not a plugin id"));
    }
    let root = plugins_dir(vault);
    let dest = root.join(plugin_id);
    if !dest.exists() {
        return Err(format!("plugin {plugin_id:?} is not installed"));
    }
    let canonical_root = root
        .canonicalize()
        .map_err(|error| format!("plugins folder: {error}"))?;
    let canonical_dest = dest
        .canonicalize()
        .map_err(|error| format!("plugin folder: {error}"))?;
    if canonical_dest.parent() != Some(canonical_root.as_path()) {
        return Err(format!(
            "plugin folder {} resolves outside the plugins directory; refusing to delete",
            dest.display()
        ));
    }
    std::fs::remove_dir_all(&dest).map_err(|error| format!("removing {}: {error}", dest.display()))
}

// ---- zip reading --------------------------------------------------------------
//
// Minimal read-only zip: end-of-central-directory + central directory
// + local headers, stored (0) and deflate (8) entries only. Every
// entry name is containment-checked (no absolute paths, no `..`, no
// backslashes, no hidden components), symlink entries are refused,
// CRC-32 is verified, and unpacked sizes are capped before and
// during inflation, so a zip bomb fails closed.

fn u16_at(bytes: &[u8], at: usize) -> Result<u16, String> {
    bytes
        .get(at..at + 2)
        .map(|slice| u16::from_le_bytes([slice[0], slice[1]]))
        .ok_or_else(|| "zip file is truncated".to_string())
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, String> {
    bytes
        .get(at..at + 4)
        .map(|slice| u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
        .ok_or_else(|| "zip file is truncated".to_string())
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Validate one zip entry name and return its package-relative path,
/// or `None` for a directory entry. A single top-level folder prefix
/// (`word-count/manifest.json`) is stripped by the caller.
fn entry_path(name: &str) -> Result<Option<PathBuf>, String> {
    if name.contains('\\') {
        return Err(format!("zip entry {name:?} uses backslash separators"));
    }
    if name.starts_with('/') || name.contains(':') {
        return Err(format!("zip entry {name:?} is an absolute path"));
    }
    let mut path = PathBuf::new();
    for component in Path::new(name).components() {
        match component {
            Component::Normal(part) => {
                let part = part.to_string_lossy();
                if part.starts_with('.') && part != "." {
                    return Err(format!("zip entry {name:?} contains a hidden component"));
                }
                path.push(part.as_ref());
            }
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => {
                return Err(format!("zip entry {name:?} escapes the package"));
            }
        }
    }
    if name.ends_with('/') {
        return Ok(None);
    }
    if path.as_os_str().is_empty() {
        return Err(format!("zip entry {name:?} has no file name"));
    }
    Ok(Some(path))
}

pub(crate) fn unzip_package(bytes: &[u8]) -> Result<Vec<PackageFile>, String> {
    // End of central directory: scan the tail (comment up to 64 KiB).
    let tail_start = bytes.len().saturating_sub(22 + 65_536);
    let mut eocd = None;
    for at in (tail_start..bytes.len().saturating_sub(21)).rev() {
        if u32_at(bytes, at)? == 0x0605_4b50 {
            eocd = Some(at);
            break;
        }
    }
    let eocd = eocd.ok_or_else(|| "not a zip file (no end-of-central-directory)".to_string())?;
    let count = usize::from(u16_at(bytes, eocd + 10)?);
    if count > MAX_PACKAGE_FILES {
        return Err(format!(
            "zip package has more than {MAX_PACKAGE_FILES} entries"
        ));
    }
    let mut at = u32_at(bytes, eocd + 16)? as usize;
    let mut raw: Vec<PackageFile> = Vec::new();
    let mut total: u64 = 0;
    for _ in 0..count {
        if u32_at(bytes, at)? != 0x0201_4b50 {
            return Err("zip central directory is corrupt".to_string());
        }
        let method = u16_at(bytes, at + 10)?;
        let crc = u32_at(bytes, at + 16)?;
        let compressed_size = u32_at(bytes, at + 20)? as usize;
        let size = u32_at(bytes, at + 24)? as u64;
        let name_len = usize::from(u16_at(bytes, at + 28)?);
        let extra_len = usize::from(u16_at(bytes, at + 30)?);
        let comment_len = usize::from(u16_at(bytes, at + 32)?);
        let external_attrs = u32_at(bytes, at + 38)?;
        let local_at = u32_at(bytes, at + 42)? as usize;
        let name_bytes = bytes
            .get(at + 46..at + 46 + name_len)
            .ok_or_else(|| "zip central directory is truncated".to_string())?;
        let name = String::from_utf8_lossy(name_bytes).to_string();
        at += 46 + name_len + extra_len + comment_len;

        // Unix file type in the high external-attribute bits: refuse
        // symlinks (0o120000) and anything that is not a plain file
        // or directory when the creator recorded a type at all.
        let unix_mode = external_attrs >> 16;
        if unix_mode != 0 {
            let kind = unix_mode & 0o170000;
            if kind != 0 && kind != 0o100000 && kind != 0o040000 {
                return Err(format!(
                    "zip entry {name:?} is not a plain file (symlinks are refused)"
                ));
            }
        }
        let Some(path) = entry_path(&name)? else {
            continue;
        };
        if size > MAX_PACKAGE_FILE_BYTES {
            return Err(format!("zip entry {name:?} is larger than 4 MB"));
        }
        total += size;
        if total > MAX_PACKAGE_BYTES {
            return Err("zip package is larger than 8 MB unpacked".to_string());
        }

        if u32_at(bytes, local_at)? != 0x0403_4b50 {
            return Err(format!("zip entry {name:?} has a corrupt local header"));
        }
        let local_name_len = usize::from(u16_at(bytes, local_at + 26)?);
        let local_extra_len = usize::from(u16_at(bytes, local_at + 28)?);
        let data_at = local_at + 30 + local_name_len + local_extra_len;
        let compressed = bytes
            .get(data_at..data_at + compressed_size)
            .ok_or_else(|| format!("zip entry {name:?} is truncated"))?;
        let data = match method {
            0 => compressed.to_vec(),
            8 => {
                let mut decoder = flate2::read::DeflateDecoder::new(compressed);
                let mut data = Vec::new();
                // Read one byte past the cap so an overstated size in
                // the directory cannot smuggle a bigger payload.
                decoder
                    .by_ref()
                    .take(MAX_PACKAGE_FILE_BYTES + 1)
                    .read_to_end(&mut data)
                    .map_err(|error| format!("zip entry {name:?}: {error}"))?;
                data
            }
            other => {
                return Err(format!(
                    "zip entry {name:?} uses unsupported compression method {other}"
                ));
            }
        };
        if data.len() as u64 != size {
            return Err(format!(
                "zip entry {name:?} unpacked to {} bytes, directory says {size}",
                data.len()
            ));
        }
        if crc32(&data) != crc {
            return Err(format!("zip entry {name:?} fails its CRC check"));
        }
        if raw.iter().any(|(known, _)| *known == path) {
            return Err(format!("zip package contains {name:?} twice"));
        }
        raw.push((path, data));
    }

    // GitHub-style archives wrap everything in one top folder; strip
    // it when manifest.json lives exactly one level down.
    let wrapped = !raw
        .iter()
        .any(|(path, _)| path == Path::new("manifest.json"))
        && raw
            .iter()
            .any(|(path, _)| path.components().count() == 2 && path.ends_with("manifest.json"));
    if wrapped {
        let prefix = raw
            .iter()
            .find(|(path, _)| path.ends_with("manifest.json"))
            .and_then(|(path, _)| path.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let mut stripped = Vec::new();
        for (path, data) in raw {
            let relative = path
                .strip_prefix(&prefix)
                .map_err(|_| "zip package mixes wrapped and unwrapped files".to_string())?
                .to_path_buf();
            stripped.push((relative, data));
        }
        return Ok(stripped);
    }
    Ok(raw)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn temp_vault(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mindvault-registry-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn manifest(id: &str, version: &str, permissions: &str) -> String {
        format!(
            r#"{{"id":"{id}","name":"{id} plugin","version":"{version}","description":"d","permissions":[{permissions}]}}"#
        )
    }

    /// Build a stored-method zip in memory (test fixture only).
    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        for (name, data) in entries {
            let local_at = out.len() as u32;
            let crc = crc32(data);
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&local_at.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let central_at = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&central_at.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(compare_versions("1.10.0", "1.9.9"), Ordering::Greater);
        assert_eq!(compare_versions("1.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("2.0.0-beta", "2.0.0"), Ordering::Less);
        assert!(is_version("1.2.3"));
        assert!(!is_version("latest"));
        assert!(!is_version("1..2"));
    }

    #[test]
    fn registry_parses_filters_and_skips_bad_rows() {
        let index = parse_registry(
            r#"{"plugins":[
              {"id":"alpha","name":"Alpha","version":"1.0.0","description":"counts words","author":"Ann","download_url":"https://example.com/alpha.zip","permissions":["read-notes"]},
              {"id":"Bad Id","name":"Bad","version":"1.0.0","download_url":"https://example.com/b.zip"},
              {"id":"alpha","name":"Dupe","version":"2.0.0","download_url":"https://example.com/a2.zip"},
              {"id":"beta","name":"Beta","version":"0.1.0","download_url":"http://example.com/beta.zip"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(index.entries.len(), 1);
        assert_eq!(index.skipped.len(), 3);
        assert_eq!(filter_entries(&index.entries, "ann words").len(), 1);
        assert_eq!(filter_entries(&index.entries, "zzz").len(), 0);
        assert!(parse_registry("not json").is_err());
    }

    #[test]
    fn fetch_urls_are_https_or_loopback_only() {
        assert!(validate_fetch_url("https://example.com/p.zip").is_ok());
        assert!(validate_fetch_url("http://localhost:8000/p.zip").is_ok());
        assert!(validate_fetch_url("http://example.com/p.zip").is_err());
        assert!(validate_fetch_url("file:///etc/passwd").is_err());
        assert!(validate_fetch_url("https://user:pw@example.com/p.zip").is_err());
    }

    #[test]
    fn zip_install_update_and_uninstall() {
        let vault = temp_vault("zip");
        let v1 = zip_of(&[
            (
                "manifest.json",
                manifest("alpha", "1.0.0", "\"commands\"").as_bytes(),
            ),
            ("main.js", b"module.exports={onload(){}};"),
        ]);
        let outcome = install_from_zip_bytes(&vault, &v1, false, None).unwrap();
        assert_eq!(outcome.manifest.version, "1.0.0");
        assert!(outcome.replaced_version.is_none());
        // Fresh install over an existing plugin refuses.
        assert!(install_from_zip_bytes(&vault, &v1, false, None).is_err());
        // Wrapped (top-folder) update replaces and reports the old version.
        let v2 = zip_of(&[
            (
                "alpha/manifest.json",
                manifest("alpha", "1.1.0", "\"commands\"").as_bytes(),
            ),
            ("alpha/main.js", b"module.exports={onload(){}}; // v2"),
            ("alpha/README.md", b"hi"),
        ]);
        let outcome = install_from_zip_bytes(&vault, &v2, true, Some("alpha")).unwrap();
        assert_eq!(outcome.replaced_version.as_deref(), Some("1.0.0"));
        assert!(plugins_dir(&vault).join("alpha/README.md").exists());
        // Wrong expected id installs nothing.
        assert!(install_from_zip_bytes(&vault, &v2, true, Some("beta")).is_err());
        uninstall(&vault, "alpha").unwrap();
        assert!(!plugins_dir(&vault).join("alpha").exists());
        assert!(uninstall(&vault, "../alpha").is_err());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn hostile_zips_fail_closed() {
        let vault = temp_vault("hostile");
        for name in ["../evil.js", "/abs.js", "a\\b.js", ".hidden.js"] {
            let zip = zip_of(&[
                ("manifest.json", manifest("alpha", "1.0.0", "").as_bytes()),
                ("main.js", b"x"),
                (name, b"x"),
            ]);
            assert!(
                install_from_zip_bytes(&vault, &zip, false, None).is_err(),
                "entry {name} must be refused"
            );
        }
        // Missing main, bad manifest version, unknown permission.
        let no_main = zip_of(&[("manifest.json", manifest("alpha", "1.0.0", "").as_bytes())]);
        assert!(install_from_zip_bytes(&vault, &no_main, false, None).is_err());
        let bad_version = zip_of(&[
            ("manifest.json", manifest("alpha", "latest", "").as_bytes()),
            ("main.js", b"x"),
        ]);
        assert!(install_from_zip_bytes(&vault, &bad_version, false, None).is_err());
        assert!(!plugins_dir(&vault).join("alpha").exists());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn folder_install_and_failed_update_keeps_old() {
        let vault = temp_vault("folder");
        let source = temp_vault("folder-src");
        std::fs::write(
            source.join("manifest.json"),
            manifest("beta", "0.2.0", "\"read-notes\""),
        )
        .unwrap();
        std::fs::write(source.join("main.js"), "module.exports={};").unwrap();
        let outcome = install_from_path(&vault, &source, false, None).unwrap();
        assert_eq!(outcome.manifest.id, "beta");
        // A broken update leaves the working install in place.
        std::fs::write(source.join("manifest.json"), "{nope").unwrap();
        assert!(install_from_path(&vault, &source, true, Some("beta")).is_err());
        let kept = crate::plugins::read_manifest_dir(&plugins_dir(&vault).join("beta")).unwrap();
        assert_eq!(kept.version, "0.2.0");
        let _ = std::fs::remove_dir_all(&vault);
        let _ = std::fs::remove_dir_all(&source);
    }
}
