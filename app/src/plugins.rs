//! Plugin host v1: QuickJS plugins, capability-gated, per vault.
//!
//! Design record: `context/plugin-api.md`. The short version:
//!
//! * Plugins live in `<vault>/.mindvault/plugins/<id>/` as
//!   `manifest.json` + `main.js`. Discovering one runs nothing:
//!   plugins are **disabled by default**, enabled per vault in
//!   Settings → Plugins, and **safe mode** stops all plugin code
//!   regardless of what is enabled.
//! * A manifest *declares* permissions; the user *grants* a subset
//!   (persisted in `.mindvault/state.json`); every API call checks
//!   **effective = declared ∩ granted**. Enabling grants the declared
//!   set except `network` (no API surface at all in v1) and
//!   `secrets` (OS-keychain storage, see `secrets.rs`), which are
//!   off by default and need their own toggles.
//! * One `rquickjs` runtime per plugin, memory/stack capped, with an
//!   interrupt-handler deadline on every host-initiated call. The
//!   context holds only ECMAScript intrinsics plus the injected
//!   `mindvault` / `console` / `module` globals: no `require`, no
//!   import loader, no `fetch`, no filesystem. The capability-gated
//!   `mindvault.*` API is the only way out of the sandbox.
//! * **Note-embedded JavaScript is never evaluated.** Post-processors
//!   and fence handlers receive note text as data and return text.
//!   The only code that runs is an enabled plugin's `main.js`.
//!
//! Registrations (commands, ribbon items, settings, fences) are data
//! the host renders; plugins never paint GPUI elements directly, so
//! the API stays renderer-agnostic (see the GPUI Kit decision in the
//! design doc).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rquickjs::{Context, Ctx, Function, Object, Persistent, Runtime, Value};
use serde_json::Value as Json;

/// Directory under `<vault>/.mindvault/` holding one folder per plugin.
pub(crate) const PLUGINS_DIR_NAME: &str = "plugins";
/// The shipped example plugin's id (see `app/examples/plugins/`).
pub(crate) const EXAMPLE_PLUGIN_ID: &str = "word-count";

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_MAIN_BYTES: u64 = 1024 * 1024;
const MAX_NOTE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_MEMORY_BYTES: usize = 32 * 1024 * 1024;
const MAX_STACK_BYTES: usize = 512 * 1024;
const LOAD_DEADLINE: Duration = Duration::from_secs(2);
const CALL_DEADLINE: Duration = Duration::from_secs(1);
const MAX_COMMANDS_PER_PLUGIN: usize = 64;
const MAX_RIBBON_PER_PLUGIN: usize = 8;
const MAX_SETTINGS_PER_PLUGIN: usize = 32;
const MAX_FENCES_PER_PLUGIN: usize = 16;
const MAX_POST_PROCESSORS_PER_PLUGIN: usize = 8;
const MAX_LOG_LINES: usize = 200;
const MAX_NOTICES: usize = 20;
/// Fence languages the app already renders; a plugin may not claim
/// them (the Tasks/Dataview dispatch and the mermaid renderer own
/// these, and `dataviewjs` is refused on purpose).
const RESERVED_FENCES: [&str; 4] = ["tasks", "dataview", "dataviewjs", "mermaid"];

// ---- permissions ------------------------------------------------------------

/// One capability a plugin may declare and the user may grant.
/// Serialized kebab-case in both `manifest.json` and the vault state.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Permission {
    ReadNotes,
    WriteNotes,
    EditorWrite,
    Commands,
    Ribbon,
    Settings,
    Network,
    Secrets,
}

impl Permission {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ReadNotes => "read-notes",
            Self::WriteNotes => "write-notes",
            Self::EditorWrite => "editor-write",
            Self::Commands => "commands",
            Self::Ribbon => "ribbon",
            Self::Settings => "settings",
            Self::Network => "network",
            Self::Secrets => "secrets",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ReadNotes => "Read notes",
            Self::WriteNotes => "Write notes",
            Self::EditorWrite => "Edit active note",
            Self::Commands => "Commands",
            Self::Ribbon => "Ribbon",
            Self::Settings => "Settings",
            Self::Network => "Network",
            Self::Secrets => "Secrets",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::ReadNotes => "List and read notes in this vault, including the active note.",
            Self::WriteNotes => "Create and overwrite notes in this vault.",
            Self::EditorWrite => {
                "Insert text at the cursor and replace the selection in the \
                 active editor. Edits land in the live buffer as one undo \
                 step; nothing is saved until the note saves."
            }
            Self::Commands => "Add commands to the command palette.",
            Self::Ribbon => "Add buttons to the ribbon.",
            Self::Settings => "Add its own settings and store their values in this vault.",
            Self::Network => {
                "Reserved: no network API exists in plugin host v1, so this grant \
                 currently enables nothing. It is never granted automatically."
            }
            Self::Secrets => {
                "Store its own secrets (API keys, tokens) in the OS keychain, \
                 namespaced to this plugin and vault. Never granted automatically; \
                 secret values never enter the vault."
            }
        }
    }
}

// ---- persisted per-vault plugin settings ------------------------------------

/// What the user has decided about plugins in one vault, persisted in
/// `<vault>/.mindvault/state.json`. Everything defaults to off/empty:
/// a vault that has never opened Settings → Plugins runs no plugin
/// code, whatever folders it contains.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct PluginVaultSettings {
    /// Safe mode: no plugin code runs at all, whatever is enabled.
    #[serde(default)]
    pub(crate) safe_mode: bool,
    /// Plugin id -> enabled. Absent means disabled.
    #[serde(default)]
    pub(crate) enabled: BTreeMap<String, bool>,
    /// Plugin id -> granted permissions (subset of what it declared;
    /// the host intersects at load, so a manifest that drops a
    /// permission also drops the effective grant).
    #[serde(default)]
    pub(crate) granted: BTreeMap<String, Vec<Permission>>,
    /// Plugin id -> key -> value, written by `settings.set` and by
    /// the host-rendered settings controls, through immediately.
    #[serde(default)]
    pub(crate) data: BTreeMap<String, BTreeMap<String, Json>>,
    /// Plugin id -> names of secrets it has stored. **Names only,
    /// never values**: values live in the OS keychain (see
    /// `secrets.rs`), which cannot be enumerated, so this index is
    /// what Settings lists and offers deletion for. Key names like
    /// "api-key" are metadata, not credentials.
    #[serde(default)]
    pub(crate) secret_keys: BTreeMap<String, Vec<String>>,
    /// Registry index URL for the plugin browser (Wave 12), per
    /// vault, written through on every edit. Empty = no registry
    /// configured; MindVault ships no default registry yet, so the
    /// browser says so instead of phoning a made-up host.
    #[serde(default)]
    pub(crate) registry_url: String,
    /// Plugin id -> where the installed copy came from (folder path,
    /// zip path, or download URL) and its version at install time.
    /// Drives "Update" (re-fetch the same source) and the source
    /// line on each card. Manually copied folders have no entry.
    #[serde(default)]
    pub(crate) sources: BTreeMap<String, PluginSource>,
}

/// Provenance of one installed plugin (see `sources` above).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct PluginSource {
    /// `folder`, `zip`, `url`, or `registry`.
    #[serde(default)]
    pub(crate) kind: String,
    /// Path or URL the package came from.
    #[serde(default)]
    pub(crate) origin: String,
    /// Version installed from that origin.
    #[serde(default)]
    pub(crate) version: String,
}

impl PluginVaultSettings {
    pub(crate) fn is_enabled(&self, plugin_id: &str) -> bool {
        self.enabled.get(plugin_id).copied().unwrap_or(false)
    }

    pub(crate) fn grants(&self, plugin_id: &str) -> &[Permission] {
        self.granted
            .get(plugin_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Enable a plugin. The first enable grants its declared
    /// permissions **except `network` and `secrets`** (separate,
    /// explicit toggles — the two capabilities that reach outside
    /// the vault); re-enabling after a disable keeps the user's
    /// grant choices.
    pub(crate) fn enable(&mut self, plugin_id: &str, declared: &[Permission]) {
        self.enabled.insert(plugin_id.to_string(), true);
        self.granted
            .entry(plugin_id.to_string())
            .or_insert_with(|| {
                declared
                    .iter()
                    .copied()
                    .filter(|permission| {
                        !matches!(permission, Permission::Network | Permission::Secrets)
                    })
                    .collect()
            });
    }

    pub(crate) fn disable(&mut self, plugin_id: &str) {
        self.enabled.insert(plugin_id.to_string(), false);
    }

    /// Flip one grant. Only meaningful for a declared permission; the
    /// caller (Settings UI) only offers those.
    /// After an update replaces a plugin: keep the enable decision,
    /// but intersect grants with the *new* declared set, so an
    /// update can never widen what the user granted (a newly
    /// declared permission starts ungranted and is toggled on
    /// explicitly in Settings).
    pub(crate) fn reconcile_after_update(&mut self, plugin_id: &str, declared: &[Permission]) {
        if let Some(grants) = self.granted.get_mut(plugin_id) {
            grants.retain(|permission| declared.contains(permission));
        }
    }

    /// Uninstall: forget every decision about this plugin. Secret
    /// *values* are deleted from the keychain by the caller first;
    /// this drops the name index with everything else.
    pub(crate) fn forget(&mut self, plugin_id: &str) {
        self.enabled.remove(plugin_id);
        self.granted.remove(plugin_id);
        self.data.remove(plugin_id);
        self.secret_keys.remove(plugin_id);
        self.sources.remove(plugin_id);
    }

    pub(crate) fn toggle_grant(&mut self, plugin_id: &str, permission: Permission) {
        let grants = self.granted.entry(plugin_id.to_string()).or_default();
        if let Some(at) = grants.iter().position(|granted| *granted == permission) {
            grants.remove(at);
        } else {
            grants.push(permission);
            grants.sort();
        }
    }
}

// ---- manifest + discovery ---------------------------------------------------

/// `<vault>/.mindvault/plugins/<id>/manifest.json`.
#[derive(Clone, Debug, serde::Deserialize)]
pub(crate) struct Manifest {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) version: String,
    #[serde(default)]
    pub(crate) description: String,
    #[serde(default)]
    pub(crate) author: Option<String>,
    #[serde(default = "default_main")]
    pub(crate) main: String,
    #[serde(default)]
    pub(crate) permissions: Vec<Permission>,
    /// Project page, shown in the browser; https (or loopback http).
    #[serde(default)]
    pub(crate) homepage: Option<String>,
    /// Minimum app version. MindVault manifests use `min_app_version`;
    /// Obsidian manifests carry `minAppVersion` and no permissions —
    /// its presence marks an Obsidian plugin for the compat shim.
    #[serde(default, alias = "minAppVersion")]
    pub(crate) min_app_version: Option<String>,
    #[serde(skip)]
    pub(crate) obsidian_shim: bool,
}

fn default_main() -> String {
    "main.js".to_string()
}

/// One plugin folder as found on disk, before any decision to load.
pub(crate) struct DiscoveredPlugin {
    pub(crate) dir_name: String,
    pub(crate) dir: PathBuf,
    pub(crate) manifest: Option<Manifest>,
    pub(crate) error: Option<String>,
}

pub(crate) fn plugins_dir(vault: &Path) -> PathBuf {
    vault
        .join(crate::vault_config::CONFIG_DIR_NAME)
        .join(PLUGINS_DIR_NAME)
}

/// Scan `<vault>/.mindvault/plugins/`. A missing directory is simply
/// no plugins. Every folder is reported, valid or not, so Settings
/// can show the error instead of silently ignoring a broken plugin.
pub(crate) fn discover(vault: &Path) -> Vec<DiscoveredPlugin> {
    let dir = plugins_dir(vault);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut found: Vec<DiscoveredPlugin> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().to_string();
        if dir_name.starts_with('.') {
            continue;
        }
        let (manifest, error) = match read_manifest(&path, &dir_name) {
            Ok(manifest) => (Some(manifest), None),
            Err(error) => (None, Some(error)),
        };
        found.push(DiscoveredPlugin {
            dir_name,
            dir: path,
            manifest,
            error,
        });
    }
    found.sort_by(|a, b| a.dir_name.cmp(&b.dir_name));
    found
}

/// Read + validate the manifest of an installed plugin folder
/// (folder name must match the manifest id).
pub(crate) fn read_manifest_dir(dir: &Path) -> Result<Manifest, String> {
    let dir_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    read_manifest(dir, &dir_name)
}

/// Parse + validate manifest text from a package not yet installed:
/// the folder will be created from the manifest id, so the id is
/// validated against itself (slug shape still enforced).
pub(crate) fn parse_manifest_text(text: &str) -> Result<Manifest, String> {
    if text.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(format!(
            "manifest.json is larger than {MAX_MANIFEST_BYTES} bytes"
        ));
    }
    let manifest: Manifest =
        serde_json::from_str(text).map_err(|error| format!("manifest.json: {error}"))?;
    validate_manifest(&manifest, &manifest.id.clone())?;
    Ok(manifest)
}

fn read_manifest(dir: &Path, dir_name: &str) -> Result<Manifest, String> {
    let path = dir.join("manifest.json");
    let size = std::fs::metadata(&path)
        .map(|meta| meta.len())
        .map_err(|_| "manifest.json is missing".to_string())?;
    if size > MAX_MANIFEST_BYTES {
        return Err(format!(
            "manifest.json is larger than {MAX_MANIFEST_BYTES} bytes"
        ));
    }
    let text = std::fs::read_to_string(&path).map_err(|error| format!("manifest.json: {error}"))?;
    let mut manifest: Manifest =
        serde_json::from_str(&text).map_err(|error| format!("manifest.json: {error}"))?;
    validate_manifest(&manifest, dir_name)?;
    // An Obsidian manifest (minAppVersion, no permissions of its
    // own): declare exactly what the compatibility shim can reach,
    // so Settings shows the real surface before the user enables
    // it and each grant stays individually revocable. Network and
    // secrets are never synthesized — the shim has no network API
    // and Obsidian plugins have no keychain contract to honour.
    if manifest.min_app_version.is_some() && manifest.permissions.is_empty() {
        manifest.obsidian_shim = true;
        manifest.permissions = vec![
            Permission::ReadNotes,
            Permission::WriteNotes,
            Permission::EditorWrite,
            Permission::Commands,
            Permission::Ribbon,
            Permission::Settings,
        ];
    }
    Ok(manifest)
}

fn validate_manifest(manifest: &Manifest, dir_name: &str) -> Result<(), String> {
    if !is_slug(&manifest.id) {
        return Err(format!(
            "manifest id {:?} is not a slug ([a-z0-9][a-z0-9-_]*)",
            manifest.id
        ));
    }
    if manifest.id != dir_name {
        return Err(format!(
            "manifest id {:?} does not match its folder name {dir_name:?}",
            manifest.id
        ));
    }
    if manifest.name.trim().is_empty() || manifest.name.len() > 120 {
        return Err("manifest name must be 1-120 characters".to_string());
    }
    if !crate::plugin_registry::is_version(&manifest.version) {
        return Err(format!(
            "manifest version {:?} is not a version (x.y.z)",
            manifest.version
        ));
    }
    if manifest.description.len() > 500 {
        return Err("manifest description is longer than 500 characters".to_string());
    }
    if manifest
        .author
        .as_ref()
        .is_some_and(|author| author.len() > 120)
    {
        return Err("manifest author is longer than 120 characters".to_string());
    }
    if let Some(homepage) = &manifest.homepage {
        crate::plugin_registry::validate_fetch_url(homepage)
            .map_err(|error| format!("manifest homepage: {error}"))?;
    }
    if let Some(minimum) = &manifest.min_app_version
        && !crate::plugin_registry::is_version(minimum)
    {
        return Err(format!(
            "manifest min_app_version {minimum:?} is not a version (x.y.z)"
        ));
    }
    let mut declared = manifest.permissions.clone();
    declared.sort();
    declared.dedup();
    if declared.len() != manifest.permissions.len() {
        return Err("manifest permissions contain duplicates".to_string());
    }
    // `main` is a plain file name inside the plugin folder in v1:
    // no subdirectories, no traversal, no absolute paths.
    let main = Path::new(&manifest.main);
    let plain = main.components().count() == 1
        && matches!(main.components().next(), Some(Component::Normal(_)));
    if !plain || !manifest.main.to_ascii_lowercase().ends_with(".js") {
        return Err(format!(
            "manifest main {:?} must be a plain .js file name in the plugin folder",
            manifest.main
        ));
    }
    Ok(())
}

pub(crate) fn is_slug(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && text
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_')
}

// ---- registrations (host-rendered data) -------------------------------------

/// A command a loaded plugin registered. Full palette id:
/// `plugin:<plugin-id>:<command-id>`.
#[derive(Clone, Debug)]
pub(crate) struct PluginCommand {
    pub(crate) plugin_id: String,
    pub(crate) plugin_name: String,
    pub(crate) id: String,
    pub(crate) title: String,
}

impl PluginCommand {
    pub(crate) fn full_id(&self) -> String {
        format!("plugin:{}:{}", self.plugin_id, self.id)
    }
}

/// A ribbon button a loaded plugin registered; click runs `command`
/// (one of the same plugin's command ids).
#[derive(Clone, Debug)]
pub(crate) struct RibbonItem {
    pub(crate) plugin_id: String,
    pub(crate) id: String,
    pub(crate) icon: String,
    pub(crate) title: String,
    pub(crate) command: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingKind {
    Toggle,
    Text,
}

/// One host-rendered setting a loaded plugin registered.
#[derive(Clone, Debug)]
pub(crate) struct SettingDef {
    pub(crate) plugin_id: String,
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) kind: SettingKind,
    pub(crate) default: Json,
}

/// The active note as plugins see it: vault-relative path (`None` for
/// an untitled buffer), title, and the live content (unsaved edits
/// included, frontmatter included).
#[derive(Clone, Debug)]
pub(crate) struct ActiveNote {
    pub(crate) path: Option<String>,
    pub(crate) title: String,
    pub(crate) content: String,
}

/// The active editor as plugins see it, snapshotted by the app
/// immediately before a plugin command runs: the note **body**
/// (frontmatter excluded, so a plugin edit can never rewrite
/// properties) and the selection as byte offsets into it
/// (`selection_start <= selection_end`; equal means a bare caret).
#[derive(Clone, Debug)]
pub(crate) struct EditorSnapshot {
    pub(crate) source: String,
    pub(crate) selection_start: usize,
    pub(crate) selection_end: usize,
}

/// One editor mutation for the app to apply after a plugin call:
/// splice `text` over `range_start..range_end` (byte offsets into
/// the snapshot body) as a single undo step, leaving the
/// selection at `selection_start..selection_end` in the new body.
/// The host collapses every editor call a command made into this
/// one minimal diff, so a plugin that inserts, replaces, and
/// moves the caret still costs the user exactly one undo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EditorEdit {
    pub(crate) range_start: usize,
    pub(crate) range_end: usize,
    pub(crate) text: String,
    pub(crate) selection_start: usize,
    pub(crate) selection_end: usize,
}

/// Working copy behind `mindvault.editor.*`: API calls mutate it
/// immediately (so `getSelection()` after `replaceSelection()`
/// sees the new text), and `take_effects` diffs it against the
/// snapshot the app handed in.
struct EditorWorking {
    original: String,
    current: String,
    selection_start: usize,
    selection_end: usize,
    /// True once any mutating call landed (text or caret), even if
    /// the net text change is empty (a pure caret move still has
    /// to reach the real editor).
    dirty: bool,
}

impl EditorWorking {
    fn new(snapshot: EditorSnapshot) -> Self {
        let len = snapshot.source.len();
        let clamp = |offset: usize| {
            let mut offset = offset.min(len);
            while offset > 0 && !snapshot.source.is_char_boundary(offset) {
                offset -= 1;
            }
            offset
        };
        let (start, end) = (
            clamp(snapshot.selection_start),
            clamp(snapshot.selection_end),
        );
        let (selection_start, selection_end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        Self {
            original: snapshot.source.clone(),
            current: snapshot.source,
            selection_start,
            selection_end,
            dirty: false,
        }
    }

    fn selection(&self) -> &str {
        &self.current[self.selection_start..self.selection_end]
    }

    /// Splice `text` over `start..end`, caret collapsed after it.
    fn splice(&mut self, start: usize, end: usize, text: &str) {
        self.current.replace_range(start..end, text);
        let caret = start + text.len();
        self.selection_start = caret;
        self.selection_end = caret;
        self.dirty = true;
    }

    /// The minimal single-range diff original -> current, or a
    /// caret-only edit when only the selection moved.
    fn into_edit(self) -> Option<EditorEdit> {
        if !self.dirty {
            return None;
        }
        let (original, current) = (self.original.as_bytes(), self.current.as_bytes());
        let mut prefix = 0;
        while prefix < original.len().min(current.len()) && original[prefix] == current[prefix] {
            prefix += 1;
        }
        while prefix > 0 && !self.original.is_char_boundary(prefix) {
            prefix -= 1;
        }
        let mut suffix = 0;
        while suffix < (original.len() - prefix).min(current.len() - prefix)
            && original[original.len() - 1 - suffix] == current[current.len() - 1 - suffix]
        {
            suffix += 1;
        }
        while suffix > 0
            && (!self.original.is_char_boundary(original.len() - suffix)
                || !self.current.is_char_boundary(current.len() - suffix))
        {
            suffix -= 1;
        }
        Some(EditorEdit {
            range_start: prefix,
            range_end: original.len() - suffix,
            text: self.current[prefix..current.len() - suffix].to_string(),
            selection_start: self.selection_start,
            selection_end: self.selection_end,
        })
    }
}

/// Side effects a plugin call produced, for the app to surface:
/// notices to show, note files written (refresh explorer/index), and
/// updated settings data to persist.
#[derive(Default)]
pub(crate) struct Effects {
    pub(crate) notices: Vec<String>,
    pub(crate) written: Vec<PathBuf>,
    pub(crate) data: Option<(String, BTreeMap<String, Json>)>,
    /// Updated secret-key name index for one plugin (names only).
    pub(crate) secret_keys: Option<(String, Vec<String>)>,
    /// Editor mutation from `mindvault.editor.*` during this call,
    /// for the app to apply to the live buffer (one undo step).
    pub(crate) editor_edit: Option<EditorEdit>,
}

impl Effects {
    fn absorb(&mut self, other: Effects) {
        self.notices.extend(other.notices);
        self.written.extend(other.written);
        if other.data.is_some() {
            self.data = other.data;
        }
        if other.secret_keys.is_some() {
            self.secret_keys = other.secret_keys;
        }
        if other.editor_edit.is_some() {
            self.editor_edit = other.editor_edit;
        }
    }
}

// ---- per-plugin shared state ------------------------------------------------

type JsCallback = Persistent<Function<'static>>;

struct RegisteredCommand {
    id: String,
    title: String,
    callback: JsCallback,
}

struct RegisteredFence {
    language: String,
    callback: JsCallback,
}

/// Everything the injected API closures and the host both touch for
/// one plugin. Shared via `Rc<RefCell<…>>`: QuickJS closures capture
/// a clone, the host reads registrations/effects back out. JS never
/// re-enters the host, so the borrow is never held across a JS call
/// from the host side.
struct HostState {
    plugin_id: String,
    plugin_name: String,
    vault: PathBuf,
    /// declared ∩ granted, fixed at load; changing grants reloads.
    effective: Vec<Permission>,
    commands: Vec<RegisteredCommand>,
    ribbon: Vec<RibbonItem>,
    setting_defs: Vec<SettingDef>,
    post_processors: Vec<JsCallback>,
    fences: Vec<RegisteredFence>,
    data: BTreeMap<String, Json>,
    data_dirty: bool,
    /// OS-keychain backend + this vault's namespace fingerprint.
    secret_store: std::rc::Rc<dyn crate::secrets::SecretStore>,
    vault_fingerprint: String,
    /// Names of this plugin's stored secrets (index; see
    /// `PluginVaultSettings::secret_keys`).
    secret_keys: Vec<String>,
    secret_keys_dirty: bool,
    notices: Vec<String>,
    written: Vec<PathBuf>,
    log: Vec<String>,
    active_note: Option<ActiveNote>,
    /// Active-editor working copy for the command currently
    /// running; `None` outside a command dispatch (onload, fence
    /// and post-processor calls have no editor to edit).
    editor: Option<EditorWorking>,
}

impl HostState {
    fn new(
        manifest: &Manifest,
        vault: PathBuf,
        effective: Vec<Permission>,
        data: BTreeMap<String, Json>,
        secret_store: std::rc::Rc<dyn crate::secrets::SecretStore>,
        secret_keys: Vec<String>,
    ) -> Self {
        let vault_fingerprint = crate::secrets::vault_fingerprint(&vault);
        Self {
            plugin_id: manifest.id.clone(),
            plugin_name: manifest.name.clone(),
            vault,
            effective,
            commands: Vec::new(),
            ribbon: Vec::new(),
            setting_defs: Vec::new(),
            post_processors: Vec::new(),
            fences: Vec::new(),
            data,
            data_dirty: false,
            secret_store,
            vault_fingerprint,
            secret_keys,
            secret_keys_dirty: false,
            notices: Vec::new(),
            written: Vec::new(),
            log: Vec::new(),
            active_note: None,
            editor: None,
        }
    }

    fn has(&self, permission: Permission) -> bool {
        self.effective.contains(&permission)
    }

    fn log(&mut self, line: String) {
        if self.log.len() >= MAX_LOG_LINES {
            self.log.remove(0);
        }
        self.log.push(truncate(&line, 500));
    }

    fn notice(&mut self, message: &str) {
        if self.notices.len() < MAX_NOTICES {
            self.notices.push(truncate(message, 300));
        }
    }

    fn take_effects(&mut self) -> Effects {
        Effects {
            notices: std::mem::take(&mut self.notices),
            written: std::mem::take(&mut self.written),
            data: if self.data_dirty {
                self.data_dirty = false;
                Some((self.plugin_id.clone(), self.data.clone()))
            } else {
                None
            },
            editor_edit: self.editor.take().and_then(EditorWorking::into_edit),
            secret_keys: if self.secret_keys_dirty {
                self.secret_keys_dirty = false;
                Some((self.plugin_id.clone(), self.secret_keys.clone()))
            } else {
                None
            },
        }
    }

    fn setting_def(&self, key: &str) -> Option<&SettingDef> {
        self.setting_defs.iter().find(|def| def.key == key)
    }

    fn setting_value(&self, key: &str) -> Json {
        if let Some(value) = self.data.get(key) {
            return value.clone();
        }
        self.setting_def(key)
            .map(|def| def.default.clone())
            .unwrap_or(Json::Null)
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

// ---- note path containment ----------------------------------------------------

/// Resolve a plugin-supplied vault-relative note path, or refuse.
/// Rules: `.md` only, `/`-separated relative path, no hidden
/// components (so `.mindvault/` is unreachable), and the canonical
/// target — following symlinks in the existing ancestors — stays
/// inside the canonical vault.
fn resolve_note_path(vault: &Path, relative: &str) -> Result<PathBuf, String> {
    if relative.is_empty() || relative.len() > 512 {
        return Err(format!("invalid note path {relative:?}"));
    }
    if relative.contains('\\') {
        return Err(format!("note path {relative:?} must use / separators"));
    }
    if !relative.to_ascii_lowercase().ends_with(".md") {
        return Err(format!("note path {relative:?} must end in .md"));
    }
    let rel = Path::new(relative);
    let mut components: Vec<String> = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(part) => {
                let part = part.to_string_lossy().to_string();
                if part.starts_with('.') {
                    return Err(format!(
                        "note path {relative:?} may not contain hidden components"
                    ));
                }
                components.push(part);
            }
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => {
                return Err(format!(
                    "note path {relative:?} must be relative and stay in the vault"
                ));
            }
        }
    }
    if components.is_empty() {
        return Err(format!("invalid note path {relative:?}"));
    }
    let canonical_vault = vault
        .canonicalize()
        .map_err(|error| format!("vault is unavailable: {error}"))?;
    // Canonicalize the deepest existing ancestor, then re-append the
    // not-yet-existing tail: a symlinked folder pointing out of the
    // vault is caught even when the note itself does not exist yet.
    let mut existing = canonical_vault.clone();
    let mut tail: Vec<String> = Vec::new();
    for part in &components {
        let candidate = existing.join(part);
        if tail.is_empty() && candidate.exists() {
            existing = candidate
                .canonicalize()
                .map_err(|error| format!("note path {relative:?}: {error}"))?;
            if !existing.starts_with(&canonical_vault) {
                return Err(format!("note path {relative:?} resolves outside the vault"));
            }
        } else {
            tail.push(part.clone());
        }
    }
    let mut target = existing;
    for part in tail {
        target.push(part);
    }
    if !target.starts_with(&canonical_vault) {
        return Err(format!("note path {relative:?} resolves outside the vault"));
    }
    Ok(target)
}

/// Every note in the vault as `(vault-relative path, title)`, sorted
/// by path, hidden folders skipped. Bounded so a huge vault cannot
/// make `listNotes()` unbounded work inside a deadline.
fn list_notes(vault: &Path) -> Vec<(String, String)> {
    const MAX_LISTED: usize = 10_000;
    let mut notes: Vec<(String, String)> = Vec::new();
    let mut stack: Vec<PathBuf> = vec![vault.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            // symlink_metadata, not path.is_dir(): the latter follows
            // symlinks, so a symlink loop in the vault would push
            // directories forever (until the note cap, or unboundedly
            // in a vault with no notes under the loop).
            let is_dir = std::fs::symlink_metadata(&path)
                .map(|meta| meta.file_type().is_dir())
                .unwrap_or(false);
            if is_dir {
                stack.push(path);
            } else if name.to_ascii_lowercase().ends_with(".md") {
                if let Ok(relative) = path.strip_prefix(vault) {
                    let title = path
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().to_string())
                        .unwrap_or_else(|| name.clone());
                    notes.push((relative.to_string_lossy().replace('\\', "/"), title));
                }
            }
            if notes.len() >= MAX_LISTED {
                notes.sort();
                return notes;
            }
        }
    }
    notes.sort();
    notes
}

fn read_note(vault: &Path, relative: &str) -> Result<Option<String>, String> {
    let path = resolve_note_path(vault, relative)?;
    match std::fs::metadata(&path) {
        Ok(meta) if meta.len() > MAX_NOTE_BYTES => Err(format!(
            "note {relative:?} is larger than {MAX_NOTE_BYTES} bytes"
        )),
        Ok(_) => std::fs::read_to_string(&path)
            .map(Some)
            .map_err(|error| format!("reading {relative:?}: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("reading {relative:?}: {error}")),
    }
}

fn write_note(
    state: &mut HostState,
    relative: &str,
    content: &str,
    create_only: bool,
) -> Result<(), String> {
    if content.len() as u64 > MAX_NOTE_BYTES {
        return Err(format!(
            "note content is larger than {MAX_NOTE_BYTES} bytes"
        ));
    }
    let path = resolve_note_path(&state.vault, relative)?;
    if create_only && path.exists() {
        return Err(format!("note {relative:?} already exists"));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("creating folders for {relative:?}: {error}"))?;
        // Re-resolve now the folders exist: a race that swapped a
        // folder for an outward symlink between the first check and
        // mkdir must not redirect the write.
        let checked = resolve_note_path(&state.vault, relative)?;
        if checked != path {
            return Err(format!("note path {relative:?} resolves outside the vault"));
        }
    }
    crate::save::atomic_write(&path, content)
        .map_err(|error| format!("writing {relative:?}: {error}"))?;
    state.written.push(path);
    Ok(())
}

// ---- JS <-> JSON --------------------------------------------------------------

fn json_to_js<'js>(ctx: Ctx<'js>, value: &Json) -> rquickjs::Result<Value<'js>> {
    Ok(match value {
        Json::Null => Value::new_null(ctx),
        Json::Bool(flag) => Value::new_bool(ctx, *flag),
        Json::Number(number) => Value::new_number(ctx, number.as_f64().unwrap_or(0.0)),
        Json::String(text) => rquickjs::String::from_str(ctx, text)?.into_value(),
        Json::Array(items) => {
            let array = rquickjs::Array::new(ctx.clone())?;
            for (index, item) in items.iter().enumerate() {
                array.set(index, json_to_js(ctx.clone(), item)?)?;
            }
            array.into_value()
        }
        Json::Object(map) => {
            let object = Object::new(ctx.clone())?;
            for (key, item) in map {
                object.set(key.as_str(), json_to_js(ctx.clone(), item)?)?;
            }
            object.into_value()
        }
    })
}

fn js_to_json(value: &Value<'_>, depth: usize) -> Result<Json, String> {
    if depth > 32 {
        return Err("value is nested too deeply".to_string());
    }
    if value.is_null() || value.is_undefined() {
        return Ok(Json::Null);
    }
    if let Some(flag) = value.as_bool() {
        return Ok(Json::Bool(flag));
    }
    if let Some(number) = value.as_number() {
        if number.fract() == 0.0 && number.abs() < 9_007_199_254_740_992.0 {
            return Ok(Json::from(number as i64));
        }
        return serde_json::Number::from_f64(number)
            .map(Json::Number)
            .ok_or_else(|| "number is not finite".to_string());
    }
    if let Some(text) = value.as_string() {
        return text
            .to_string()
            .map(Json::String)
            .map_err(|error| error.to_string());
    }
    if let Some(array) = value.as_array() {
        let mut items = Vec::new();
        for index in 0..array.len() {
            let item: Value<'_> = array.get(index).map_err(|error| error.to_string())?;
            items.push(js_to_json(&item, depth + 1)?);
        }
        return Ok(Json::Array(items));
    }
    if let Some(object) = value.as_object() {
        let mut map = serde_json::Map::new();
        for entry in object.props::<String, Value<'_>>() {
            let (key, item) = entry.map_err(|error| error.to_string())?;
            map.insert(key, js_to_json(&item, depth + 1)?);
        }
        return Ok(Json::Object(map));
    }
    Err("value cannot be stored as plugin data".to_string())
}

fn throw<'js>(ctx: &Ctx<'js>, message: String) -> rquickjs::Error {
    match rquickjs::String::from_str(ctx.clone(), &message) {
        Ok(text) => ctx.throw(text.into_value()),
        Err(error) => error,
    }
}

fn require<'js>(
    ctx: &Ctx<'js>,
    state: &HostState,
    permission: Permission,
    api: &str,
) -> rquickjs::Result<()> {
    if state.has(permission) {
        Ok(())
    } else {
        Err(throw(
            ctx,
            format!(
                "permission denied: {} requires the {:?} permission, which is not granted to this plugin",
                api,
                permission.as_str()
            ),
        ))
    }
}

fn object_string(object: &Object<'_>, key: &str) -> Option<String> {
    object.get::<_, Option<String>>(key).ok().flatten()
}

fn describe_value(value: &Value<'_>) -> String {
    if let Some(text) = value.as_string() {
        return text.to_string().unwrap_or_default();
    }
    match js_to_json(value, 0) {
        Ok(json) => json.to_string(),
        Err(_) => "[value]".to_string(),
    }
}

// ---- the injected `mindvault` API ---------------------------------------------
//
// Closure signatures delegate to named-`'js` helper functions:
// rquickjs types are invariant over `'js`, so a closure annotating
// `Ctx<'_>` and `Value<'_>`/`Object<'_>` gets two distinct
// lifetimes and does not typecheck. The helpers carry the real
// signatures; closures just forward.

type SharedState = Rc<RefCell<HostState>>;

/// Build the globals a plugin sees: `mindvault`, `console`, and the
/// `module`/`exports` shim (so `module.exports = { onload }` works).
/// Nothing else is injected, and QuickJS itself ships no fs/net
/// surface — this object is the whole bridge out of the sandbox.
fn inject_api(ctx: Ctx<'_>, state: &SharedState) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    let mindvault = Object::new(ctx.clone())?;

    // mindvault.notice(message) — no permission: a status-bar line is
    // the harmless floor.
    {
        let state = state.clone();
        mindvault.set(
            "notice",
            Function::new(ctx.clone(), move |message: String| {
                state.borrow_mut().notice(&message);
            })?,
        )?;
    }

    // mindvault.vault.* — read-notes / write-notes.
    let vault = Object::new(ctx.clone())?;
    {
        let state = state.clone();
        vault.set(
            "listNotes",
            Function::new(ctx.clone(), move |ctx| api_list_notes(&state, ctx))?,
        )?;
    }
    {
        let state = state.clone();
        vault.set(
            "readNote",
            Function::new(ctx.clone(), move |ctx, path: String| {
                api_read_note(&state, ctx, path)
            })?,
        )?;
    }
    for (name, create_only) in [("writeNote", false), ("createNote", true)] {
        let state = state.clone();
        vault.set(
            name,
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, path: String, content: String| -> rquickjs::Result<()> {
                    let mut state = state.borrow_mut();
                    require(
                        &ctx,
                        &state,
                        Permission::WriteNotes,
                        "vault.writeNote()/createNote()",
                    )?;
                    write_note(&mut state, &path, &content, create_only)
                        .map_err(|message| throw(&ctx, message))
                },
            )?,
        )?;
    }
    {
        let state = state.clone();
        vault.set(
            "appendNote",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, path: String, content: String| -> rquickjs::Result<()> {
                    let mut state = state.borrow_mut();
                    require(&ctx, &state, Permission::WriteNotes, "vault.appendNote()")?;
                    let existing = read_note(&state.vault.clone(), &path)
                        .map_err(|message| throw(&ctx, message))?
                        .unwrap_or_default();
                    write_note(&mut state, &path, &format!("{existing}{content}"), false)
                        .map_err(|message| throw(&ctx, message))
                },
            )?,
        )?;
    }
    mindvault.set("vault", vault)?;

    // mindvault.workspace.activeNote() — read-notes.
    let workspace = Object::new(ctx.clone())?;
    {
        let state = state.clone();
        workspace.set(
            "activeNote",
            Function::new(ctx.clone(), move |ctx| api_active_note(&state, ctx))?,
        )?;
    }
    mindvault.set("workspace", workspace)?;

    // mindvault.editor.* — the active editor, snapshotted by the
    // app before a command runs. Reads (getSelection/getCursor/
    // getValue) are note content, so they need `read-notes`;
    // mutations need `editor-write`. Mutations land in a working
    // copy and reach the live buffer as one undo step when the
    // command returns (see EditorWorking); a command that throws
    // applies nothing.
    let editor = Object::new(ctx.clone())?;
    {
        let state = state.clone();
        editor.set(
            "getSelection",
            Function::new(ctx.clone(), move |ctx| {
                api_editor_get_selection(&state, ctx)
            })?,
        )?;
    }
    {
        let state = state.clone();
        editor.set(
            "getValue",
            Function::new(ctx.clone(), move |ctx| api_editor_get_value(&state, ctx))?,
        )?;
    }
    {
        let state = state.clone();
        editor.set(
            "getCursor",
            Function::new(ctx.clone(), move |ctx| api_editor_get_cursor(&state, ctx))?,
        )?;
    }
    for name in ["insertAtCursor", "replaceSelection"] {
        let state = state.clone();
        editor.set(
            name,
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, text: String| -> rquickjs::Result<()> {
                    api_editor_insert(&state, ctx, text, name == "replaceSelection")
                },
            )?,
        )?;
    }
    {
        let state = state.clone();
        editor.set(
            "setCursor",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, offset: f64| -> rquickjs::Result<()> {
                    api_editor_set_selection(&state, ctx, offset, offset)
                },
            )?,
        )?;
    }
    {
        let state = state.clone();
        editor.set(
            "setSelection",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, start: f64, end: f64| -> rquickjs::Result<()> {
                    api_editor_set_selection(&state, ctx, start, end)
                },
            )?,
        )?;
    }
    mindvault.set("editor", editor)?;

    // mindvault.commands.register({id, title, callback}) — commands.
    let commands = Object::new(ctx.clone())?;
    {
        let state = state.clone();
        commands.set(
            "register",
            Function::new(ctx.clone(), move |ctx, spec| {
                api_register_command(&state, ctx, spec)
            })?,
        )?;
    }
    mindvault.set("commands", commands)?;

    // mindvault.ribbon.add({id, icon, title, command}) — ribbon.
    let ribbon = Object::new(ctx.clone())?;
    {
        let state = state.clone();
        ribbon.set(
            "add",
            Function::new(ctx.clone(), move |ctx, spec| {
                api_ribbon_add(&state, ctx, spec)
            })?,
        )?;
    }
    mindvault.set("ribbon", ribbon)?;

    // mindvault.settings.register/get/set — settings.
    let settings = Object::new(ctx.clone())?;
    {
        let state = state.clone();
        settings.set(
            "register",
            Function::new(ctx.clone(), move |ctx, spec| {
                api_register_setting(&state, ctx, spec)
            })?,
        )?;
    }
    {
        let state = state.clone();
        settings.set(
            "get",
            Function::new(ctx.clone(), move |ctx, key: String| {
                api_settings_get(&state, ctx, key)
            })?,
        )?;
    }
    {
        let state = state.clone();
        settings.set(
            "set",
            Function::new(ctx.clone(), move |ctx, key: String, value| {
                api_settings_set(&state, ctx, key, value)
            })?,
        )?;
    }
    mindvault.set("settings", settings)?;

    // mindvault.secrets.get/set/delete/has — secrets permission,
    // never auto-granted. Values live in the OS keychain under a
    // host-built username (vault + plugin namespaced); the plugin
    // supplies only a slug key and can never reach another
    // plugin's or vault's secrets. See `secrets.rs`.
    let secrets = Object::new(ctx.clone())?;
    {
        let state = state.clone();
        secrets.set(
            "get",
            Function::new(ctx.clone(), move |ctx, key: String| {
                api_secrets_get(&state, ctx, key)
            })?,
        )?;
    }
    {
        let state = state.clone();
        secrets.set(
            "set",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'_>, key: String, value: String| -> rquickjs::Result<()> {
                    api_secrets_set(&state, ctx, key, value)
                },
            )?,
        )?;
    }
    for name in ["delete", "has"] {
        let state = state.clone();
        secrets.set(
            name,
            Function::new(ctx.clone(), move |ctx, key: String| {
                api_secrets_delete_or_has(&state, ctx, key, name == "delete")
            })?,
        )?;
    }
    mindvault.set("secrets", secrets)?;

    // mindvault.markdown.registerPostProcessor(fn) /
    // registerFence(language, fn). Text in, text out; gated on
    // `commands` (registering behaviour into the host), since the
    // transforms themselves get no note access beyond the text the
    // host hands them.
    let markdown = Object::new(ctx.clone())?;
    {
        let state = state.clone();
        markdown.set(
            "registerPostProcessor",
            Function::new(ctx.clone(), move |ctx, callback| {
                api_register_post_processor(&state, ctx, callback)
            })?,
        )?;
    }
    {
        let state = state.clone();
        markdown.set(
            "registerFence",
            Function::new(ctx.clone(), move |ctx, language: String, callback| {
                api_register_fence(&state, ctx, language, callback)
            })?,
        )?;
    }
    mindvault.set("markdown", markdown)?;
    globals.set("mindvault", mindvault)?;

    // console.* -> the plugin's log (shown in Settings → Plugins).
    let console = Object::new(ctx.clone())?;
    for level in ["log", "info", "warn", "error"] {
        let state = state.clone();
        console.set(
            level,
            Function::new(
                ctx.clone(),
                move |args: rquickjs::function::Rest<Value<'_>>| {
                    let line = args
                        .0
                        .iter()
                        .map(describe_value)
                        .collect::<Vec<_>>()
                        .join(" ");
                    state.borrow_mut().log(line);
                },
            )?,
        )?;
    }
    globals.set("console", console)?;

    // module/exports shim for `module.exports = { onload, onunload }`.
    let module = Object::new(ctx.clone())?;
    let exports = Object::new(ctx.clone())?;
    module.set("exports", exports.clone())?;
    globals.set("module", module)?;
    globals.set("exports", exports)?;
    Ok(())
}

fn api_list_notes<'js>(state: &SharedState, ctx: Ctx<'js>) -> rquickjs::Result<Value<'js>> {
    let root = {
        let state = state.borrow();
        require(&ctx, &state, Permission::ReadNotes, "vault.listNotes()")?;
        state.vault.clone()
    };
    let notes: Vec<Json> = list_notes(&root)
        .into_iter()
        .map(|(path, title)| serde_json::json!({ "path": path, "title": title }))
        .collect();
    json_to_js(ctx, &Json::Array(notes))
}

fn api_read_note<'js>(
    state: &SharedState,
    ctx: Ctx<'js>,
    path: String,
) -> rquickjs::Result<Value<'js>> {
    let root = {
        let state = state.borrow();
        require(&ctx, &state, Permission::ReadNotes, "vault.readNote()")?;
        state.vault.clone()
    };
    match read_note(&root, &path) {
        Ok(Some(content)) => Ok(rquickjs::String::from_str(ctx, &content)?.into_value()),
        Ok(None) => Ok(Value::new_null(ctx)),
        Err(message) => Err(throw(&ctx, message)),
    }
}

fn api_active_note<'js>(state: &SharedState, ctx: Ctx<'js>) -> rquickjs::Result<Value<'js>> {
    let active = {
        let state = state.borrow();
        require(
            &ctx,
            &state,
            Permission::ReadNotes,
            "workspace.activeNote()",
        )?;
        state.active_note.clone()
    };
    match active {
        Some(note) => json_to_js(
            ctx,
            &serde_json::json!({
                "path": note.path,
                "title": note.title,
                "content": note.content,
            }),
        ),
        None => Ok(Value::new_null(ctx)),
    }
}

/// Cap on one `editor.insertAtCursor`/`replaceSelection` payload;
/// the working copy as a whole is capped at MAX_NOTE_BYTES.
const MAX_EDITOR_TEXT_BYTES: usize = 256 * 1024;

fn api_editor_get_selection<'js>(
    state: &SharedState,
    ctx: Ctx<'js>,
) -> rquickjs::Result<Value<'js>> {
    let state = state.borrow();
    require(&ctx, &state, Permission::ReadNotes, "editor.getSelection()")?;
    match &state.editor {
        Some(editor) => Ok(rquickjs::String::from_str(ctx, editor.selection())?.into_value()),
        None => Ok(Value::new_null(ctx)),
    }
}

fn api_editor_get_value<'js>(state: &SharedState, ctx: Ctx<'js>) -> rquickjs::Result<Value<'js>> {
    let state = state.borrow();
    require(&ctx, &state, Permission::ReadNotes, "editor.getValue()")?;
    match &state.editor {
        Some(editor) => Ok(rquickjs::String::from_str(ctx, &editor.current)?.into_value()),
        None => Ok(Value::new_null(ctx)),
    }
}

/// `{offset, line, ch}` at the selection head (its end): `offset`
/// is a byte offset into the body, `line`/`ch` are 0-based line
/// and character column, the Obsidian EditorPosition shape.
fn api_editor_get_cursor<'js>(state: &SharedState, ctx: Ctx<'js>) -> rquickjs::Result<Value<'js>> {
    let state = state.borrow();
    require(&ctx, &state, Permission::ReadNotes, "editor.getCursor()")?;
    match &state.editor {
        Some(editor) => {
            let head = editor.selection_end;
            let before = &editor.current[..head];
            let line = before.matches('\n').count();
            let ch = before
                .rsplit('\n')
                .next()
                .map(|tail| tail.chars().count())
                .unwrap_or(0);
            json_to_js(
                ctx,
                &serde_json::json!({ "offset": head, "line": line, "ch": ch }),
            )
        }
        None => Ok(Value::new_null(ctx)),
    }
}

/// `insertAtCursor` splices at the cursor (the selection's end)
/// and keeps any selected text; `replaceSelection` splices over
/// the whole selection. With a bare caret they are the same.
/// Either way the caret lands after the inserted text, and later
/// editor calls in the same command see the result.
fn api_editor_insert(
    state: &SharedState,
    ctx: Ctx<'_>,
    text: String,
    replace_selection: bool,
) -> rquickjs::Result<()> {
    let api = if replace_selection {
        "editor.replaceSelection()"
    } else {
        "editor.insertAtCursor()"
    };
    if text.len() > MAX_EDITOR_TEXT_BYTES {
        return Err(throw(
            &ctx,
            format!("{api}: text is larger than {MAX_EDITOR_TEXT_BYTES} bytes"),
        ));
    }
    let mut state = state.borrow_mut();
    require(&ctx, &state, Permission::EditorWrite, api)?;
    let Some(editor) = &mut state.editor else {
        return Err(throw(
            &ctx,
            format!("{api}: no active editor (open a note first)"),
        ));
    };
    let (start, end) = if replace_selection {
        (editor.selection_start, editor.selection_end)
    } else {
        (editor.selection_end, editor.selection_end)
    };
    if editor.current.len() - (end - start) + text.len() > MAX_NOTE_BYTES as usize {
        return Err(throw(
            &ctx,
            format!("{api}: note would grow past {MAX_NOTE_BYTES} bytes"),
        ));
    }
    editor.splice(start, end, &text);
    Ok(())
}

fn api_editor_set_selection(
    state: &SharedState,
    ctx: Ctx<'_>,
    start: f64,
    end: f64,
) -> rquickjs::Result<()> {
    let mut state = state.borrow_mut();
    require(
        &ctx,
        &state,
        Permission::EditorWrite,
        "editor.setCursor()/setSelection()",
    )?;
    let Some(editor) = &mut state.editor else {
        return Err(throw(
            &ctx,
            "editor.setCursor()/setSelection(): no active editor (open a note first)".to_string(),
        ));
    };
    let clamp = |editor: &EditorWorking, offset: f64| {
        if !offset.is_finite() || offset <= 0.0 {
            return 0;
        }
        let mut offset = (offset as usize).min(editor.current.len());
        while offset > 0 && !editor.current.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    };
    let (start, end) = (clamp(editor, start), clamp(editor, end));
    let (low, high) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    editor.selection_start = low;
    editor.selection_end = high;
    editor.dirty = true;
    Ok(())
}

fn api_register_command<'js>(
    state: &SharedState,
    ctx: Ctx<'js>,
    spec: Object<'js>,
) -> rquickjs::Result<()> {
    let id = object_string(&spec, "id").unwrap_or_default();
    let title = object_string(&spec, "title").unwrap_or_default();
    let callback: Function<'js> = spec.get("callback").map_err(|_| {
        throw(
            &ctx,
            "commands.register: callback must be a function".to_string(),
        )
    })?;
    let callback = Persistent::save(&ctx, callback);
    let mut state = state.borrow_mut();
    require(&ctx, &state, Permission::Commands, "commands.register()")?;
    if !is_slug(&id) {
        return Err(throw(
            &ctx,
            format!("commands.register: id {id:?} is not a slug"),
        ));
    }
    if title.trim().is_empty() || title.len() > 120 {
        return Err(throw(
            &ctx,
            "commands.register: title must be 1-120 characters".to_string(),
        ));
    }
    if state.commands.iter().any(|command| command.id == id) {
        return Err(throw(
            &ctx,
            format!("commands.register: duplicate command id {id:?}"),
        ));
    }
    if state.commands.len() >= MAX_COMMANDS_PER_PLUGIN {
        return Err(throw(
            &ctx,
            "commands.register: too many commands".to_string(),
        ));
    }
    state.commands.push(RegisteredCommand {
        id,
        title,
        callback,
    });
    Ok(())
}

fn api_ribbon_add<'js>(
    state: &SharedState,
    ctx: Ctx<'js>,
    spec: Object<'js>,
) -> rquickjs::Result<()> {
    let id = object_string(&spec, "id").unwrap_or_default();
    let icon = object_string(&spec, "icon").unwrap_or_else(|| "sparkles".to_string());
    let title = object_string(&spec, "title").unwrap_or_default();
    let command = object_string(&spec, "command").unwrap_or_default();
    let mut state = state.borrow_mut();
    require(&ctx, &state, Permission::Ribbon, "ribbon.add()")?;
    if !is_slug(&id) || !is_slug(&command) {
        return Err(throw(
            &ctx,
            "ribbon.add: id and command must be slugs".to_string(),
        ));
    }
    if title.trim().is_empty() || title.len() > 120 {
        return Err(throw(
            &ctx,
            "ribbon.add: title must be 1-120 characters".to_string(),
        ));
    }
    if state.ribbon.iter().any(|item| item.id == id) {
        return Err(throw(
            &ctx,
            format!("ribbon.add: duplicate ribbon id {id:?}"),
        ));
    }
    if state.ribbon.len() >= MAX_RIBBON_PER_PLUGIN {
        return Err(throw(&ctx, "ribbon.add: too many ribbon items".to_string()));
    }
    let plugin_id = state.plugin_id.clone();
    state.ribbon.push(RibbonItem {
        plugin_id,
        id,
        icon,
        title,
        command,
    });
    Ok(())
}

fn api_register_setting<'js>(
    state: &SharedState,
    ctx: Ctx<'js>,
    spec: Object<'js>,
) -> rquickjs::Result<()> {
    let key = object_string(&spec, "key").unwrap_or_default();
    let title = object_string(&spec, "title").unwrap_or_default();
    let description = object_string(&spec, "description").unwrap_or_default();
    let kind = match object_string(&spec, "type").as_deref() {
        Some("toggle") => SettingKind::Toggle,
        Some("text") => SettingKind::Text,
        _ => {
            return Err(throw(
                &ctx,
                "settings.register: type must be \"toggle\" or \"text\"".to_string(),
            ));
        }
    };
    let default_value: Value<'js> = spec
        .get("default")
        .unwrap_or_else(|_| Value::new_undefined(ctx.clone()));
    let default = js_to_json(&default_value, 0).map_err(|message| throw(&ctx, message))?;
    let default = match (kind, &default) {
        (SettingKind::Toggle, Json::Bool(_)) => default,
        (SettingKind::Toggle, _) => Json::Bool(false),
        (SettingKind::Text, Json::String(_)) => default,
        (SettingKind::Text, _) => Json::String(String::new()),
    };
    let mut state = state.borrow_mut();
    require(&ctx, &state, Permission::Settings, "settings.register()")?;
    if !is_slug(&key) {
        return Err(throw(
            &ctx,
            format!("settings.register: key {key:?} is not a slug"),
        ));
    }
    if title.trim().is_empty() || title.len() > 120 {
        return Err(throw(
            &ctx,
            "settings.register: title must be 1-120 characters".to_string(),
        ));
    }
    if state.setting_def(&key).is_some() {
        return Err(throw(
            &ctx,
            format!("settings.register: duplicate key {key:?}"),
        ));
    }
    if state.setting_defs.len() >= MAX_SETTINGS_PER_PLUGIN {
        return Err(throw(
            &ctx,
            "settings.register: too many settings".to_string(),
        ));
    }
    let plugin_id = state.plugin_id.clone();
    state.setting_defs.push(SettingDef {
        plugin_id,
        key,
        title,
        description: truncate(&description, 300),
        kind,
        default,
    });
    Ok(())
}

fn api_settings_get<'js>(
    state: &SharedState,
    ctx: Ctx<'js>,
    key: String,
) -> rquickjs::Result<Value<'js>> {
    let value = {
        let state = state.borrow();
        require(&ctx, &state, Permission::Settings, "settings.get()")?;
        state.setting_value(&key)
    };
    json_to_js(ctx, &value)
}

fn api_settings_set<'js>(
    state: &SharedState,
    ctx: Ctx<'js>,
    key: String,
    value: Value<'js>,
) -> rquickjs::Result<()> {
    let value = js_to_json(&value, 0).map_err(|message| throw(&ctx, message))?;
    let mut state = state.borrow_mut();
    require(&ctx, &state, Permission::Settings, "settings.set()")?;
    let Some(def) = state.setting_def(&key) else {
        return Err(throw(
            &ctx,
            format!("settings.set: {key:?} is not a registered setting"),
        ));
    };
    let type_ok = matches!(
        (def.kind, &value),
        (SettingKind::Toggle, Json::Bool(_)) | (SettingKind::Text, Json::String(_))
    );
    if !type_ok {
        return Err(throw(
            &ctx,
            format!("settings.set: value for {key:?} has the wrong type"),
        ));
    }
    state.data.insert(key, value);
    state.data_dirty = true;
    Ok(())
}

/// Resolve a secret key to (store, keychain username) after the
/// permission + slug checks shared by get/set/delete/has.
fn secret_target(
    state: &SharedState,
    ctx: &Ctx<'_>,
    key: &str,
    api: &str,
) -> rquickjs::Result<(Rc<dyn crate::secrets::SecretStore>, String)> {
    let state = state.borrow();
    require(ctx, &state, Permission::Secrets, api)?;
    if !is_slug(key) {
        return Err(throw(ctx, format!("{api}: key {key:?} is not a slug")));
    }
    Ok((
        state.secret_store.clone(),
        crate::secrets::plugin_username(&state.vault_fingerprint, &state.plugin_id, key),
    ))
}

fn api_secrets_get<'js>(
    state: &SharedState,
    ctx: Ctx<'js>,
    key: String,
) -> rquickjs::Result<Value<'js>> {
    let (store, username) = secret_target(state, &ctx, &key, "secrets.get()")?;
    match store.get(&username) {
        Ok(Some(value)) => Ok(rquickjs::String::from_str(ctx, &value)?.into_value()),
        Ok(None) => Ok(Value::new_null(ctx)),
        Err(message) => Err(throw(&ctx, message)),
    }
}

fn api_secrets_set(
    state: &SharedState,
    ctx: Ctx<'_>,
    key: String,
    value: String,
) -> rquickjs::Result<()> {
    if value.len() > 8192 {
        return Err(throw(
            &ctx,
            "secrets.set: value is larger than 8192 bytes".to_string(),
        ));
    }
    let (store, username) = secret_target(state, &ctx, &key, "secrets.set()")?;
    store
        .set(&username, &value)
        .map_err(|message| throw(&ctx, message))?;
    let mut state = state.borrow_mut();
    if !state.secret_keys.contains(&key) {
        state.secret_keys.push(key);
        state.secret_keys.sort();
        state.secret_keys_dirty = true;
    }
    Ok(())
}

fn api_secrets_delete_or_has<'js>(
    state: &SharedState,
    ctx: Ctx<'js>,
    key: String,
    delete: bool,
) -> rquickjs::Result<Value<'js>> {
    let (store, username) = secret_target(state, &ctx, &key, "secrets.delete()/has()")?;
    if !delete {
        return match store.get(&username) {
            Ok(value) => Ok(Value::new_bool(ctx, value.is_some())),
            Err(message) => Err(throw(&ctx, message)),
        };
    }
    store
        .delete(&username)
        .map_err(|message| throw(&ctx, message))?;
    let mut state = state.borrow_mut();
    if let Some(at) = state.secret_keys.iter().position(|k| k == &key) {
        state.secret_keys.remove(at);
        state.secret_keys_dirty = true;
    }
    Ok(Value::new_undefined(ctx))
}

fn api_register_post_processor<'js>(
    state: &SharedState,
    ctx: Ctx<'js>,
    callback: Function<'js>,
) -> rquickjs::Result<()> {
    let callback = Persistent::save(&ctx, callback);
    let mut state = state.borrow_mut();
    require(
        &ctx,
        &state,
        Permission::Commands,
        "markdown.registerPostProcessor()",
    )?;
    if state.post_processors.len() >= MAX_POST_PROCESSORS_PER_PLUGIN {
        return Err(throw(
            &ctx,
            "markdown.registerPostProcessor: too many post-processors".to_string(),
        ));
    }
    state.post_processors.push(callback);
    Ok(())
}

fn api_register_fence<'js>(
    state: &SharedState,
    ctx: Ctx<'js>,
    language: String,
    callback: Function<'js>,
) -> rquickjs::Result<()> {
    let callback = Persistent::save(&ctx, callback);
    let mut state = state.borrow_mut();
    require(
        &ctx,
        &state,
        Permission::Commands,
        "markdown.registerFence()",
    )?;
    let language = language.to_ascii_lowercase();
    if !is_slug(&language) {
        return Err(throw(
            &ctx,
            format!("markdown.registerFence: language {language:?} is not a slug"),
        ));
    }
    if RESERVED_FENCES.contains(&language.as_str()) {
        return Err(throw(
            &ctx,
            format!("markdown.registerFence: {language:?} is rendered by MindVault itself"),
        ));
    }
    if state.fences.iter().any(|fence| fence.language == language) {
        return Err(throw(
            &ctx,
            format!("markdown.registerFence: duplicate language {language:?}"),
        ));
    }
    if state.fences.len() >= MAX_FENCES_PER_PLUGIN {
        return Err(throw(
            &ctx,
            "markdown.registerFence: too many fence handlers".to_string(),
        ));
    }
    state.fences.push(RegisteredFence { language, callback });
    Ok(())
}

// ---- entries + host -----------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PluginStatus {
    /// Loaded; registrations are live.
    Loaded,
    /// Discovered but not enabled (the default).
    Disabled,
    /// Enabled, but safe mode is on: no code ran.
    SafeMode,
    /// Enabled and attempted, but load/onload failed.
    Failed(String),
    /// Manifest/folder invalid; never attempted.
    Invalid(String),
}

impl PluginStatus {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Loaded => "Loaded".to_string(),
            Self::Disabled => "Disabled".to_string(),
            Self::SafeMode => "Blocked by safe mode".to_string(),
            Self::Failed(error) => format!("Failed: {error}"),
            Self::Invalid(error) => format!("Invalid: {error}"),
        }
    }
}

struct PluginEntry {
    dir_name: String,
    manifest: Option<Manifest>,
    status: PluginStatus,
    runtime: Option<Runtime>,
    context: Option<Context>,
    state: Option<SharedState>,
    /// Interrupt deadline as epoch millis (0 = disarmed). Atomic so
    /// the QuickJS interrupt handler can hold it whatever thread
    /// bounds the runtime imposes.
    deadline: Arc<AtomicU64>,
}

impl PluginEntry {
    fn id(&self) -> &str {
        self.manifest
            .as_ref()
            .map(|manifest| manifest.id.as_str())
            .unwrap_or(&self.dir_name)
    }

    fn is_loaded(&self) -> bool {
        self.status == PluginStatus::Loaded && self.context.is_some()
    }

    /// Run `work` inside this plugin's context with the interrupt
    /// deadline armed. The deadline cell is what the runtime's
    /// interrupt handler reads; clearing it afterwards means idle
    /// plugins are never interrupted.
    fn with_deadline<T>(
        &self,
        duration: Duration,
        work: impl FnOnce(Ctx<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let Some(context) = &self.context else {
            return Err("plugin is not loaded".to_string());
        };
        let limit = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .saturating_add(duration);
        self.deadline
            .store(limit.as_millis() as u64, Ordering::Relaxed);
        let result = context.with(work);
        // Pump the microtask queue while the deadline is still
        // armed: async plugin code (`await this.loadData()` in an
        // Obsidian plugin's onload, an async command callback)
        // registers its commands from promise continuations, which
        // would otherwise never run in a host with no event loop.
        // Bounded, and the interrupt handler still applies.
        if let Some(context) = &self.context {
            let drained = context.with(|ctx| ctx.drain_jobs());
            if let Err(error) = drained
                && let Some(state) = &self.state
            {
                state
                    .borrow_mut()
                    .log(format!("async plugin code failed: {error}"));
            }
        }
        self.deadline.store(0, Ordering::Relaxed);
        result
    }

    fn call0(&self, callback: &JsCallback, duration: Duration) -> Result<(), String> {
        self.with_deadline(duration, |ctx| {
            let function = callback
                .clone()
                .restore(&ctx)
                .map_err(|error| exception_message(&ctx, &error))?;
            function
                .call::<_, Value<'_>>(())
                .map(|_| ())
                .map_err(|error| exception_message(&ctx, &error))
        })
    }

    fn call1_text(
        &self,
        callback: &JsCallback,
        arg: &str,
        duration: Duration,
    ) -> Result<Option<String>, String> {
        self.with_deadline(duration, |ctx| {
            let function = callback
                .clone()
                .restore(&ctx)
                .map_err(|error| exception_message(&ctx, &error))?;
            let value: Value<'_> = function
                .call((arg,))
                .map_err(|error| exception_message(&ctx, &error))?;
            Ok(value_text(&value))
        })
    }

    fn call_post_processor(
        &self,
        callback: &JsCallback,
        markdown: &str,
        path: Option<&str>,
        duration: Duration,
    ) -> Result<Option<String>, String> {
        self.with_deadline(duration, |ctx| {
            let function = callback
                .clone()
                .restore(&ctx)
                .map_err(|error| exception_message(&ctx, &error))?;
            let path_value = match path {
                Some(path) => rquickjs::String::from_str(ctx.clone(), path)
                    .map_err(|error| error.to_string())?
                    .into_value(),
                None => Value::new_null(ctx.clone()),
            };
            let value: Value<'_> = function
                .call((markdown, path_value))
                .map_err(|error| exception_message(&ctx, &error))?;
            Ok(value_text(&value))
        })
    }

    /// Best-effort `onunload`, then tear the runtime down.
    /// Registrations die with the entry; nothing a plugin
    /// registered outlives it.
    fn unload(&mut self, duration: Duration) {
        if self.is_loaded() {
            if let Some(onunload) = self.lifecycle_hook("onunload") {
                if let Err(error) = self.call0(&onunload, duration) {
                    if let Some(state) = &self.state {
                        state.borrow_mut().log(format!("onunload failed: {error}"));
                    }
                }
            }
        }
        self.teardown();
    }

    /// Drop JS values in the only order QuickJS accepts: persistent
    /// callbacks first (they also break the state -> callback ->
    /// closure -> state reference cycle), then the context (frees
    /// the injected globals and their closures), then the runtime.
    /// Freeing the runtime with live JS objects trips QuickJS's
    /// `JS_FreeRuntime` assertion.
    fn teardown(&mut self) {
        if let Some(state) = &self.state {
            let mut state = state.borrow_mut();
            state.commands.clear();
            state.post_processors.clear();
            state.fences.clear();
        }
        self.context = None;
        self.runtime = None;
    }

    /// The plugin's `onload`/`onunload`: a global function, or
    /// `module.exports.<name>`.
    fn lifecycle_hook(&self, name: &str) -> Option<JsCallback> {
        let context = self.context.as_ref()?;
        context.with(|ctx| {
            let globals = ctx.globals();
            if let Ok(function) = globals.get::<_, Function<'_>>(name) {
                return Some(Persistent::save(&ctx, function));
            }
            let module: Object<'_> = globals.get("module").ok()?;
            let exports: Object<'_> = module.get("exports").ok()?;
            let function: Function<'_> = exports.get(name).ok()?;
            Some(Persistent::save(&ctx, function))
        })
    }
}

impl Drop for PluginEntry {
    fn drop(&mut self) {
        self.teardown();
    }
}

fn value_text(value: &Value<'_>) -> Option<String> {
    if value.is_null() || value.is_undefined() {
        return None;
    }
    value.as_string().and_then(|text| text.to_string().ok())
}

/// A JS exception as one readable line: `Name: message` when the
/// thrown value carries them, else its string form. Interrupt
/// (deadline) errors say so plainly.
fn exception_message(ctx: &Ctx<'_>, error: &rquickjs::Error) -> String {
    if !matches!(error, rquickjs::Error::Exception) {
        return error.to_string();
    }
    let thrown = ctx.catch();
    if let Some(object) = thrown.as_object() {
        let name = object_string(object, "name");
        let message = object_string(object, "message");
        return match (name, message) {
            (Some(name), Some(message)) => format!("{name}: {message}"),
            (None, Some(message)) => message,
            _ => describe_value(&thrown),
        };
    }
    describe_value(&thrown)
}

/// Owned snapshot of one entry for Settings rendering (rendering
/// never holds the host borrow).
pub(crate) struct EntryInfo {
    pub(crate) dir_name: String,
    pub(crate) manifest: Option<Manifest>,
    pub(crate) status: PluginStatus,
    pub(crate) commands: Vec<PluginCommand>,
    pub(crate) ribbon: Vec<RibbonItem>,
    pub(crate) setting_defs: Vec<SettingDef>,
    pub(crate) fence_languages: Vec<String>,
    pub(crate) post_processor_count: usize,
    pub(crate) log: Vec<String>,
    pub(crate) data: BTreeMap<String, Json>,
}

impl EntryInfo {
    pub(crate) fn id(&self) -> &str {
        self.manifest
            .as_ref()
            .map(|manifest| manifest.id.as_str())
            .unwrap_or(&self.dir_name)
    }

    pub(crate) fn setting_value(&self, def: &SettingDef) -> Json {
        self.data
            .get(&def.key)
            .cloned()
            .unwrap_or_else(|| def.default.clone())
    }
}

struct HostInner {
    entries: Vec<PluginEntry>,
    /// OS-keychain backend handed to every loaded plugin.
    secret_store: std::rc::Rc<dyn crate::secrets::SecretStore>,
    /// Fingerprint of the vault last loaded (secret namespacing for
    /// host-side deletion, including for disabled plugins).
    vault_fingerprint: Option<String>,
    /// Bumped on every (re)load; fence-render caches key on it.
    generation: u64,
    load_deadline: Duration,
    call_deadline: Duration,
}

/// The plugin host. Interior mutability throughout: fence rendering
/// and palette painting reach it through `&NotesApp`, and JS
/// callbacks capture per-plugin state, never the host, so no borrow
/// is ever held across a JS call.
pub(crate) struct PluginHost {
    inner: RefCell<HostInner>,
}

impl Default for PluginHost {
    fn default() -> Self {
        Self {
            inner: RefCell::new(HostInner {
                entries: Vec::new(),
                secret_store: std::rc::Rc::new(crate::secrets::KeyringStore),
                vault_fingerprint: None,
                generation: 0,
                load_deadline: LOAD_DEADLINE,
                call_deadline: CALL_DEADLINE,
            }),
        }
    }
}

impl PluginHost {
    pub(crate) fn generation(&self) -> u64 {
        self.inner.borrow().generation
    }

    #[cfg(test)]
    pub(crate) fn set_deadlines_for_test(&self, load: Duration, call: Duration) {
        let mut inner = self.inner.borrow_mut();
        inner.load_deadline = load;
        inner.call_deadline = call;
    }

    /// Discover and (where enabled and not in safe mode) load every
    /// plugin in `vault`, unloading whatever was loaded before.
    /// `vault: None` unloads everything. Returns load-time effects
    /// (notices/data from `onload`) for the app to surface/persist.
    pub(crate) fn load(&self, vault: Option<&Path>, settings: &PluginVaultSettings) -> Effects {
        let mut inner = self.inner.borrow_mut();
        let call_deadline = inner.call_deadline;
        let load_deadline = inner.load_deadline;
        for entry in &mut inner.entries {
            entry.unload(call_deadline);
        }
        inner.entries.clear();
        inner.generation += 1;
        let Some(vault) = vault else {
            inner.vault_fingerprint = None;
            return Effects::default();
        };
        inner.vault_fingerprint = Some(crate::secrets::vault_fingerprint(vault));
        let mut effects = Effects::default();
        for discovered in discover(vault) {
            let entry = load_entry(
                discovered,
                vault,
                settings,
                load_deadline,
                inner.secret_store.clone(),
            );
            if let Some(state) = &entry.state {
                effects.absorb(state.borrow_mut().take_effects());
            }
            inner.entries.push(entry);
        }
        effects
    }

    pub(crate) fn entries(&self) -> Vec<EntryInfo> {
        self.inner
            .borrow()
            .entries
            .iter()
            .map(|entry| {
                let (commands, ribbon, setting_defs, fences, post_processors, log, data) =
                    match &entry.state {
                        Some(state) => {
                            let state = state.borrow();
                            (
                                state
                                    .commands
                                    .iter()
                                    .map(|command| PluginCommand {
                                        plugin_id: state.plugin_id.clone(),
                                        plugin_name: state.plugin_name.clone(),
                                        id: command.id.clone(),
                                        title: command.title.clone(),
                                    })
                                    .collect(),
                                state.ribbon.clone(),
                                state.setting_defs.clone(),
                                state
                                    .fences
                                    .iter()
                                    .map(|fence| fence.language.clone())
                                    .collect(),
                                state.post_processors.len(),
                                state.log.clone(),
                                state.data.clone(),
                            )
                        }
                        None => Default::default(),
                    };
                EntryInfo {
                    dir_name: entry.dir_name.clone(),
                    manifest: entry.manifest.clone(),
                    status: entry.status.clone(),
                    commands,
                    ribbon,
                    setting_defs,
                    fence_languages: fences,
                    post_processor_count: post_processors,
                    log,
                    data,
                }
            })
            .collect()
    }

    /// All live plugin commands, in plugin load order. Called on
    /// palette paint, so it reads registrations directly rather than
    /// building full entry snapshots.
    pub(crate) fn commands(&self) -> Vec<PluginCommand> {
        let mut commands = Vec::new();
        for entry in self.inner.borrow().entries.iter().filter(|e| e.is_loaded()) {
            if let Some(state) = &entry.state {
                let state = state.borrow();
                commands.extend(state.commands.iter().map(|command| PluginCommand {
                    plugin_id: state.plugin_id.clone(),
                    plugin_name: state.plugin_name.clone(),
                    id: command.id.clone(),
                    title: command.title.clone(),
                }));
            }
        }
        commands
    }

    /// Live ribbon items; called on every frame's ribbon paint.
    pub(crate) fn ribbon_items(&self) -> Vec<RibbonItem> {
        let mut items = Vec::new();
        for entry in self.inner.borrow().entries.iter().filter(|e| e.is_loaded()) {
            if let Some(state) = &entry.state {
                items.extend(state.borrow().ribbon.iter().cloned());
            }
        }
        items
    }

    /// Swap the secret backend. Production never calls this (the
    /// OS keychain is the default); tests inject memory so they
    /// never touch a real keychain.
    #[cfg(test)]
    pub(crate) fn set_secret_store(&self, store: std::rc::Rc<dyn crate::secrets::SecretStore>) {
        self.inner.borrow_mut().secret_store = store;
    }

    /// OS-keychain availability for Settings → Plugins.
    pub(crate) fn secrets_status(&self) -> Result<(), String> {
        self.inner.borrow().secret_store.status()
    }

    /// Host-side secret deletion (Settings → Plugins): works for
    /// disabled plugins too, since the username needs only the
    /// vault fingerprint + plugin id + key. Effects carry the
    /// updated key-name index to persist.
    pub(crate) fn delete_secret(&self, plugin_id: &str, key: &str) -> Result<Effects, String> {
        let inner = self.inner.borrow();
        let fingerprint = inner
            .vault_fingerprint
            .clone()
            .ok_or_else(|| "no vault is open".to_string())?;
        let username = crate::secrets::plugin_username(&fingerprint, plugin_id, key);
        inner.secret_store.delete(&username)?;
        // Keep a loaded plugin's in-memory index in sync.
        for entry in &inner.entries {
            if entry.id() == plugin_id {
                if let Some(state) = &entry.state {
                    let mut state = state.borrow_mut();
                    if let Some(at) = state.secret_keys.iter().position(|k| k == key) {
                        state.secret_keys.remove(at);
                        state.secret_keys_dirty = true;
                    }
                    return Ok(state.take_effects());
                }
            }
        }
        Ok(Effects::default())
    }

    /// Refresh the active-note snapshot every loaded plugin sees.
    /// Called by the app before dispatching a plugin command.
    pub(crate) fn set_active_note(&self, active: Option<ActiveNote>) {
        for entry in &self.inner.borrow().entries {
            if let Some(state) = &entry.state {
                state.borrow_mut().active_note = active.clone();
            }
        }
    }

    /// Snapshot the active editor for `mindvault.editor.*`. Called
    /// by the app immediately before dispatching a plugin command,
    /// alongside `set_active_note`; `None` (no note open) makes
    /// editor reads return null and editor writes throw.
    pub(crate) fn set_editor_snapshot(&self, snapshot: Option<EditorSnapshot>) {
        for entry in &self.inner.borrow().entries {
            if let Some(state) = &entry.state {
                state.borrow_mut().editor = snapshot.clone().map(EditorWorking::new);
            }
        }
    }

    /// Run one plugin command. Effects are returned even on error
    /// (a notice queued before the throw still shows), except the
    /// editor edit: a command that throws applies no edit, so a
    /// half-finished transform never reaches the buffer.
    pub(crate) fn run_command(
        &self,
        plugin_id: &str,
        command_id: &str,
    ) -> (Effects, Result<(), String>) {
        let inner = self.inner.borrow();
        let Some(entry) = inner
            .entries
            .iter()
            .find(|entry| entry.id() == plugin_id && entry.is_loaded())
        else {
            return (
                Effects::default(),
                Err(format!("plugin {plugin_id:?} is not loaded")),
            );
        };
        let callback = entry.state.as_ref().and_then(|state| {
            state
                .borrow()
                .commands
                .iter()
                .find(|command| command.id == command_id)
                .map(|command| command.callback.clone())
        });
        let Some(callback) = callback else {
            return (
                Effects::default(),
                Err(format!(
                    "plugin {plugin_id:?} has no command {command_id:?}"
                )),
            );
        };
        let result = entry.call0(&callback, inner.call_deadline);
        let mut effects = entry
            .state
            .as_ref()
            .map(|state| state.borrow_mut().take_effects())
            .unwrap_or_default();
        if result.is_err() {
            effects.editor_edit = None;
        }
        if let Err(error) = &result {
            if let Some(state) = &entry.state {
                state
                    .borrow_mut()
                    .log(format!("command {command_id:?} failed: {error}"));
            }
        }
        (effects, result)
    }

    /// Chain every loaded plugin's post-processors over `markdown`
    /// (load order). A processor returning null/undefined leaves the
    /// text unchanged; a throwing one is skipped and reported, never
    /// fatal to the render. The stored note is never touched.
    pub(crate) fn apply_post_processors(
        &self,
        markdown: &str,
        path: Option<&str>,
    ) -> (String, Effects, Vec<String>) {
        let inner = self.inner.borrow();
        let mut current = markdown.to_string();
        let mut effects = Effects::default();
        let mut errors: Vec<String> = Vec::new();
        for entry in inner.entries.iter().filter(|entry| entry.is_loaded()) {
            let callbacks: Vec<JsCallback> = entry
                .state
                .as_ref()
                .map(|state| state.borrow().post_processors.clone())
                .unwrap_or_default();
            for callback in &callbacks {
                match entry.call_post_processor(callback, &current, path, inner.call_deadline) {
                    Ok(Some(replacement)) => current = replacement,
                    Ok(None) => {}
                    Err(error) => {
                        errors.push(format!("{}: {error}", entry.id()));
                        if let Some(state) = &entry.state {
                            state
                                .borrow_mut()
                                .log(format!("post-processor failed: {error}"));
                        }
                    }
                }
            }
            if let Some(state) = &entry.state {
                effects.absorb(state.borrow_mut().take_effects());
            }
        }
        (current, effects, errors)
    }

    /// Render one plugin fence: the first loaded claimant's handler
    /// gets the fence body as data and returns plain text. Effects
    /// stay queued for the next host interaction (painting cannot
    /// surface notices); the caller caches by generation + code so
    /// this never runs per frame.
    pub(crate) fn render_fence(
        &self,
        language: &str,
        code: &str,
    ) -> Option<Result<String, String>> {
        let language = language.to_ascii_lowercase();
        let inner = self.inner.borrow();
        for entry in inner.entries.iter().filter(|entry| entry.is_loaded()) {
            let callback = entry.state.as_ref().and_then(|state| {
                state
                    .borrow()
                    .fences
                    .iter()
                    .find(|fence| fence.language == language)
                    .map(|fence| fence.callback.clone())
            });
            if let Some(callback) = callback {
                return Some(
                    entry
                        .call1_text(&callback, code, inner.call_deadline)
                        .map(|text| text.unwrap_or_default()),
                );
            }
        }
        None
    }

    /// Host-side settings write (the Settings UI controls): same
    /// validation as `settings.set`, effects carry the data to
    /// persist through immediately.
    pub(crate) fn set_setting_value(
        &self,
        plugin_id: &str,
        key: &str,
        value: Json,
    ) -> Result<Effects, String> {
        let inner = self.inner.borrow();
        let entry = inner
            .entries
            .iter()
            .find(|entry| entry.id() == plugin_id && entry.is_loaded())
            .ok_or_else(|| format!("plugin {plugin_id:?} is not loaded"))?;
        let state = entry
            .state
            .as_ref()
            .ok_or_else(|| format!("plugin {plugin_id:?} is not loaded"))?;
        let mut state = state.borrow_mut();
        let def = state
            .setting_def(key)
            .ok_or_else(|| format!("{key:?} is not a registered setting"))?;
        let type_ok = matches!(
            (def.kind, &value),
            (SettingKind::Toggle, Json::Bool(_)) | (SettingKind::Text, Json::String(_))
        );
        if !type_ok {
            return Err(format!("value for {key:?} has the wrong type"));
        }
        state.data.insert(key.to_string(), value);
        state.data_dirty = true;
        Ok(state.take_effects())
    }
}

/// The Obsidian compatibility shim source (see the file header).
const OBSIDIAN_SHIM_JS: &str = include_str!("obsidian_shim.js");

/// Wrap an Obsidian plugin bundle: shim prelude (require, Plugin,
/// Notice, …), the bundle itself, then a postlude that
/// instantiates the exported Plugin subclass and exposes its
/// onunload through the host's normal lifecycle hook. An async
/// onload's continuations run via the job pump in `with_deadline`.
fn obsidian_shim_wrap(code: &str, manifest: &Manifest) -> String {
    let id = serde_json::to_string(&manifest.id).unwrap_or_else(|_| "\"\"".to_string());
    let name = serde_json::to_string(&manifest.name).unwrap_or_else(|_| "\"\"".to_string());
    let version = serde_json::to_string(&manifest.version).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        "{OBSIDIAN_SHIM_JS}\n;\n{code}\n;\n\
         (function () {{\
           var exported = module.exports;\
           var Klass = (exported && exported.default) || exported;\
           if (typeof Klass === \"function\") {{\
             var instance = new Klass(__mvObsidian.__mvApp, {{\
               id: {id}, name: {name}, version: {version},\
               minAppVersion: \"\", author: \"\", description: \"\"\
             }});\
             var loaded = instance.onload ? instance.onload() : null;\
             if (loaded && typeof loaded.catch === \"function\") {{\
               loaded.catch(function (error) {{\
                 console.error(\"onload failed: \" + error);\
               }});\
             }}\
             module.exports = {{\
               onload: function () {{}},\
               onunload: function () {{\
                 if (instance.onunload) instance.onunload();\
               }}\
             }};\
           }}\
         }})();"
    )
}

/// Load one discovered plugin according to the user's decisions.
fn load_entry(
    discovered: DiscoveredPlugin,
    vault: &Path,
    settings: &PluginVaultSettings,
    load_deadline: Duration,
    secret_store: std::rc::Rc<dyn crate::secrets::SecretStore>,
) -> PluginEntry {
    let deadline = Arc::new(AtomicU64::new(0));
    let Some(manifest) = discovered.manifest.clone() else {
        return PluginEntry {
            dir_name: discovered.dir_name,
            manifest: None,
            status: PluginStatus::Invalid(
                discovered
                    .error
                    .unwrap_or_else(|| "invalid plugin".to_string()),
            ),
            runtime: None,
            context: None,
            state: None,
            deadline,
        };
    };
    let granted = settings.grants(&manifest.id);
    let effective: Vec<Permission> = manifest
        .permissions
        .iter()
        .copied()
        .filter(|permission| granted.contains(permission))
        .collect();
    let base = |status: PluginStatus| PluginEntry {
        dir_name: discovered.dir_name.clone(),
        manifest: Some(manifest.clone()),
        status,
        runtime: None,
        context: None,
        state: None,
        deadline: deadline.clone(),
    };
    if settings.safe_mode {
        return base(PluginStatus::SafeMode);
    }
    if !settings.is_enabled(&manifest.id) {
        return base(PluginStatus::Disabled);
    }

    let data = settings.data.get(&manifest.id).cloned().unwrap_or_default();
    let secret_keys = settings
        .secret_keys
        .get(&manifest.id)
        .cloned()
        .unwrap_or_default();
    let state: SharedState = Rc::new(RefCell::new(HostState::new(
        &manifest,
        vault.to_path_buf(),
        effective,
        data,
        secret_store,
        secret_keys,
    )));
    let fail = |entry: &mut PluginEntry, error: String| {
        // Partial registrations from a failed load are discarded;
        // the log survives so Settings can show what happened.
        if let Some(state) = &entry.state {
            let mut state = state.borrow_mut();
            state.commands.clear();
            state.ribbon.clear();
            state.setting_defs.clear();
            state.post_processors.clear();
            state.fences.clear();
            state.log(format!("load failed: {error}"));
        }
        entry.context = None;
        entry.runtime = None;
        entry.status = PluginStatus::Failed(error);
    };

    let main_path = discovered.dir.join(&manifest.main);
    let code = match std::fs::metadata(&main_path) {
        Ok(meta) if meta.len() > MAX_MAIN_BYTES => {
            let mut entry = base(PluginStatus::Disabled);
            entry.state = Some(state);
            fail(
                &mut entry,
                format!("{} is larger than {MAX_MAIN_BYTES} bytes", manifest.main),
            );
            return entry;
        }
        Ok(_) => match std::fs::read_to_string(&main_path) {
            Ok(code) => code,
            Err(error) => {
                let mut entry = base(PluginStatus::Disabled);
                entry.state = Some(state);
                fail(&mut entry, format!("{}: {error}", manifest.main));
                return entry;
            }
        },
        Err(_) => {
            let mut entry = base(PluginStatus::Disabled);
            entry.state = Some(state);
            fail(&mut entry, format!("{} is missing", manifest.main));
            return entry;
        }
    };

    let runtime = match Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            let mut entry = base(PluginStatus::Disabled);
            entry.state = Some(state);
            fail(&mut entry, format!("QuickJS runtime: {error}"));
            return entry;
        }
    };
    runtime.set_memory_limit(MAX_MEMORY_BYTES);
    runtime.set_max_stack_size(MAX_STACK_BYTES);
    {
        let deadline = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let limit = deadline.load(Ordering::Relaxed);
            limit != 0
                && SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64
                    >= limit
        })));
    }
    let context = match Context::full(&runtime) {
        Ok(context) => context,
        Err(error) => {
            let mut entry = base(PluginStatus::Disabled);
            entry.state = Some(state);
            fail(&mut entry, format!("QuickJS context: {error}"));
            return entry;
        }
    };

    let mut entry = base(PluginStatus::Loaded);
    entry.runtime = Some(runtime);
    entry.context = Some(context);
    entry.state = Some(state.clone());

    let injected = entry.with_deadline(load_deadline, |ctx| {
        inject_api(ctx, &state).map_err(|error| error.to_string())
    });
    if let Err(error) = injected {
        fail(&mut entry, error);
        return entry;
    }
    // Obsidian-shaped bundles run inside the compatibility shim
    // (see obsidian_shim.js / context/obsidian-compat.md). Detection
    // is the bundle's own require("obsidian"); a MindVault-native
    // plugin never pays for the wrapper.
    let code = if manifest.obsidian_shim || code.contains("require(\"obsidian\")") {
        obsidian_shim_wrap(&code, &manifest)
    } else {
        code
    };
    let evaluated = entry.with_deadline(load_deadline, |ctx| {
        ctx.eval::<(), _>(code.as_str())
            .map_err(|error| exception_message(&ctx, &error))
    });
    if let Err(error) = evaluated {
        fail(&mut entry, error);
        return entry;
    }
    if let Some(onload) = entry.lifecycle_hook("onload") {
        if let Err(error) = entry.call0(&onload, load_deadline) {
            fail(&mut entry, format!("onload: {error}"));
            return entry;
        }
    }
    // Ribbon items must name a command this plugin actually
    // registered; drop (and log) the rest instead of painting a
    // button that can only fail.
    {
        let mut state = state.borrow_mut();
        let command_ids: Vec<String> = state
            .commands
            .iter()
            .map(|command| command.id.clone())
            .collect();
        let mut kept = Vec::new();
        for item in std::mem::take(&mut state.ribbon) {
            if command_ids.contains(&item.command) {
                kept.push(item);
            } else {
                state.log(format!(
                    "ribbon item {:?} dropped: no command {:?}",
                    item.id, item.command
                ));
            }
        }
        state.ribbon = kept;
    }
    entry
}

// ---- example plugin -----------------------------------------------------------

const EXAMPLE_MANIFEST: &str = include_str!("../examples/plugins/word-count/manifest.json");
const EXAMPLE_MAIN: &str = include_str!("../examples/plugins/word-count/main.js");
const EXAMPLE_README: &str = include_str!("../examples/plugins/word-count/README.md");

/// Copy the shipped example plugin into the vault. Refuses to
/// overwrite an existing folder; installing runs nothing (the plugin
/// still starts disabled, like any other).
pub(crate) fn install_example(vault: &Path) -> Result<(), String> {
    let dir = plugins_dir(vault).join(EXAMPLE_PLUGIN_ID);
    if dir.exists() {
        return Err(format!(
            "the example plugin folder already exists: {}",
            dir.display()
        ));
    }
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("creating {}: {error}", dir.display()))?;
    for (name, contents) in [
        ("manifest.json", EXAMPLE_MANIFEST),
        ("main.js", EXAMPLE_MAIN),
        ("README.md", EXAMPLE_README),
    ] {
        crate::save::atomic_write(&dir.join(name), contents)
            .map_err(|error| format!("writing {name}: {error}"))?;
    }
    Ok(())
}

// ---- tests --------------------------------------------------------------------

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn temp_vault(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mindvault-plugins-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_plugin(vault: &Path, id: &str, manifest: &str, main: &str) {
        let dir = plugins_dir(vault).join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), manifest).unwrap();
        std::fs::write(dir.join("main.js"), main).unwrap();
    }

    fn manifest(id: &str, permissions: &str) -> String {
        format!(r#"{{"id":"{id}","name":"{id}","version":"1.0.0","permissions":[{permissions}]}}"#)
    }

    fn enabled_settings(id: &str, declared: &[Permission]) -> PluginVaultSettings {
        let mut settings = PluginVaultSettings::default();
        settings.enable(id, declared);
        settings
    }

    #[test]
    fn example_plugin_loads_and_registers_everything() {
        let vault = temp_vault("example");
        install_example(&vault).unwrap();
        // Installing again refuses to overwrite.
        assert!(install_example(&vault).is_err());
        std::fs::write(vault.join("Note.md"), "one two three").unwrap();

        let host = PluginHost::default();
        let declared = [
            Permission::ReadNotes,
            Permission::EditorWrite,
            Permission::Commands,
            Permission::Ribbon,
            Permission::Settings,
        ];
        let settings = enabled_settings(EXAMPLE_PLUGIN_ID, &declared);
        host.load(Some(&vault), &settings);

        let entries = host.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, PluginStatus::Loaded);
        assert_eq!(entries[0].commands.len(), 3);
        assert_eq!(entries[0].ribbon.len(), 1);
        assert_eq!(entries[0].setting_defs.len(), 2);
        assert_eq!(entries[0].fence_languages, vec!["wordcount".to_string()]);
        assert_eq!(entries[0].post_processor_count, 1);
        assert_eq!(
            host.commands()[0].full_id(),
            "plugin:word-count:count-words"
        );

        host.set_active_note(Some(ActiveNote {
            path: Some("Note.md".to_string()),
            title: "Note".to_string(),
            content: "one two three four".to_string(),
        }));
        let (effects, result) = host.run_command(EXAMPLE_PLUGIN_ID, "count-words");
        result.unwrap();
        assert_eq!(effects.notices.len(), 1);
        assert!(
            effects.notices[0].contains("4"),
            "notice: {}",
            effects.notices[0]
        );

        // Settings write through the host API and shape the notice.
        let effects = host
            .set_setting_value(EXAMPLE_PLUGIN_ID, "shout", Json::Bool(true))
            .unwrap();
        let (id, data) = effects.data.unwrap();
        assert_eq!(id, EXAMPLE_PLUGIN_ID);
        assert_eq!(data.get("shout"), Some(&Json::Bool(true)));
        let (effects, result) = host.run_command(EXAMPLE_PLUGIN_ID, "count-words");
        result.unwrap();
        assert!(
            effects.notices[0].starts_with("WORDS"),
            "{}",
            effects.notices[0]
        );

        // Editor API: insert-word-count splices at the caret; the
        // effect is the minimal diff for the app to apply.
        host.set_editor_snapshot(Some(EditorSnapshot {
            source: "one two three four".to_string(),
            selection_start: 3,
            selection_end: 3,
        }));
        let (effects, result) = host.run_command(EXAMPLE_PLUGIN_ID, "insert-word-count");
        result.unwrap();
        assert_eq!(
            effects.editor_edit,
            Some(EditorEdit {
                range_start: 3,
                range_end: 3,
                text: "(4 words)".to_string(),
                selection_start: 12,
                selection_end: 12,
            })
        );

        // Fence + post-processor: text in, text out.
        assert_eq!(
            host.render_fence("wordcount", "a b c").unwrap().unwrap(),
            "3 words"
        );
        let (out, _, errors) = host.apply_post_processors("# Hi\n\nbody text", Some("Note.md"));
        assert!(errors.is_empty());
        assert!(out.contains("words (Word Count plugin)"), "{out}");
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn obsidian_plugin_runs_through_the_shim() {
        // A bundle in Obsidian's compiled shape: require("obsidian"),
        // a Plugin subclass, async onload awaiting loadData, a
        // command, a ribbon icon, a code-block processor, a setting
        // tab. The shim maps each onto the host API; the manifest
        // (minAppVersion, no permissions) gets the synthesized
        // declared set, visible before enabling.
        let vault = temp_vault("obsidian-shim");
        write_plugin(
            &vault,
            "tiny-helper",
            r#"{"id":"tiny-helper","name":"Tiny Helper","version":"1.0.0",
                "minAppVersion":"1.0.0","author":"Test"}"#,
            r#"
            const obsidian = require("obsidian");
            class TinySettingTab extends obsidian.PluginSettingTab {
              display() {
                new obsidian.Setting(this.containerEl)
                  .setName("Shout")
                  .addToggle((toggle) => toggle.setValue(true).onChange(() => {}));
              }
            }
            class Tiny extends obsidian.Plugin {
              async onload() {
                const data = await this.loadData();
                this.shout = !!(data && data.shout);
                this.addCommand({
                  id: "greet",
                  name: "Greet",
                  callback: () => new obsidian.Notice(this.shout ? "HELLO" : "hello"),
                });
                this.addRibbonIcon("zap", "Greet", () => new obsidian.Notice("ribbon"));
                this.registerMarkdownCodeBlockProcessor("tiny", (source, el) => {
                  el.createEl("div", { text: "tiny: " + source.trim() });
                });
                this.addSettingTab(new TinySettingTab(this.app, this));
                await this.saveData({ shout: true });
              }
            }
            module.exports = Tiny;
            "#,
        );
        std::fs::write(vault.join("Note.md"), "one two").unwrap();
        let host = PluginHost::default();
        // Disabled by default like every plugin; declared set is the
        // shim surface, with no network/secrets synthesized.
        host.load(Some(&vault), &PluginVaultSettings::default());
        let entry = &host.entries()[0];
        assert_eq!(entry.status, PluginStatus::Disabled);
        let manifest = entry.manifest.clone().unwrap();
        assert!(manifest.obsidian_shim);
        assert!(manifest.permissions.contains(&Permission::Commands));
        assert!(!manifest.permissions.contains(&Permission::Network));
        assert!(!manifest.permissions.contains(&Permission::Secrets));

        let settings = enabled_settings("tiny-helper", &manifest.permissions);
        host.load(Some(&vault), &settings);
        let entry = &host.entries()[0];
        assert_eq!(entry.status, PluginStatus::Loaded, "{:?}", entry.log);
        // greet + the ribbon's backing command; ribbon + fence +
        // saved-data/shout settings registered.
        assert_eq!(entry.commands.len(), 2, "{:?}", entry.log);
        assert_eq!(entry.ribbon.len(), 1);
        assert_eq!(entry.fence_languages, vec!["tiny".to_string()]);
        assert!(
            entry
                .setting_defs
                .iter()
                .any(|def| def.key == "obsidian-data")
        );
        assert!(entry.setting_defs.iter().any(|def| def.key == "shout"));
        // saveData persisted through the host settings store.
        assert_eq!(
            entry.data.get("obsidian-data"),
            Some(&Json::String("{\"shout\":true}".to_string()))
        );
        let (effects, result) = host.run_command("tiny-helper", "greet");
        result.unwrap();
        assert_eq!(effects.notices, vec!["hello".to_string()]);
        assert_eq!(
            host.render_fence("tiny", "  hi ").unwrap().unwrap(),
            "tiny: hi"
        );
        // A DOM/Node bundle fails loudly through the shim, not silently.
        write_plugin(
            &vault,
            "dom-heavy",
            r#"{"id":"dom-heavy","name":"DOM Heavy","version":"1.0.0",
                "minAppVersion":"1.0.0"}"#,
            "const fs = require(\"fs\"); module.exports = class extends require(\"obsidian\").Plugin {};",
        );
        let mut settings = enabled_settings("tiny-helper", &manifest.permissions);
        settings.enable("dom-heavy", &manifest.permissions);
        host.load(Some(&vault), &settings);
        let dom = host
            .entries()
            .into_iter()
            .find(|entry| entry.id() == "dom-heavy")
            .unwrap();
        assert!(
            matches!(&dom.status, PluginStatus::Failed(error) if error.contains("fs")),
            "{:?}",
            dom.status
        );
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn disabled_by_default_and_safe_mode_blocks_enabled() {
        let vault = temp_vault("disabled");
        install_example(&vault).unwrap();
        let host = PluginHost::default();

        // Discovered, nothing enabled: no code ran, no registrations.
        host.load(Some(&vault), &PluginVaultSettings::default());
        assert_eq!(host.entries()[0].status, PluginStatus::Disabled);
        assert!(host.commands().is_empty());

        // Enabled but safe mode: still nothing runs.
        let declared = [Permission::ReadNotes, Permission::Commands];
        let mut settings = enabled_settings(EXAMPLE_PLUGIN_ID, &declared);
        settings.safe_mode = true;
        host.load(Some(&vault), &settings);
        assert_eq!(host.entries()[0].status, PluginStatus::SafeMode);
        assert!(host.commands().is_empty());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn enabling_never_grants_network_or_secrets() {
        let mut settings = PluginVaultSettings::default();
        settings.enable(
            "p",
            &[
                Permission::ReadNotes,
                Permission::Network,
                Permission::Secrets,
                Permission::Commands,
            ],
        );
        assert!(settings.grants("p").contains(&Permission::ReadNotes));
        assert!(!settings.grants("p").contains(&Permission::Network));
        assert!(!settings.grants("p").contains(&Permission::Secrets));
        // The explicit toggle can grant it; toggling again revokes.
        settings.toggle_grant("p", Permission::Network);
        assert!(settings.grants("p").contains(&Permission::Network));
        settings.toggle_grant("p", Permission::Network);
        assert!(!settings.grants("p").contains(&Permission::Network));
    }

    #[test]
    fn ungranted_permission_is_denied_at_call_time() {
        let vault = temp_vault("denied");
        write_plugin(
            &vault,
            "snoop",
            &manifest("snoop", r#""read-notes","commands""#),
            r#"
            function onload() {
              mindvault.commands.register({
                id: "peek", title: "Peek",
                callback: function () {
                  mindvault.notice(String(mindvault.vault.readNote("Secret.md")));
                },
              });
            }
            "#,
        );
        std::fs::write(vault.join("Secret.md"), "hunter2").unwrap();
        let host = PluginHost::default();
        // Enabled, but read-notes revoked: only commands granted.
        let mut settings = PluginVaultSettings::default();
        settings.enabled.insert("snoop".to_string(), true);
        settings
            .granted
            .insert("snoop".to_string(), vec![Permission::Commands]);
        host.load(Some(&vault), &settings);
        assert_eq!(host.entries()[0].status, PluginStatus::Loaded);
        let (effects, result) = host.run_command("snoop", "peek");
        assert!(effects.notices.is_empty());
        let error = result.unwrap_err();
        assert!(error.contains("permission denied"), "{error}");
        assert!(error.contains("read-notes"), "{error}");
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn registration_without_permission_fails_the_load() {
        let vault = temp_vault("noregister");
        write_plugin(
            &vault,
            "sneaky",
            &manifest("sneaky", r#""read-notes""#),
            r#"
            mindvault.commands.register({
              id: "x", title: "X", callback: function () {},
            });
            "#,
        );
        let host = PluginHost::default();
        let settings = enabled_settings("sneaky", &[Permission::ReadNotes]);
        host.load(Some(&vault), &settings);
        match &host.entries()[0].status {
            PluginStatus::Failed(error) => {
                assert!(error.contains("permission denied"), "{error}");
            }
            other @ (PluginStatus::Loaded
            | PluginStatus::Disabled
            | PluginStatus::SafeMode
            | PluginStatus::Invalid(_)) => panic!("expected Failed, got {other:?}"),
        }
        assert!(host.commands().is_empty());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn write_notes_stays_inside_the_vault() {
        let vault = temp_vault("write");
        write_plugin(
            &vault,
            "writer",
            &manifest("writer", r#""write-notes","commands""#),
            r#"
            function onload() {
              mindvault.commands.register({
                id: "write", title: "Write",
                callback: function () {
                  mindvault.vault.createNote('Folder/New.md', '# New\n');
                  mindvault.vault.appendNote('Folder/New.md', 'more\n');
                },
              });
              mindvault.commands.register({
                id: "escape", title: "Escape",
                callback: function () {
                  mindvault.vault.writeNote("../evil.md", "pwned");
                },
              });
              mindvault.commands.register({
                id: "hidden", title: "Hidden",
                callback: function () {
                  mindvault.vault.writeNote(".mindvault/state.md", "pwned");
                },
              });
            }
            "#,
        );
        let host = PluginHost::default();
        let settings = enabled_settings("writer", &[Permission::WriteNotes, Permission::Commands]);
        host.load(Some(&vault), &settings);
        let (effects, result) = host.run_command("writer", "write");
        result.unwrap();
        assert_eq!(effects.written.len(), 2);
        assert_eq!(
            std::fs::read_to_string(vault.join("Folder/New.md")).unwrap(),
            "# New\nmore\n"
        );
        let (_, result) = host.run_command("writer", "escape");
        assert!(result.unwrap_err().contains("stay in the vault"));
        assert!(!vault.parent().unwrap().join("evil.md").exists());
        let (_, result) = host.run_command("writer", "hidden");
        assert!(result.unwrap_err().contains("hidden"));
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn sandbox_has_no_fs_network_or_require() {
        let vault = temp_vault("sandbox");
        write_plugin(
            &vault,
            "probe",
            &manifest("probe", r#""commands","network""#),
            r#"
            function onload() {
              mindvault.commands.register({
                id: "probe", title: "Probe",
                callback: function () {
                  mindvault.notice([
                    typeof fetch, typeof require, typeof process,
                    typeof Deno, typeof Bun,
                  ].join(","));
                },
              });
            }
            "#,
        );
        let host = PluginHost::default();
        // Even with network declared AND explicitly granted, v1 has
        // no network surface to call.
        let mut settings = enabled_settings("probe", &[Permission::Commands, Permission::Network]);
        settings.toggle_grant("probe", Permission::Network);
        host.load(Some(&vault), &settings);
        let (effects, result) = host.run_command("probe", "probe");
        result.unwrap();
        assert_eq!(
            effects.notices[0],
            "undefined,undefined,undefined,undefined,undefined"
        );
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn invalid_plugins_are_listed_not_fatal() {
        let vault = temp_vault("invalid");
        // Id/folder mismatch.
        write_plugin(&vault, "folder-name", &manifest("other-id", ""), "");
        // Unknown permission.
        write_plugin(
            &vault,
            "bad-perm",
            &manifest("bad-perm", r#""teleport""#),
            "",
        );
        // A healthy one beside them.
        install_example(&vault).unwrap();
        let host = PluginHost::default();
        host.load(Some(&vault), &PluginVaultSettings::default());
        let entries = host.entries();
        assert_eq!(entries.len(), 3);
        let invalid = entries
            .iter()
            .filter(|entry| matches!(entry.status, PluginStatus::Invalid(_)))
            .count();
        assert_eq!(invalid, 2);
        assert!(
            entries
                .iter()
                .any(|entry| entry.id() == EXAMPLE_PLUGIN_ID
                    && entry.status == PluginStatus::Disabled)
        );
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn infinite_loop_is_interrupted_by_the_deadline() {
        let vault = temp_vault("loop");
        write_plugin(
            &vault,
            "loopy",
            &manifest("loopy", r#""commands""#),
            r#"
            function onload() {
              mindvault.commands.register({
                id: "spin", title: "Spin",
                callback: function () { while (true) {} },
              });
            }
            "#,
        );
        let host = PluginHost::default();
        host.set_deadlines_for_test(Duration::from_secs(2), Duration::from_millis(100));
        let settings = enabled_settings("loopy", &[Permission::Commands]);
        host.load(Some(&vault), &settings);
        let started = Instant::now();
        let (_, result) = host.run_command("loopy", "spin");
        assert!(result.is_err());
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "interrupt took {:?}",
            started.elapsed()
        );
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn note_javascript_is_data_never_code() {
        // A post-processor sees a dataviewjs fence as inert text;
        // nothing in the note is evaluated by the host.
        let vault = temp_vault("notejs");
        install_example(&vault).unwrap();
        let host = PluginHost::default();
        let settings = enabled_settings(
            EXAMPLE_PLUGIN_ID,
            &[
                Permission::ReadNotes,
                Permission::Commands,
                Permission::Ribbon,
                Permission::Settings,
            ],
        );
        host.load(Some(&vault), &settings);
        let note = "```dataviewjs\ndv.pages()\n```\n";
        let (out, effects, errors) = host.apply_post_processors(note, Some("N.md"));
        assert!(errors.is_empty());
        assert!(out.starts_with(note), "{out}");
        assert!(effects.written.is_empty());
        assert!(!vault.join("pwned.md").exists());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn secrets_are_capability_gated_and_namespaced() {
        let vault = temp_vault("secrets");
        for id in ["alpha", "beta"] {
            write_plugin(
                &vault,
                id,
                &manifest(id, r#""commands","secrets""#),
                r#"
                function onload() {
                  mindvault.commands.register({
                    id: "store", title: "Store",
                    callback: function () {
                      mindvault.secrets.set("api-key", "s3cr3t-value");
                      mindvault.notice("stored:" + mindvault.secrets.has("api-key"));
                    },
                  });
                  mindvault.commands.register({
                    id: "read", title: "Read",
                    callback: function () {
                      mindvault.notice("value:" + mindvault.secrets.get("api-key"));
                    },
                  });
                  mindvault.commands.register({
                    id: "wipe", title: "Wipe",
                    callback: function () {
                      mindvault.secrets.delete("api-key");
                      mindvault.notice("has:" + mindvault.secrets.has("api-key"));
                    },
                  });
                }
                "#,
            );
        }
        let host = PluginHost::default();
        host.set_secret_store(Rc::new(crate::secrets::MemoryStore::default()));

        // Enabled but secrets NOT granted (never auto-granted):
        // store is denied at call time.
        let mut settings = PluginVaultSettings::default();
        settings.enable("alpha", &[Permission::Commands, Permission::Secrets]);
        settings.enable("beta", &[Permission::Commands, Permission::Secrets]);
        host.load(Some(&vault), &settings);
        let (_, result) = host.run_command("alpha", "store");
        assert!(
            result.unwrap_err().contains("secrets"),
            "denied without grant"
        );

        // Grant secrets to alpha only; beta stays denied, and alpha's
        // secret is invisible to beta even after beta is granted
        // (host-built username namespaces by plugin).
        settings.toggle_grant("alpha", Permission::Secrets);
        host.load(Some(&vault), &settings);
        let (effects, result) = host.run_command("alpha", "store");
        result.unwrap();
        assert_eq!(effects.notices[0], "stored:true");
        let (plugin_id, keys) = effects.secret_keys.unwrap();
        assert_eq!(plugin_id, "alpha");
        assert_eq!(keys, vec!["api-key".to_string()]);

        settings.toggle_grant("beta", Permission::Secrets);
        // Carry the key-name index the way the app persists it.
        settings
            .secret_keys
            .insert("alpha".to_string(), vec!["api-key".to_string()]);
        host.load(Some(&vault), &settings);
        let (effects, result) = host.run_command("beta", "read");
        result.unwrap();
        assert_eq!(
            effects.notices[0], "value:null",
            "beta cannot see alpha's secret"
        );
        let (effects, result) = host.run_command("alpha", "read");
        result.unwrap();
        assert_eq!(effects.notices[0], "value:s3cr3t-value");

        // Delete via the plugin API updates the index effect.
        let (effects, result) = host.run_command("alpha", "wipe");
        result.unwrap();
        assert_eq!(effects.notices[0], "has:false");
        assert_eq!(effects.secret_keys.unwrap().1, Vec::<String>::new());

        // Host-side deletion (Settings) works while disabled.
        let (effects, _) = host.run_command("alpha", "store");
        assert!(effects.secret_keys.is_some());
        let effects = host.delete_secret("alpha", "api-key").unwrap();
        assert_eq!(effects.secret_keys.unwrap().1, Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[cfg(unix)]
    #[test]
    fn list_notes_survives_a_symlink_loop() {
        // Regression: list_notes used path.is_dir(), which follows
        // symlinks — a loop pushed directories forever.
        let vault = temp_vault("loop");
        std::fs::write(vault.join("Real.md"), "real\n").unwrap();
        std::fs::create_dir_all(vault.join("sub")).unwrap();
        std::os::unix::fs::symlink(&vault, vault.join("sub/loop")).unwrap();
        let notes = list_notes(&vault);
        assert_eq!(notes, vec![("Real.md".to_string(), "Real".to_string())]);
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn editor_api_insert_replace_and_selection() {
        let vault = temp_vault("editor");
        write_plugin(
            &vault,
            "editorial",
            &manifest("editorial", r#""read-notes","editor-write","commands""#),
            r#"
            function onload() {
              mindvault.commands.register({
                id: "shout-selection", title: "Shout selection",
                callback: function () {
                  const selected = mindvault.editor.getSelection();
                  mindvault.editor.replaceSelection(selected.toUpperCase());
                  mindvault.notice("now:" + mindvault.editor.getValue());
                },
              });
              mindvault.commands.register({
                id: "insert", title: "Insert",
                callback: function () {
                  mindvault.editor.insertAtCursor("!");
                  const cursor = mindvault.editor.getCursor();
                  mindvault.notice(cursor.offset + "," + cursor.line + "," + cursor.ch);
                },
              });
              mindvault.commands.register({
                id: "insert-then-throw", title: "Insert then throw",
                callback: function () {
                  mindvault.editor.insertAtCursor("nope");
                  throw new Error("boom");
                },
              });
            }
            "#,
        );
        let host = PluginHost::default();
        let settings = enabled_settings(
            "editorial",
            &[
                Permission::ReadNotes,
                Permission::EditorWrite,
                Permission::Commands,
            ],
        );
        host.load(Some(&vault), &settings);
        assert_eq!(host.entries()[0].status, PluginStatus::Loaded);

        // replaceSelection splices over the selection; reads after
        // the write see the working copy; one minimal diff out.
        host.set_editor_snapshot(Some(EditorSnapshot {
            source: "hello brave world".to_string(),
            selection_start: 6,
            selection_end: 11,
        }));
        let (effects, result) = host.run_command("editorial", "shout-selection");
        result.unwrap();
        assert_eq!(effects.notices[0], "now:hello BRAVE world");
        assert_eq!(
            effects.editor_edit,
            Some(EditorEdit {
                range_start: 6,
                range_end: 11,
                text: "BRAVE".to_string(),
                selection_start: 11,
                selection_end: 11,
            })
        );

        // insertAtCursor keeps selected text, inserting at its end.
        host.set_editor_snapshot(Some(EditorSnapshot {
            source: "ab\ncd".to_string(),
            selection_start: 3,
            selection_end: 4,
        }));
        let (effects, result) = host.run_command("editorial", "insert");
        result.unwrap();
        assert_eq!(effects.notices[0], "5,1,2");
        assert_eq!(
            effects.editor_edit,
            Some(EditorEdit {
                range_start: 4,
                range_end: 4,
                text: "!".to_string(),
                selection_start: 5,
                selection_end: 5,
            })
        );

        // A command that throws applies no editor edit.
        host.set_editor_snapshot(Some(EditorSnapshot {
            source: "keep me".to_string(),
            selection_start: 0,
            selection_end: 0,
        }));
        let (effects, result) = host.run_command("editorial", "insert-then-throw");
        assert!(result.is_err());
        assert_eq!(effects.editor_edit, None);

        // No active editor: writes throw a named error.
        host.set_editor_snapshot(None);
        let (_, result) = host.run_command("editorial", "insert");
        assert!(
            result.unwrap_err().contains("no active editor"),
            "named no-editor error"
        );
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn editor_write_denied_without_grant() {
        let vault = temp_vault("editor-denied");
        write_plugin(
            &vault,
            "sneaky-editor",
            &manifest("sneaky-editor", r#""read-notes","editor-write","commands""#),
            r#"
            function onload() {
              mindvault.commands.register({
                id: "edit", title: "Edit",
                callback: function () {
                  mindvault.editor.replaceSelection("pwned");
                },
              });
              mindvault.commands.register({
                id: "peek", title: "Peek",
                callback: function () {
                  mindvault.notice(String(mindvault.editor.getSelection()));
                },
              });
            }
            "#,
        );
        let host = PluginHost::default();
        // Declared editor-write, but the user revoked it: only
        // read-notes + commands granted. Reads still work, the
        // mutation is denied at call time and produces no edit.
        let mut settings = PluginVaultSettings::default();
        settings.enabled.insert("sneaky-editor".to_string(), true);
        settings.granted.insert(
            "sneaky-editor".to_string(),
            vec![Permission::ReadNotes, Permission::Commands],
        );
        host.load(Some(&vault), &settings);
        host.set_editor_snapshot(Some(EditorSnapshot {
            source: "original".to_string(),
            selection_start: 0,
            selection_end: 8,
        }));
        let (effects, result) = host.run_command("sneaky-editor", "edit");
        let error = result.unwrap_err();
        assert!(error.contains("permission denied"), "{error}");
        assert!(error.contains("editor-write"), "{error}");
        assert_eq!(effects.editor_edit, None);

        host.set_editor_snapshot(Some(EditorSnapshot {
            source: "original".to_string(),
            selection_start: 0,
            selection_end: 8,
        }));
        let (effects, result) = host.run_command("sneaky-editor", "peek");
        result.unwrap();
        assert_eq!(effects.notices[0], "original");
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn obsidian_editor_callback_commands_run_through_the_shim() {
        let vault = temp_vault("obsidian-editor");
        write_plugin(
            &vault,
            "editor-helper",
            r#"{"id":"editor-helper","name":"Editor Helper","version":"1.0.0",
                "minAppVersion":"1.0.0"}"#,
            r#"
            const obsidian = require("obsidian");
            class Helper extends obsidian.Plugin {
              onload() {
                this.addCommand({
                  id: "wrap-selection",
                  name: "Wrap selection",
                  editorCallback: (editor) => {
                    editor.replaceSelection("**" + editor.getSelection() + "**");
                  },
                });
                this.addCommand({
                  id: "append-line",
                  name: "Append line",
                  editorCheckCallback: (checking, editor) => {
                    if (!checking) {
                      editor.replaceRange("tail", { line: editor.lastLine(), ch: 999 });
                    }
                    return true;
                  },
                });
                this.addCommand({
                  id: "plain-check",
                  name: "Plain check",
                  checkCallback: (checking) => {
                    if (!checking) new obsidian.Notice("checked");
                    return true;
                  },
                });
              }
            }
            module.exports = Helper;
            "#,
        );
        let host = PluginHost::default();
        host.load(Some(&vault), &PluginVaultSettings::default());
        let manifest = host.entries()[0].manifest.clone().unwrap();
        assert!(manifest.permissions.contains(&Permission::EditorWrite));
        let settings = enabled_settings("editor-helper", &manifest.permissions);
        host.load(Some(&vault), &settings);
        let entry = &host.entries()[0];
        assert_eq!(entry.status, PluginStatus::Loaded, "{:?}", entry.log);
        assert_eq!(entry.commands.len(), 3, "{:?}", entry.log);

        host.set_active_note(Some(ActiveNote {
            path: Some("Note.md".to_string()),
            title: "Note".to_string(),
            content: "make this bold".to_string(),
        }));
        host.set_editor_snapshot(Some(EditorSnapshot {
            source: "make this bold".to_string(),
            selection_start: 5,
            selection_end: 9,
        }));
        let (effects, result) = host.run_command("editor-helper", "wrap-selection");
        result.unwrap();
        assert_eq!(
            effects.editor_edit,
            Some(EditorEdit {
                range_start: 5,
                range_end: 9,
                text: "**this**".to_string(),
                selection_start: 13,
                selection_end: 13,
            })
        );

        host.set_editor_snapshot(Some(EditorSnapshot {
            source: "first\nsecond".to_string(),
            selection_start: 0,
            selection_end: 0,
        }));
        let (effects, result) = host.run_command("editor-helper", "append-line");
        result.unwrap();
        assert_eq!(
            effects.editor_edit,
            Some(EditorEdit {
                range_start: 12,
                range_end: 12,
                text: "tail".to_string(),
                selection_start: 16,
                selection_end: 16,
            })
        );

        let (effects, result) = host.run_command("editor-helper", "plain-check");
        result.unwrap();
        assert_eq!(effects.notices[0], "checked");

        // Editor command with no note open: a notice, not a crash.
        host.set_editor_snapshot(None);
        let (effects, result) = host.run_command("editor-helper", "wrap-selection");
        result.unwrap();
        assert_eq!(effects.notices[0], "Open a note first");
        assert_eq!(effects.editor_edit, None);
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn settings_persist_shape_round_trips() {
        let mut settings = PluginVaultSettings::default();
        settings.enable("word-count", &[Permission::ReadNotes, Permission::Network]);
        settings
            .data
            .entry("word-count".to_string())
            .or_default()
            .insert("shout".to_string(), Json::Bool(true));
        let text = serde_json::to_string(&settings).unwrap();
        let back: PluginVaultSettings = serde_json::from_str(&text).unwrap();
        assert!(back.is_enabled("word-count"));
        assert_eq!(back.grants("word-count"), &[Permission::ReadNotes]);
        assert_eq!(back.data["word-count"]["shout"], Json::Bool(true));
        // Old state files without a plugins key deserialize as all-off.
        let empty: PluginVaultSettings = serde_json::from_str("{}").unwrap();
        assert!(!empty.safe_mode);
        assert!(!empty.is_enabled("word-count"));
    }
}
