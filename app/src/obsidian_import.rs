//! Obsidian configuration import (Wave 12): read a vault's
//! `.obsidian/` directory and translate what honestly maps onto
//! MindVault settings, hotkeys, core-plugin toggles, daily/template
//! configuration and bookmarks — and say, per item, what does not
//! map and why. The feasibility record for running Obsidian's
//! community plugins is `context/obsidian-compat.md`; the subset
//! shim that record calls viable lives in `plugins.rs`
//! (`OBSIDIAN_SHIM_JS`) and the classifier below decides, per
//! installed plugin, whether that shim has a chance.
//!
//! This module is the pure half: it reads files and produces an
//! [`ImportPlan`] (a settings patch + a migration report). It writes
//! nothing. Applying the plan — mutating live settings, rebinding
//! chords, persisting write-through — is the app's job
//! (`app/obsidian_pane.rs`), so the dry-run preview in Settings →
//! Migration and the tests here exercise exactly the same mapping.
//!
//! Honesty rules, enforced by construction:
//!
//! * Every file found in `.obsidian/` is accounted for in the
//!   report: mapped, partially mapped, not mapped (with the reason),
//!   or unreadable. Nothing is silently dropped.
//! * A setting is only reported "mapped" when MindVault has the
//!   same knob and the plan carries the value. Look-alikes with
//!   different semantics are "partial" and say how they differ.
//! * Community plugins are never copied or enabled by the import.
//!   They are inventoried and classified (built-in equivalent /
//!   shim candidate / unsupported); installing one into
//!   `.mindvault/plugins/` stays an explicit, separate act, and the
//!   plugin host still starts it disabled.
//! * Hotkeys import as a named profile, never as a silent overwrite:
//!   the app saves the current bindings as a profile first, so the
//!   switch is reversible from the same screen.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value as Json;

use crate::bookmarks::{Bookmark, BookmarkNode, BookmarkTarget};
use crate::commands::{Chord, Overrides};
use crate::periodic::{Period, PeriodConfig};

/// The config directory inside an Obsidian vault.
pub(crate) const OBSIDIAN_DIR_NAME: &str = ".obsidian";
/// A config file larger than this is reported, not parsed: real
/// `.obsidian/*.json` files are kilobytes; a multi-megabyte one is
/// corrupt or hostile, and the import must stay a dry run that
/// cannot hang the settings pane.
const MAX_CONFIG_BYTES: u64 = 2 * 1024 * 1024;
/// Cap on entries read out of any one list (bookmarks, plugins,
/// snippets) so a pathological file cannot flood the report UI.
const MAX_LIST_ENTRIES: usize = 2_000;
/// The plugin host's `main.js` cap, mirrored for classification:
/// a bundle over this cannot load even through the shim.
pub(crate) const PLUGIN_MAIN_CAP_BYTES: u64 = 1024 * 1024;

// ---- report -----------------------------------------------------------------

/// How one source item fared in translation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReportStatus {
    /// Same knob exists; the plan carries the value.
    Mapped,
    /// Something carried over, but semantics differ or part was
    /// left behind; the detail says which part.
    Partial,
    /// No MindVault equivalent (yet); nothing was changed.
    NotMapped,
    /// The source could not be read or parsed.
    Error,
}

impl ReportStatus {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Mapped => "Mapped",
            Self::Partial => "Partial",
            Self::NotMapped => "Not imported",
            Self::Error => "Unreadable",
        }
    }
}

/// One line of the migration report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReportEntry {
    pub(crate) status: ReportStatus,
    /// Where it came from: `app.json`, `hotkeys.json`, a plugin id…
    pub(crate) source: String,
    pub(crate) title: String,
    pub(crate) detail: String,
}

impl ReportEntry {
    fn new(
        status: ReportStatus,
        source: &str,
        title: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            status,
            source: source.to_string(),
            title: title.into(),
            detail: detail.into(),
        }
    }
}

// ---- the plan ---------------------------------------------------------------

/// Settings values lifted out of `.obsidian/`, `None` = the source
/// did not set it (MindVault keeps its current value). Field names
/// mirror `settings::SettingsState` / `vault_config` so applying is
/// a field-by-field copy with no second translation table.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SettingsPatch {
    // Editor (global).
    pub(crate) readable_line_length: Option<bool>,
    pub(crate) line_numbers: Option<bool>,
    pub(crate) fold_heading: Option<bool>,
    pub(crate) fold_indent: Option<bool>,
    pub(crate) show_indent_guides: Option<bool>,
    pub(crate) vim_enabled: Option<bool>,
    pub(crate) spellcheck_enabled: Option<bool>,
    pub(crate) indent_use_tabs: Option<bool>,
    pub(crate) indent_tab_width: Option<u8>,
    pub(crate) auto_pair: Option<bool>,
    pub(crate) strict_line_breaks: Option<bool>,
    /// Choice ids from `settings.rs` (`editing`/`reading`, …).
    pub(crate) default_view: Option<String>,
    pub(crate) default_editing_mode: Option<String>,
    pub(crate) inline_title: Option<bool>,
    pub(crate) properties_in_document: Option<String>,
    pub(crate) show_editing_mode_status: Option<bool>,
    // Files & links.
    pub(crate) use_wikilinks: Option<bool>,
    pub(crate) link_path_style: Option<String>,
    pub(crate) auto_update_links: Option<bool>,
    pub(crate) always_focus_new_tabs: Option<bool>,
    pub(crate) confirm_before_delete: Option<bool>,
    pub(crate) new_notes_location: Option<String>,
    pub(crate) new_notes_folder: Option<String>,
    pub(crate) attachments_folder: Option<String>,
    pub(crate) show_unsupported_files: Option<bool>,
    pub(crate) excluded_files: Option<Vec<String>>,
    // Appearance (global).
    pub(crate) show_ribbon: Option<bool>,
    pub(crate) show_tab_title_bar: Option<bool>,
    /// Obsidian's base theme: `obsidian` = dark, `moonstone` = light.
    pub(crate) appearance_dark: Option<bool>,
    pub(crate) accent_color: Option<String>,
    pub(crate) base_font_size: Option<f32>,
    pub(crate) text_font_family: Option<String>,
    pub(crate) mono_font_family: Option<String>,
    // Templates / periodic (per vault).
    pub(crate) templates_folder: Option<String>,
    pub(crate) date_format: Option<String>,
    pub(crate) time_format: Option<String>,
    pub(crate) periodic: Vec<(Period, PeriodConfig)>,
    // Core plugins (global): the full disabled set the source
    // implies, when `core-plugins.json` was present.
    pub(crate) core_disabled: Option<BTreeSet<String>>,
}

impl SettingsPatch {
    /// How many individual settings the patch would change.
    pub(crate) fn count(&self) -> usize {
        [
            self.readable_line_length.is_some(),
            self.line_numbers.is_some(),
            self.fold_heading.is_some(),
            self.fold_indent.is_some(),
            self.show_indent_guides.is_some(),
            self.vim_enabled.is_some(),
            self.spellcheck_enabled.is_some(),
            self.indent_use_tabs.is_some(),
            self.indent_tab_width.is_some(),
            self.auto_pair.is_some(),
            self.strict_line_breaks.is_some(),
            self.default_view.is_some(),
            self.default_editing_mode.is_some(),
            self.inline_title.is_some(),
            self.properties_in_document.is_some(),
            self.show_editing_mode_status.is_some(),
            self.use_wikilinks.is_some(),
            self.link_path_style.is_some(),
            self.auto_update_links.is_some(),
            self.always_focus_new_tabs.is_some(),
            self.confirm_before_delete.is_some(),
            self.new_notes_location.is_some(),
            self.new_notes_folder.is_some(),
            self.attachments_folder.is_some(),
            self.show_unsupported_files.is_some(),
            self.excluded_files.is_some(),
            self.show_ribbon.is_some(),
            self.show_tab_title_bar.is_some(),
            self.appearance_dark.is_some(),
            self.accent_color.is_some(),
            self.base_font_size.is_some(),
            self.text_font_family.is_some(),
            self.mono_font_family.is_some(),
            self.templates_folder.is_some(),
            self.date_format.is_some(),
            self.time_format.is_some(),
            self.core_disabled.is_some(),
        ]
        .iter()
        .filter(|set| **set)
        .count()
            + self.periodic.len()
    }
}

/// One installed community plugin, as inventoried (never copied).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommunityPlugin {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) version: String,
    /// Listed in `community-plugins.json` (enabled in Obsidian).
    pub(crate) enabled_in_obsidian: bool,
    pub(crate) compat: PluginCompat,
}

/// Whether MindVault can do anything with an Obsidian plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PluginCompat {
    /// The feature is built into MindVault; the note names where.
    BuiltIn(&'static str),
    /// Uses only APIs the subset shim implements; copying it into
    /// `.mindvault/plugins/` and enabling it may work. The detail
    /// lists the shim surface it touches.
    ShimCandidate(String),
    /// Needs APIs MindVault does not have; the detail names the
    /// first blockers found.
    Unsupported(String),
}

impl PluginCompat {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::BuiltIn(_) => "Built in",
            Self::ShimCandidate(_) => "Shim candidate",
            Self::Unsupported(_) => "Not compatible",
        }
    }

    pub(crate) fn detail(&self) -> &str {
        match self {
            Self::BuiltIn(note) => note,
            Self::ShimCandidate(detail) | Self::Unsupported(detail) => detail,
        }
    }
}

/// The whole dry-run result: what applying would do, and the
/// report that explains it.
#[derive(Clone, Debug)]
pub(crate) struct ImportPlan {
    /// The `.obsidian` directory that was read.
    pub(crate) config_dir: PathBuf,
    /// Display name for the hotkey profile this import creates
    /// (the vault folder's name when known).
    pub(crate) profile_name: String,
    pub(crate) patch: SettingsPatch,
    /// Translated hotkey overrides (empty when no `hotkeys.json`).
    pub(crate) hotkeys: Overrides,
    /// Bookmarks to merge (deduplicated by the app on apply).
    pub(crate) bookmarks: Vec<BookmarkNode>,
    pub(crate) community_plugins: Vec<CommunityPlugin>,
    pub(crate) report: Vec<ReportEntry>,
}

impl ImportPlan {
    pub(crate) fn count(&self, status: ReportStatus) -> usize {
        self.report
            .iter()
            .filter(|entry| entry.status == status)
            .count()
    }

    /// One-line summary for notices and the report header.
    pub(crate) fn summary(&self) -> String {
        format!(
            "{} settings, {} hotkeys, {} bookmarks · {} mapped, {} partial, {} not imported",
            self.patch.count(),
            self.hotkeys.len(),
            count_bookmarks(&self.bookmarks),
            self.count(ReportStatus::Mapped),
            self.count(ReportStatus::Partial),
            self.count(ReportStatus::NotMapped) + self.count(ReportStatus::Error),
        )
    }

    /// The report as markdown, for saving next to the vault or
    /// pasting into an issue. Same content as the UI list.
    pub(crate) fn report_markdown(&self) -> String {
        let mut out = format!(
            "# Obsidian → MindVault migration report\n\nSource: `{}`\n\n{}\n",
            self.config_dir.display(),
            self.summary()
        );
        for status in [
            ReportStatus::Mapped,
            ReportStatus::Partial,
            ReportStatus::NotMapped,
            ReportStatus::Error,
        ] {
            let entries: Vec<&ReportEntry> = self
                .report
                .iter()
                .filter(|entry| entry.status == status)
                .collect();
            if entries.is_empty() {
                continue;
            }
            out.push_str(&format!("\n## {}\n\n", status.label()));
            for entry in entries {
                out.push_str(&format!(
                    "- **{}** (`{}`) — {}\n",
                    entry.title, entry.source, entry.detail
                ));
            }
        }
        out
    }
}

fn count_bookmarks(nodes: &[BookmarkNode]) -> usize {
    nodes
        .iter()
        .map(|node| {
            if node.target.is_some() {
                1
            } else {
                node.items.len()
            }
        })
        .sum()
}

// ---- locating + reading -----------------------------------------------------

/// Resolve a user-picked path to the `.obsidian` directory: the
/// path itself when it is one, `<path>/.obsidian` for a vault root.
/// `None` when neither holds a config directory.
pub(crate) fn locate_config_dir(picked: &Path) -> Option<PathBuf> {
    if picked
        .file_name()
        .is_some_and(|name| name == OBSIDIAN_DIR_NAME)
        && picked.is_dir()
    {
        return Some(picked.to_path_buf());
    }
    let nested = picked.join(OBSIDIAN_DIR_NAME);
    if nested.is_dir() {
        return Some(nested);
    }
    // A folder that directly contains app.json/hotkeys.json is a
    // renamed config dir; accept it rather than guessing further.
    if picked.is_dir()
        && (picked.join("app.json").is_file() || picked.join("hotkeys.json").is_file())
    {
        return Some(picked.to_path_buf());
    }
    None
}

/// Read and parse one JSON file. `Ok(None)` = absent (normal: most
/// vaults lack most files). Errors become report entries upstream.
fn read_json(dir: &Path, name: &str) -> Result<Option<Json>, String> {
    let path = dir.join(name);
    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(_) => return Ok(None),
    };
    if !meta.is_file() {
        return Ok(None);
    }
    if meta.len() > MAX_CONFIG_BYTES {
        return Err(format!(
            "{name} is {} bytes; the import cap is {MAX_CONFIG_BYTES}",
            meta.len()
        ));
    }
    let text = std::fs::read_to_string(&path).map_err(|error| format!("{name}: {error}"))?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| format!("{name}: {error}"))
}

fn get_bool(json: &Json, key: &str) -> Option<bool> {
    json.get(key).and_then(Json::as_bool)
}

fn get_str<'a>(json: &'a Json, key: &str) -> Option<&'a str> {
    json.get(key).and_then(Json::as_str)
}

fn get_nonempty_str(json: &Json, key: &str) -> Option<String> {
    get_str(json, key)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Build the dry-run plan for the `.obsidian` directory at
/// `config_dir`. Reads only; every failure lands in the report.
pub(crate) fn plan_import(config_dir: &Path) -> ImportPlan {
    let mut plan = ImportPlan {
        config_dir: config_dir.to_path_buf(),
        profile_name: profile_name_for(config_dir),
        patch: SettingsPatch::default(),
        hotkeys: Overrides::new(),
        bookmarks: Vec::new(),
        community_plugins: Vec::new(),
        report: Vec::new(),
    };
    let mut accounted: BTreeSet<String> = BTreeSet::new();

    plan_app_json(config_dir, &mut plan, &mut accounted);
    plan_appearance_json(config_dir, &mut plan, &mut accounted);
    plan_hotkeys_json(config_dir, &mut plan, &mut accounted);
    plan_core_plugins(config_dir, &mut plan, &mut accounted);
    plan_daily_and_templates(config_dir, &mut plan, &mut accounted);
    plan_bookmarks(config_dir, &mut plan, &mut accounted);
    plan_community_plugins(config_dir, &mut plan, &mut accounted);
    plan_workspaces_and_leftovers(config_dir, &mut plan, &accounted);
    plan
}

fn profile_name_for(config_dir: &Path) -> String {
    let vault = if config_dir
        .file_name()
        .is_some_and(|name| name == OBSIDIAN_DIR_NAME)
    {
        config_dir.parent()
    } else {
        Some(config_dir)
    };
    match vault.and_then(Path::file_name) {
        Some(name) => format!("Obsidian ({})", name.to_string_lossy()),
        None => "Obsidian import".to_string(),
    }
}

/// Fetch one config file, recording parse failures in the report.
/// Returns the JSON when present and readable.
fn take_json(
    dir: &Path,
    name: &str,
    plan: &mut ImportPlan,
    accounted: &mut BTreeSet<String>,
) -> Option<Json> {
    accounted.insert(name.to_string());
    match read_json(dir, name) {
        Ok(json) => json,
        Err(error) => {
            plan.report.push(ReportEntry::new(
                ReportStatus::Error,
                name,
                format!("{name} could not be read"),
                error,
            ));
            None
        }
    }
}

// ---- app.json ---------------------------------------------------------------

fn plan_app_json(dir: &Path, plan: &mut ImportPlan, accounted: &mut BTreeSet<String>) {
    let Some(json) = take_json(dir, "app.json", plan, accounted) else {
        return;
    };
    let patch = &mut plan.patch;
    let mut mapped: Vec<&str> = Vec::new();
    let mut set_bool = |slot: &mut Option<bool>, key: &str, label: &'static str| {
        if let Some(value) = get_bool(&json, key) {
            *slot = Some(value);
            mapped.push(label);
        }
    };
    set_bool(
        &mut patch.readable_line_length,
        "readableLineLength",
        "readable line length",
    );
    set_bool(&mut patch.line_numbers, "showLineNumber", "line numbers");
    set_bool(&mut patch.fold_heading, "foldHeading", "fold heading");
    set_bool(&mut patch.fold_indent, "foldIndent", "fold indent");
    set_bool(
        &mut patch.show_indent_guides,
        "showIndentGuide",
        "indent guides",
    );
    set_bool(&mut patch.vim_enabled, "vimMode", "vim mode");
    set_bool(&mut patch.spellcheck_enabled, "spellcheck", "spellcheck");
    set_bool(&mut patch.indent_use_tabs, "useTab", "indent with tabs");
    set_bool(
        &mut patch.strict_line_breaks,
        "strictLineBreaks",
        "strict line breaks",
    );
    set_bool(&mut patch.inline_title, "showInlineTitle", "inline title");
    set_bool(
        &mut patch.show_editing_mode_status,
        "showEditingModeStatus",
        "editing-mode status",
    );
    set_bool(
        &mut patch.auto_update_links,
        "alwaysUpdateLinks",
        "auto-update links",
    );
    set_bool(
        &mut patch.always_focus_new_tabs,
        "focusNewTab",
        "focus new tabs",
    );
    set_bool(
        &mut patch.confirm_before_delete,
        "promptDelete",
        "confirm before delete",
    );
    set_bool(
        &mut patch.show_unsupported_files,
        "showUnsupportedFiles",
        "show unsupported files",
    );

    // Auto-pair is two switches in Obsidian, one in MindVault.
    match (
        get_bool(&json, "autoPairBrackets"),
        get_bool(&json, "autoPairMarkdown"),
    ) {
        (Some(brackets), Some(markdown)) if brackets != markdown => {
            patch.auto_pair = Some(brackets || markdown);
            plan.report.push(ReportEntry::new(
                ReportStatus::Partial,
                "app.json",
                "Auto-pair brackets/markdown",
                "Obsidian splits this into two switches; MindVault has one, \
                 set on because either was on.",
            ));
        }
        (Some(value), _) | (_, Some(value)) => {
            patch.auto_pair = Some(value);
            mapped.push("auto-pair");
        }
        (None, None) => {}
    }

    if let Some(width) = json.get("tabSize").and_then(Json::as_u64) {
        patch.indent_tab_width = Some(u8::try_from(width.clamp(1, 8)).unwrap_or(4));
        mapped.push("tab size");
    }
    match get_str(&json, "defaultViewMode") {
        Some("preview") => {
            patch.default_view = Some("reading".to_string());
            mapped.push("default view (reading)");
        }
        Some("source") => {
            patch.default_view = Some("editing".to_string());
            mapped.push("default view (editing)");
        }
        _ => {}
    }
    // Obsidian's Live Preview is the true live-preview face
    // unless the legacy editor or an explicit livePreview=false
    // says source. Note the id written is `live`, not
    // `live-preview`: in a MindVault state file the latter is the
    // legacy name of the block editor (see `reading.rs`), but an
    // Obsidian `livePreview: true` really means Live Preview.
    match (
        get_bool(&json, "livePreview"),
        get_bool(&json, "legacyEditor"),
    ) {
        (Some(false), _) | (_, Some(true)) => {
            patch.default_editing_mode = Some("source".to_string());
            mapped.push("default editing mode (source)");
        }
        (Some(true), _) => {
            patch.default_editing_mode = Some("live".to_string());
            mapped.push("default editing mode (live preview)");
        }
        (None, _) => {}
    }
    match get_str(&json, "propertiesInDocument") {
        Some(value @ ("visible" | "source" | "hidden")) => {
            patch.properties_in_document = Some(value.to_string());
            mapped.push("properties in document");
        }
        _ => {}
    }
    if let Some(use_markdown) = get_bool(&json, "useMarkdownLinks") {
        patch.use_wikilinks = Some(!use_markdown);
        mapped.push("wikilinks vs markdown links");
    }
    match get_str(&json, "newLinkFormat") {
        Some(value @ ("shortest" | "relative" | "absolute")) => {
            patch.link_path_style = Some(value.to_string());
            mapped.push("link path style");
        }
        _ => {}
    }
    match get_str(&json, "newFileLocation") {
        Some("root") => {
            patch.new_notes_location = Some("vault-root".to_string());
            mapped.push("new-note location");
        }
        Some("current") => {
            patch.new_notes_location = Some("same-folder".to_string());
            mapped.push("new-note location");
        }
        Some("folder") => {
            patch.new_notes_location = Some("specified-folder".to_string());
            patch.new_notes_folder = get_nonempty_str(&json, "newFileFolderPath");
            mapped.push("new-note location + folder");
        }
        _ => {}
    }
    if let Some(folder) = get_nonempty_str(&json, "attachmentFolderPath") {
        // Obsidian spells "same folder as the note" as "./" and the
        // vault root as "/"; MindVault attachments always live in a
        // named folder, so those two are partial, not mapped.
        if folder == "./" || folder == "/" {
            plan.report.push(ReportEntry::new(
                ReportStatus::Partial,
                "app.json",
                "Attachment folder",
                format!(
                    "Obsidian stored attachments in {folder:?} (beside the note / vault root); \
                     MindVault keeps a named attachments folder, so its current folder stays."
                ),
            ));
        } else {
            patch.attachments_folder = Some(folder.trim_start_matches("./").to_string());
            mapped.push("attachments folder");
        }
    }
    if let Some(filters) = json.get("userIgnoreFilters").and_then(Json::as_array) {
        let patterns: Vec<String> = filters
            .iter()
            .filter_map(Json::as_str)
            .map(str::trim)
            .filter(|pattern| !pattern.is_empty())
            .take(MAX_LIST_ENTRIES)
            .map(str::to_string)
            .collect();
        if !patterns.is_empty() {
            patch.excluded_files = Some(patterns);
            mapped.push("excluded files");
        }
    }
    if let Some(trash) = get_str(&json, "trashOption") {
        if trash != "system" {
            plan.report.push(ReportEntry::new(
                ReportStatus::Partial,
                "app.json",
                "Deleted-files destination",
                format!("Obsidian was set to {trash:?}; MindVault always uses the system trash."),
            ));
        } else {
            mapped.push("delete to system trash");
        }
    }

    if !mapped.is_empty() {
        plan.report.push(ReportEntry::new(
            ReportStatus::Mapped,
            "app.json",
            "Editor & files settings",
            format!("Imported: {}.", mapped.join(", ")),
        ));
    }
    // Known keys with no MindVault knob: named, not dropped quietly.
    for (key, why) in [
        (
            "pdfExportSettings",
            "MindVault's PDF export has its own presets; page size/margins do not carry over.",
        ),
        (
            "defaultOpenMode",
            "MindVault opens notes in the current tab group; there is no per-file open mode.",
        ),
        (
            "rightToLeft",
            "RTL text direction is not a MindVault setting yet.",
        ),
        (
            "showFrontmatter",
            "Covered by Properties in document; the legacy key is ignored.",
        ),
    ] {
        if json.get(key).is_some() {
            plan.report.push(ReportEntry::new(
                ReportStatus::NotMapped,
                "app.json",
                key,
                why,
            ));
        }
    }
}

// ---- appearance.json --------------------------------------------------------

fn plan_appearance_json(dir: &Path, plan: &mut ImportPlan, accounted: &mut BTreeSet<String>) {
    let Some(json) = take_json(dir, "appearance.json", plan, accounted) else {
        return;
    };
    let patch = &mut plan.patch;
    let mut mapped: Vec<String> = Vec::new();
    match get_str(&json, "theme") {
        Some("obsidian") => {
            patch.appearance_dark = Some(true);
            mapped.push("dark base theme".to_string());
        }
        Some("moonstone") => {
            patch.appearance_dark = Some(false);
            mapped.push("light base theme".to_string());
        }
        _ => {}
    }
    if let Some(accent) = get_nonempty_str(&json, "accentColor") {
        if is_hex_color(&accent) {
            patch.accent_color = Some(accent);
            mapped.push("accent colour".to_string());
        } else {
            plan.report.push(ReportEntry::new(
                ReportStatus::Partial,
                "appearance.json",
                "Accent colour",
                format!("{accent:?} is not a #rrggbb colour MindVault can take; skipped."),
            ));
        }
    }
    if let Some(size) = json.get("baseFontSize").and_then(Json::as_f64) {
        if (8.0..=32.0).contains(&size) {
            patch.base_font_size = Some(size as f32);
            mapped.push(format!("base font size {size:.0}"));
        }
    }
    if let Some(font) = get_nonempty_str(&json, "textFontFamily") {
        patch.text_font_family = Some(first_font(&font));
        mapped.push("text font".to_string());
    }
    if let Some(font) = get_nonempty_str(&json, "monospaceFontFamily") {
        patch.mono_font_family = Some(first_font(&font));
        mapped.push("monospace font".to_string());
    }
    if let Some(ribbon) = get_bool(&json, "showRibbon") {
        patch.show_ribbon = Some(ribbon);
        mapped.push("ribbon visibility".to_string());
    }
    if let Some(header) = get_bool(&json, "showViewHeader") {
        patch.show_tab_title_bar = Some(header);
        mapped.push("tab title bar visibility".to_string());
    }
    if !mapped.is_empty() {
        plan.report.push(ReportEntry::new(
            ReportStatus::Mapped,
            "appearance.json",
            "Appearance",
            format!("Imported: {}.", mapped.join(", ")),
        ));
    }
    if let Some(font) = get_nonempty_str(&json, "interfaceFontFamily") {
        plan.report.push(ReportEntry::new(
            ReportStatus::NotMapped,
            "appearance.json",
            "Interface font",
            format!(
                "Obsidian used {font:?} for its chrome; MindVault's interface font is fixed \
                 (editor/reading/monospace fonts do import)."
            ),
        ));
    }
    if let Some(theme) = get_nonempty_str(&json, "cssTheme") {
        plan.report.push(ReportEntry::new(
            ReportStatus::NotMapped,
            "appearance.json",
            format!("Community theme “{theme}”"),
            "Obsidian themes are CSS for its DOM; MindVault is native GPUI and cannot run them. \
             The accent colour and light/dark choice above do carry over, and Settings → \
             Appearance has a custom-theme editor.",
        ));
    }
    if let Some(snippets) = json.get("enabledCssSnippets").and_then(Json::as_array) {
        let names: Vec<&str> = snippets.iter().filter_map(Json::as_str).collect();
        if !names.is_empty() {
            plan.report.push(ReportEntry::new(
                ReportStatus::NotMapped,
                "appearance.json",
                format!("{} CSS snippet(s)", names.len()),
                format!(
                    "Enabled in Obsidian: {}. CSS snippets style Obsidian's DOM; MindVault has \
                     no CSS layer to apply them to.",
                    names.join(", ")
                ),
            ));
        }
    }
    for (key, why) in [
        (
            "nativeMenus",
            "MindVault always draws its own menus; there is no native-menu switch.",
        ),
        (
            "translucentWindow",
            "MindVault's glass themes cover translucency their own way (Settings → Appearance).",
        ),
        (
            "showInlineTitle",
            "Read from app.json when present; the appearance copy is ignored.",
        ),
    ] {
        if json.get(key).is_some() {
            plan.report.push(ReportEntry::new(
                ReportStatus::NotMapped,
                "appearance.json",
                key,
                why,
            ));
        }
    }
}

fn is_hex_color(text: &str) -> bool {
    let hex = text.strip_prefix('#').unwrap_or(text);
    (hex.len() == 6 || hex.len() == 3) && hex.chars().all(|ch| ch.is_ascii_hexdigit())
}

/// Obsidian stores a CSS font stack; MindVault takes one family.
fn first_font(stack: &str) -> String {
    stack
        .split(',')
        .next()
        .unwrap_or(stack)
        .trim()
        .trim_matches(|ch| ch == '"' || ch == '\'')
        .to_string()
}

// ---- hotkeys.json -----------------------------------------------------------

/// Obsidian command id → MindVault command id. Only pairs whose
/// behaviour genuinely matches are listed; an unlisted Obsidian
/// command is reported, never guessed onto a look-alike. Plugin
/// commands (`<plugin>:<command>`) map only where the feature is
/// built in under a MindVault id.
pub(crate) const COMMAND_MAP: &[(&str, &str)] = &[
    ("command-palette:open", "open-command-palette"),
    ("file-explorer:new-file", "new-note"),
    ("file-explorer:new-file-in-new-tab", "new-note-new-tab"),
    ("file-explorer:new-folder", "new-folder"),
    ("daily-notes", "daily-note"),
    ("editor:save-file", "save-note"),
    ("workspace:close", "close-tab"),
    ("workspace:close-others", "close-other-tabs"),
    ("workspace:close-tab-group", "close-tab-group"),
    ("workspace:next-tab", "next-tab"),
    ("workspace:previous-tab", "previous-tab"),
    ("workspace:goto-tab-1", "go-to-tab-1"),
    ("workspace:goto-tab-2", "go-to-tab-2"),
    ("workspace:goto-tab-3", "go-to-tab-3"),
    ("workspace:goto-tab-4", "go-to-tab-4"),
    ("workspace:goto-tab-5", "go-to-tab-5"),
    ("workspace:goto-tab-6", "go-to-tab-6"),
    ("workspace:goto-tab-7", "go-to-tab-7"),
    ("workspace:goto-tab-8", "go-to-tab-8"),
    ("workspace:goto-last-tab", "go-to-last-tab"),
    ("workspace:split-vertical", "split-right"),
    ("workspace:split-horizontal", "split-down"),
    ("workspace:toggle-pin", "toggle-pin-tab"),
    ("workspace:toggle-stacked-tabs", "toggle-stacked-tabs"),
    ("workspace:undo-close-pane", "reopen-closed-tab"),
    ("workspace:new-tab", "new-tab"),
    ("workspace:toggle-left-sidebar", "toggle-left-sidebar"),
    ("workspace:toggle-right-sidebar", "toggle-right-sidebar"),
    ("app:toggle-left-sidebar", "toggle-left-sidebar"),
    ("app:toggle-right-sidebar", "toggle-right-sidebar"),
    ("app:open-settings", "open-settings"),
    ("app:open-vault", "open-vault"),
    ("app:go-back", "go-back"),
    ("app:go-forward", "go-forward"),
    ("app:zoom-in", "zoom-in"),
    ("app:zoom-out", "zoom-out"),
    ("app:zoom-reset", "zoom-reset"),
    ("switcher:open", "quick-switcher"),
    ("global-search:open", "show-search"),
    ("graph:open", "graph-global"),
    ("graph:open-local", "graph-local"),
    ("backlink:open", "show-backlinks"),
    (
        "backlink:toggle-backlinks-in-document",
        "toggle-backlinks-in-document",
    ),
    ("outline:open", "show-outline"),
    ("tag-pane:open", "show-tags"),
    ("properties:open", "show-properties"),
    ("bookmarks:open", "show-bookmarks"),
    ("bookmarks:bookmark-current-view", "toggle-bookmark"),
    ("file-explorer:open", "show-files"),
    ("canvas:new-file", "new-canvas"),
    ("templates:insert-template", "insert-template"),
    ("random-note", "random-note"),
    ("slides:start", "start-presentation"),
    ("audio-recorder:start", "record-audio"),
    ("file-recovery:open", "file-recovery"),
    ("markdown-importer:open", "import-notes"),
    ("word-count", "show-word-count"),
    ("editor:toggle-bold", "toggle-bold"),
    ("editor:toggle-italics", "toggle-italic"),
    ("editor:toggle-strikethrough", "toggle-strikethrough"),
    ("editor:toggle-highlight", "toggle-highlight"),
    ("editor:toggle-code", "toggle-inline-code"),
    ("editor:toggle-blockquote", "toggle-blockquote"),
    ("editor:toggle-bullet-list", "toggle-bullet-list"),
    ("editor:toggle-numbered-list", "toggle-numbered-list"),
    ("editor:toggle-checklist-status", "toggle-checkbox"),
    ("editor:toggle-comments", "toggle-comment"),
    ("editor:insert-link", "insert-link"),
    ("editor:insert-wikilink", "insert-wikilink"),
    ("editor:insert-embed", "insert-embed"),
    ("editor:insert-mathblock", "insert-math-block"),
    ("editor:delete-paragraph", "delete-line"),
    ("editor:toggle-source", "toggle-source-mode"),
    ("editor:toggle-live-preview", "live-preview"),
    ("markdown:toggle-preview", "toggle-reading-view"),
    ("editor:fold-all", "fold-all"),
    ("editor:unfold-all", "unfold-all"),
    ("editor:toggle-fold", "toggle-fold"),
    ("editor:find", "find-in-note"),
    ("editor:replace", "replace-in-note"),
    ("editor:find-next", "find-next"),
    ("editor:find-previous", "find-previous"),
    ("editor:paste-as-plain-text", "paste-as-plain-text"),
    ("editor:add-metadata-property", "add-property"),
    ("editor:insert-footnote", "insert-footnote"),
    ("editor:set-heading-1", "heading-1"),
    ("editor:set-heading-2", "heading-2"),
    ("editor:set-heading-3", "heading-3"),
    // Built-in equivalents of popular community plugins.
    ("calendar:show-calendar-view", "show-calendar"),
    ("periodic-notes:open-daily-note", "daily-note"),
    ("periodic-notes:open-weekly-note", "weekly-note"),
    ("periodic-notes:open-monthly-note", "monthly-note"),
    ("periodic-notes:open-quarterly-note", "quarterly-note"),
    ("periodic-notes:open-yearly-note", "yearly-note"),
    ("templater-obsidian:insert-templater", "insert-template"),
    ("obsidian-kanban:new-board", "new-kanban-board"),
    ("obsidian-excalidraw-plugin:new-drawing", "new-drawing"),
    ("obsidian-linter:lint-file", "lint-current-file"),
    ("obsidian-linter:lint-all-files", "lint-vault"),
    ("obsidian-git:open-git-view", "show-git-panel"),
    ("obsidian-git:commit", "git-commit"),
    ("obsidian-git:pull", "git-pull"),
    ("obsidian-git:push", "git-push"),
    ("terminal:open-terminal", "toggle-terminal"),
];

pub(crate) fn map_command(obsidian_id: &str) -> Option<&'static str> {
    COMMAND_MAP
        .iter()
        .find(|(from, _)| *from == obsidian_id)
        .map(|(_, to)| *to)
}

/// Reverse lookup for exporting a profile back to Obsidian's
/// format: the first Obsidian id that maps to this MindVault id.
pub(crate) fn unmap_command(mindvault_id: &str) -> Option<&'static str> {
    COMMAND_MAP
        .iter()
        .find(|(_, to)| *to == mindvault_id)
        .map(|(from, _)| *from)
}

/// One Obsidian hotkey object (`{modifiers: ["Mod","Shift"], key:
/// "P"}`) as a MindVault chord. `Mod` is Obsidian's platform
/// accelerator — exactly MindVault's `primary`.
pub(crate) fn obsidian_chord(hotkey: &Json) -> Option<Chord> {
    let key = hotkey.get("key")?.as_str()?;
    let mut parts: Vec<String> = Vec::new();
    if let Some(modifiers) = hotkey.get("modifiers").and_then(Json::as_array) {
        for modifier in modifiers.iter().filter_map(Json::as_str) {
            parts.push(
                match modifier {
                    "Mod" => "primary",
                    "Ctrl" => "ctrl",
                    "Meta" => "cmd",
                    "Alt" => "alt",
                    "Shift" => "shift",
                    _ => return None,
                }
                .to_string(),
            );
        }
    }
    parts.push(normalize_obsidian_key(key)?);
    Chord::parse(&parts.join("-"))
}

fn normalize_obsidian_key(key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let normalized = match key {
        " " => "space".to_string(),
        "ArrowUp" => "up".to_string(),
        "ArrowDown" => "down".to_string(),
        "ArrowLeft" => "left".to_string(),
        "ArrowRight" => "right".to_string(),
        "Escape" => "escape".to_string(),
        "Enter" => "enter".to_string(),
        "Tab" => "tab".to_string(),
        "Backspace" => "backspace".to_string(),
        "Delete" => "delete".to_string(),
        "Home" => "home".to_string(),
        "End" => "end".to_string(),
        "PageUp" => "pageup".to_string(),
        "PageDown" => "pagedown".to_string(),
        other => other.to_ascii_lowercase(),
    };
    if normalized.contains(char::is_whitespace) {
        None
    } else {
        Some(normalized)
    }
}

fn plan_hotkeys_json(dir: &Path, plan: &mut ImportPlan, accounted: &mut BTreeSet<String>) {
    let Some(json) = take_json(dir, "hotkeys.json", plan, accounted) else {
        return;
    };
    let Some(entries) = json.as_object() else {
        plan.report.push(ReportEntry::new(
            ReportStatus::Error,
            "hotkeys.json",
            "hotkeys.json is not an object",
            "Expected a map of command id to hotkey list; nothing imported from it.",
        ));
        return;
    };
    let mut mapped = 0usize;
    let mut unmapped: Vec<String> = Vec::new();
    let mut partial: Vec<String> = Vec::new();
    // Chord → first MindVault command that claimed it, so two
    // Obsidian commands landing on one chord are reported instead
    // of silently shadowing.
    let mut claimed: BTreeMap<String, String> = BTreeMap::new();
    for (obsidian_id, value) in entries.iter().take(MAX_LIST_ENTRIES) {
        let Some(mindvault_id) = map_command(obsidian_id) else {
            unmapped.push(obsidian_id.clone());
            continue;
        };
        let Some(list) = value.as_array() else {
            partial.push(format!("{obsidian_id} (not a hotkey list)"));
            continue;
        };
        if list.is_empty() {
            // An empty list is Obsidian's "explicitly unbound".
            plan.hotkeys.insert(mindvault_id.to_string(), String::new());
            mapped += 1;
            continue;
        }
        let mut chords = list.iter().filter_map(obsidian_chord);
        let Some(chord) = chords.next() else {
            partial.push(format!("{obsidian_id} (unreadable chord)"));
            continue;
        };
        if chords.next().is_some() {
            partial.push(format!(
                "{obsidian_id} ({} chords; MindVault binds one, kept {})",
                list.len(),
                chord.display()
            ));
        }
        if !chord.is_bindable() {
            partial.push(format!(
                "{obsidian_id} ({} has no Ctrl/Cmd/Alt; binding it would block typing)",
                chord.display()
            ));
            continue;
        }
        if let Some(first) = claimed.get(&chord.canonical()) {
            if first != mindvault_id {
                partial.push(format!(
                    "{obsidian_id} ({} already claimed by {first} in this import)",
                    chord.display()
                ));
                continue;
            }
        }
        claimed.insert(chord.canonical(), mindvault_id.to_string());
        plan.hotkeys
            .insert(mindvault_id.to_string(), chord.canonical());
        mapped += 1;
    }
    if mapped > 0 {
        plan.report.push(ReportEntry::new(
            ReportStatus::Mapped,
            "hotkeys.json",
            format!("{mapped} hotkey(s)"),
            format!(
                "Imported as the “{}” profile; your current bindings are saved as a profile \
                 first, so switching back is one click.",
                plan.profile_name
            ),
        ));
    }
    if !partial.is_empty() {
        plan.report.push(ReportEntry::new(
            ReportStatus::Partial,
            "hotkeys.json",
            format!("{} hotkey(s) adjusted", partial.len()),
            partial.join("; "),
        ));
    }
    if !unmapped.is_empty() {
        plan.report.push(ReportEntry::new(
            ReportStatus::NotMapped,
            "hotkeys.json",
            format!("{} hotkey(s) for unknown commands", unmapped.len()),
            format!("No MindVault command matches: {}.", unmapped.join(", ")),
        ));
    }
}

// ---- core-plugins.json ------------------------------------------------------

/// Obsidian core plugin id → MindVault core module id (see
/// `settings::CORE_PLUGINS`), or why there is no toggle to move.
const CORE_PLUGIN_MAP: &[(&str, Option<&str>)] = &[
    ("graph", Some("graph")),
    ("canvas", Some("canvas")),
    ("daily-notes", Some("daily-notes")),
    ("templates", Some("templates")),
    ("bookmarks", Some("bookmarks")),
    ("global-search", Some("search")),
    ("backlink", Some("backlinks")),
    ("outgoing-link", Some("backlinks")),
    ("outline", Some("outline")),
    ("properties", Some("properties")),
    ("tag-pane", Some("tags")),
    ("page-preview", Some("page-preview")),
    ("switcher", Some("quick-switcher")),
    ("command-palette", Some("command-palette")),
    ("random-note", Some("random-note")),
    ("bases", Some("bases")),
    ("slides", Some("slides")),
    ("audio-recorder", Some("audio-recorder")),
    ("file-recovery", Some("file-recovery")),
    ("webviewer", Some("web-viewer")),
    ("word-count", None),
    ("editor-status", None),
    ("file-explorer", None),
    ("note-composer", None),
    ("slash-command", None),
    ("zk-prefixer", None),
    ("markdown-importer", None),
    ("workspaces", None),
    ("publish", None),
    ("sync", None),
];

fn plan_core_plugins(dir: &Path, plan: &mut ImportPlan, accounted: &mut BTreeSet<String>) {
    let Some(json) = take_json(dir, "core-plugins.json", plan, accounted) else {
        return;
    };
    // Two shapes in the wild: a list of enabled ids (older
    // Obsidian) and an id→bool object (current).
    let enabled: BTreeMap<String, bool> = match &json {
        Json::Array(list) => list
            .iter()
            .filter_map(Json::as_str)
            .map(|id| (id.to_string(), true))
            .collect(),
        Json::Object(map) => map
            .iter()
            .filter_map(|(id, value)| value.as_bool().map(|on| (id.clone(), on)))
            .collect(),
        Json::Null | Json::Bool(_) | Json::Number(_) | Json::String(_) => {
            plan.report.push(ReportEntry::new(
                ReportStatus::Error,
                "core-plugins.json",
                "core-plugins.json has an unknown shape",
                "Expected a list of enabled ids or an id→bool object.",
            ));
            return;
        }
    };
    let list_form = json.is_array();
    let mut disabled: BTreeSet<String> = BTreeSet::new();
    let mut mapped: Vec<String> = Vec::new();
    let mut unmapped: Vec<String> = Vec::new();
    for (obsidian_id, mindvault_id) in CORE_PLUGIN_MAP {
        // In list form, absence means disabled. In object form,
        // absence means "never toggled" — Obsidian's default,
        // which is enabled for most and off for a few; treating
        // absence as enabled matches the common case and is
        // reported as such below.
        let on = match enabled.get(*obsidian_id) {
            Some(on) => *on,
            None => !list_form,
        };
        match mindvault_id {
            Some(module) => {
                if !on {
                    disabled.insert(module.to_string());
                }
                mapped.push(format!("{obsidian_id} {}", if on { "on" } else { "off" }));
            }
            None => {
                if enabled.contains_key(*obsidian_id) {
                    unmapped.push(format!("{obsidian_id} ({})", if on { "on" } else { "off" }));
                }
            }
        }
    }
    for id in enabled.keys() {
        if !CORE_PLUGIN_MAP.iter().any(|(known, _)| known == id) {
            unmapped.push(id.clone());
        }
    }
    plan.patch.core_disabled = Some(disabled);
    plan.report.push(ReportEntry::new(
        ReportStatus::Mapped,
        "core-plugins.json",
        "Core plugin toggles",
        format!("Imported: {}.", mapped.join(", ")),
    ));
    if !unmapped.is_empty() {
        plan.report.push(ReportEntry::new(
            ReportStatus::NotMapped,
            "core-plugins.json",
            "Core plugins without a MindVault toggle",
            format!(
                "{} — these are always-on surfaces in MindVault (or, for Publish/Sync, \
                 services MindVault does not have), so there is no switch to move.",
                unmapped.join(", ")
            ),
        ));
    }
}

// ---- daily-notes / templates / periodic-notes / templater -------------------

fn period_config_from(json: &Json) -> PeriodConfig {
    PeriodConfig {
        enabled: get_bool(json, "enabled").unwrap_or(true),
        folder: get_nonempty_str(json, "folder").unwrap_or_default(),
        format: get_nonempty_str(json, "format").unwrap_or_default(),
        template: get_nonempty_str(json, "template").unwrap_or_default(),
    }
}

fn plan_daily_and_templates(dir: &Path, plan: &mut ImportPlan, accounted: &mut BTreeSet<String>) {
    if let Some(json) = take_json(dir, "daily-notes.json", plan, accounted) {
        let config = period_config_from(&json);
        plan.report.push(ReportEntry::new(
            ReportStatus::Mapped,
            "daily-notes.json",
            "Daily notes",
            format!(
                "Folder {:?}, format {:?}, template {:?}.",
                config.folder, config.format, config.template
            ),
        ));
        if get_bool(&json, "autorun") == Some(true) {
            plan.report.push(ReportEntry::new(
                ReportStatus::Partial,
                "daily-notes.json",
                "Open daily note on startup",
                "MindVault does not auto-open the daily note; the setting has no equivalent.",
            ));
        }
        plan.patch.periodic.push((Period::Daily, config));
    }
    if let Some(json) = take_json(dir, "templates.json", plan, accounted) {
        let mut mapped: Vec<&str> = Vec::new();
        if let Some(folder) = get_nonempty_str(&json, "folder") {
            plan.patch.templates_folder = Some(folder);
            mapped.push("templates folder");
        }
        if let Some(format) = get_nonempty_str(&json, "dateFormat") {
            plan.patch.date_format = Some(format);
            mapped.push("date format");
        }
        if let Some(format) = get_nonempty_str(&json, "timeFormat") {
            plan.patch.time_format = Some(format);
            mapped.push("time format");
        }
        if !mapped.is_empty() {
            plan.report.push(ReportEntry::new(
                ReportStatus::Mapped,
                "templates.json",
                "Templates",
                format!("Imported: {}.", mapped.join(", ")),
            ));
        }
    }
    // Periodic Notes (community) keeps its config in its data.json;
    // MindVault's periodic notes are built in, so this maps too.
    let periodic_data = dir.join("plugins/periodic-notes/data.json");
    if periodic_data.is_file() {
        accounted.insert("plugins/periodic-notes/data.json".to_string());
        match read_json(&dir.join("plugins/periodic-notes"), "data.json") {
            Ok(Some(json)) => {
                let mut periods: Vec<&str> = Vec::new();
                for (key, period) in [
                    ("daily", Period::Daily),
                    ("weekly", Period::Weekly),
                    ("monthly", Period::Monthly),
                    ("quarterly", Period::Quarterly),
                    ("yearly", Period::Yearly),
                ] {
                    if let Some(section) = json.get(key) {
                        plan.patch
                            .periodic
                            .push((period, period_config_from(section)));
                        periods.push(key);
                    }
                }
                if !periods.is_empty() {
                    plan.report.push(ReportEntry::new(
                        ReportStatus::Mapped,
                        "plugins/periodic-notes/data.json",
                        "Periodic notes",
                        format!(
                            "Imported {} configuration into MindVault's built-in periodic notes.",
                            periods.join(", ")
                        ),
                    ));
                }
            }
            Ok(None) => {}
            Err(error) => plan.report.push(ReportEntry::new(
                ReportStatus::Error,
                "plugins/periodic-notes/data.json",
                "Periodic Notes config unreadable",
                error,
            )),
        }
    }
    // Templater's folder, when the core Templates folder did not
    // already provide one.
    let templater_data = dir.join("plugins/templater-obsidian/data.json");
    if templater_data.is_file() && plan.patch.templates_folder.is_none() {
        if let Ok(Some(json)) = read_json(&dir.join("plugins/templater-obsidian"), "data.json") {
            if let Some(folder) = get_nonempty_str(&json, "templates_folder") {
                plan.patch.templates_folder = Some(folder);
                plan.report.push(ReportEntry::new(
                    ReportStatus::Mapped,
                    "plugins/templater-obsidian/data.json",
                    "Templater templates folder",
                    "MindVault's dynamic templates read the same folder; <% tp.* %> blocks \
                     in existing templates keep working.",
                ));
            }
        }
    }
}

// ---- bookmarks.json ---------------------------------------------------------

fn plan_bookmarks(dir: &Path, plan: &mut ImportPlan, accounted: &mut BTreeSet<String>) {
    let Some(json) = take_json(dir, "bookmarks.json", plan, accounted) else {
        return;
    };
    let Some(items) = json.get("items").and_then(Json::as_array) else {
        return;
    };
    let mut counter = 0usize;
    let mut skipped = 0usize;
    let mut nodes: Vec<BookmarkNode> = Vec::new();
    for item in items.iter().take(MAX_LIST_ENTRIES) {
        match bookmark_node(item, &mut counter, 0) {
            Some(node) => nodes.push(node),
            None => skipped += 1,
        }
    }
    let count = count_bookmarks(&nodes);
    if count > 0 {
        plan.report.push(ReportEntry::new(
            ReportStatus::Mapped,
            "bookmarks.json",
            format!("{count} bookmark(s)"),
            "Merged into this vault's bookmarks; ones already present are not duplicated.",
        ));
    }
    if skipped > 0 {
        plan.report.push(ReportEntry::new(
            ReportStatus::Partial,
            "bookmarks.json",
            format!("{skipped} bookmark(s) skipped"),
            "Unknown bookmark types or entries without a path/query do not import.",
        ));
    }
    plan.bookmarks = nodes;
}

fn bookmark_target(item: &Json) -> Option<BookmarkTarget> {
    let kind = get_str(item, "type")?;
    let path = get_nonempty_str(item, "path");
    let subpath = get_nonempty_str(item, "subpath").unwrap_or_default();
    match kind {
        "file" => path.map(|path| BookmarkTarget::File { path }),
        "folder" => path.map(|path| BookmarkTarget::Folder { path }),
        "search" => get_nonempty_str(item, "query").map(|query| BookmarkTarget::Search { query }),
        "url" => get_nonempty_str(item, "url").map(|url| BookmarkTarget::Url { url }),
        "heading" => {
            let heading = subpath.trim_start_matches('#').to_string();
            match (path, heading.is_empty()) {
                (Some(path), false) => Some(BookmarkTarget::Heading { path, heading }),
                _ => None,
            }
        }
        "block" => {
            let block_id = subpath
                .trim_start_matches('#')
                .trim_start_matches('^')
                .to_string();
            match (path, block_id.is_empty()) {
                (Some(path), false) => Some(BookmarkTarget::Block { path, block_id }),
                _ => None,
            }
        }
        _ => None,
    }
}

fn bookmark_node(item: &Json, counter: &mut usize, depth: usize) -> Option<BookmarkNode> {
    *counter += 1;
    let id = format!("obsidian-import-{counter}");
    let title = get_nonempty_str(item, "title");
    if get_str(item, "type") == Some("group") {
        // MindVault groups do not nest (Obsidian's model too);
        // a nested group flattens into its parent.
        let mut items: Vec<Bookmark> = Vec::new();
        if let Some(children) = item.get("items").and_then(Json::as_array) {
            for child in children.iter().take(MAX_LIST_ENTRIES) {
                if get_str(child, "type") == Some("group") && depth < 4 {
                    if let Some(node) = bookmark_node(child, counter, depth + 1) {
                        items.extend(node.items);
                    }
                } else if let Some(target) = bookmark_target(child) {
                    *counter += 1;
                    items.push(Bookmark {
                        id: format!("obsidian-import-{counter}"),
                        title: get_nonempty_str(child, "title"),
                        target,
                    });
                }
            }
        }
        if items.is_empty() {
            return None;
        }
        return Some(BookmarkNode {
            id,
            title,
            collapsed: false,
            target: None,
            items,
        });
    }
    bookmark_target(item).map(|target| BookmarkNode {
        id,
        title,
        collapsed: false,
        target: Some(target),
        items: Vec::new(),
    })
}

// ---- community plugins ------------------------------------------------------

/// Popular Obsidian plugins whose feature MindVault ships built
/// in. The note says where the feature lives; plugin settings do
/// not import (each entry is honest about that where it matters).
const BUILT_IN_EQUIVALENTS: &[(&str, &str)] = &[
    (
        "dataview",
        "Dataview queries are built in (```dataview fences). DataviewJS is refused by design: \
         note-embedded JavaScript never runs.",
    ),
    (
        "templater-obsidian",
        "Dynamic templates (<% tp.* %>) are built in; the templates folder imports above.",
    ),
    (
        "calendar",
        "The calendar pane over daily notes is built in.",
    ),
    (
        "periodic-notes",
        "Daily/weekly/monthly/quarterly/yearly notes are built in; their config imports above.",
    ),
    (
        "obsidian-kanban",
        "Markdown-backed kanban boards are built in; existing board notes open as boards.",
    ),
    (
        "obsidian-tasks-plugin",
        "Task creation and ```tasks queries are built in.",
    ),
    (
        "obsidian-excalidraw-plugin",
        "Drawings are built in and read/write .excalidraw.md; existing drawings open as-is.",
    ),
    (
        "obsidian-linter",
        "The linter is built in (Settings → Linter); its rule choices do not import.",
    ),
    (
        "commander",
        "Pinned commands and macros are built in (Settings → Hotkeys → Commander); \
         existing pins do not import.",
    ),
    (
        "obsidian-icon-folder",
        "Per-file/folder icons are built in (Iconize); existing assignments do not import.",
    ),
    (
        "obsidian-git",
        "Git status, history, commit/pull/push and auto-commit are built in.",
    ),
    (
        "table-editor-obsidian",
        "Table editing lives in the editor's formatting toolbar; Advanced Tables' \
         spreadsheet formulas do not carry over.",
    ),
    (
        "quickadd",
        "Quick capture is built in; QuickAdd choices/macros do not import.",
    ),
    (
        "recent-files-obsidian",
        "Recent files lead the quick switcher's empty-query list, built in.",
    ),
    (
        "obsidian-outliner",
        "List folding, indent guides and list hotkeys are built in.",
    ),
    (
        "obsidian-advanced-uri",
        "Not yet: the mindvault:// URI scheme is Wave 12 work in progress, and Obsidian's \
         URI parameters will not match it one-to-one.",
    ),
];

fn plan_community_plugins(dir: &Path, plan: &mut ImportPlan, accounted: &mut BTreeSet<String>) {
    accounted.insert("community-plugins.json".to_string());
    let enabled: BTreeSet<String> = match read_json(dir, "community-plugins.json") {
        Ok(Some(Json::Array(list))) => list
            .iter()
            .filter_map(Json::as_str)
            .map(str::to_string)
            .collect(),
        Ok(_) => BTreeSet::new(),
        Err(error) => {
            plan.report.push(ReportEntry::new(
                ReportStatus::Error,
                "community-plugins.json",
                "community-plugins.json could not be read",
                error,
            ));
            BTreeSet::new()
        }
    };
    let plugins_dir = dir.join("plugins");
    let mut ids: BTreeSet<String> = enabled.clone();
    if let Ok(entries) = std::fs::read_dir(&plugins_dir) {
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                ids.insert(entry.file_name().to_string_lossy().to_string());
            }
        }
    }
    for id in ids.iter().take(MAX_LIST_ENTRIES) {
        let plugin_dir = plugins_dir.join(id);
        let (name, version) = match read_json(&plugin_dir, "manifest.json") {
            Ok(Some(manifest)) => (
                get_nonempty_str(&manifest, "name").unwrap_or_else(|| id.clone()),
                get_nonempty_str(&manifest, "version").unwrap_or_default(),
            ),
            _ => (id.clone(), String::new()),
        };
        let compat = classify_plugin(id, &plugin_dir);
        plan.report.push(ReportEntry::new(
            match compat {
                PluginCompat::BuiltIn(_) => ReportStatus::Mapped,
                PluginCompat::ShimCandidate(_) => ReportStatus::Partial,
                PluginCompat::Unsupported(_) => ReportStatus::NotMapped,
            },
            "plugins/",
            format!("{name} ({id})"),
            format!(
                "[{}] {}{}",
                compat.label(),
                if enabled.contains(id) {
                    "Enabled in Obsidian. "
                } else {
                    "Installed but disabled in Obsidian. "
                },
                compat.detail()
            ),
        ));
        plan.community_plugins.push(CommunityPlugin {
            id: id.clone(),
            name,
            version,
            enabled_in_obsidian: enabled.contains(id),
            compat,
        });
    }
}

/// Decide what MindVault could do with one Obsidian plugin folder:
/// built-in equivalent first, then a static scan of `main.js` for
/// the shim's surface vs known blockers. Static and conservative —
/// "shim candidate" means *may* load, and the report says so.
pub(crate) fn classify_plugin(id: &str, plugin_dir: &Path) -> PluginCompat {
    if let Some((_, note)) = BUILT_IN_EQUIVALENTS.iter().find(|(known, _)| *known == id) {
        return PluginCompat::BuiltIn(note);
    }
    let main = plugin_dir.join("main.js");
    let Ok(meta) = std::fs::metadata(&main) else {
        return PluginCompat::Unsupported(
            "No main.js in the plugin folder; there is nothing to run or shim.".to_string(),
        );
    };
    if meta.len() > PLUGIN_MAIN_CAP_BYTES {
        return PluginCompat::Unsupported(format!(
            "main.js is {} KiB; MindVault's plugin host caps a bundle at {} KiB, so it \
             cannot load even through the compatibility shim.",
            meta.len() / 1024,
            PLUGIN_MAIN_CAP_BYTES / 1024
        ));
    }
    let Ok(code) = std::fs::read_to_string(&main) else {
        return PluginCompat::Unsupported("main.js could not be read as text.".to_string());
    };
    classify_plugin_code(&code)
}

/// The static half of classification, split out for tests.
pub(crate) fn classify_plugin_code(code: &str) -> PluginCompat {
    if !code.contains("require(\"obsidian\")") && !code.contains("require('obsidian')") {
        return PluginCompat::Unsupported(
            "main.js does not require(\"obsidian\"); it is not an Obsidian-shaped bundle \
             the shim can host."
                .to_string(),
        );
    }
    // APIs with no MindVault counterpart. Presence of any one is a
    // blocker the shim cannot paper over (DOM, Electron, Node,
    // editor extensions, custom views, network).
    let blockers: &[(&str, &str)] = &[
        ("registerView", "custom views (registerView)"),
        (
            "registerEditorExtension",
            "CodeMirror editor extensions (registerEditorExtension)",
        ),
        (
            "registerExtensions",
            "custom file extensions (registerExtensions)",
        ),
        ("document.", "direct DOM access (document.*)"),
        ("window.", "direct DOM access (window.*)"),
        ("require(\"electron\")", "Electron APIs"),
        ("require(\"fs\")", "Node filesystem access"),
        ("require(\"path\")", "Node path module"),
        ("require(\"child_process\")", "spawning processes"),
        ("requestUrl", "network requests (requestUrl)"),
        ("fetch(", "network requests (fetch)"),
        ("addStatusBarItem", "status-bar items (addStatusBarItem)"),
        ("registerHoverLinkSource", "hover-link sources"),
        (
            "registerObsidianProtocolHandler",
            "obsidian:// protocol handlers",
        ),
    ];
    let found: Vec<&str> = blockers
        .iter()
        .filter(|(token, _)| code.contains(token))
        .map(|(_, label)| *label)
        .collect();
    if !found.is_empty() {
        return PluginCompat::Unsupported(format!(
            "Needs {}, which MindVault's sandboxed plugin host does not provide \
             (see context/obsidian-compat.md).",
            found.join(", ")
        ));
    }
    let shimmed: &[(&str, &str)] = &[
        ("addCommand", "commands"),
        ("addRibbonIcon", "ribbon icon"),
        ("registerMarkdownPostProcessor", "markdown post-processor"),
        ("registerMarkdownCodeBlockProcessor", "code-block processor"),
        ("loadData", "saved data (loadData/saveData)"),
        ("Notice", "notices"),
        (
            "addSettingTab",
            "settings tab (rendered as host settings where possible)",
        ),
    ];
    let used: Vec<&str> = shimmed
        .iter()
        .filter(|(token, _)| code.contains(token))
        .map(|(_, label)| *label)
        .collect();
    PluginCompat::ShimCandidate(format!(
        "Uses only shimmed APIs{}. Copying the folder into .mindvault/plugins/ and enabling \
         it there may work — the import never does this for you, and it starts disabled \
         like every plugin.",
        if used.is_empty() {
            String::new()
        } else {
            format!(" ({})", used.join(", "))
        }
    ))
}

// ---- workspaces + leftovers -------------------------------------------------

fn plan_workspaces_and_leftovers(dir: &Path, plan: &mut ImportPlan, accounted: &BTreeSet<String>) {
    let mut accounted = accounted.clone();
    if let Some(json) = take_json(dir, "workspaces.json", plan, &mut accounted) {
        let names: Vec<String> = json
            .get("workspaces")
            .and_then(Json::as_object)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        if !names.is_empty() {
            plan.report.push(ReportEntry::new(
                ReportStatus::NotMapped,
                "workspaces.json",
                format!("{} saved workspace(s)", names.len()),
                format!(
                    "{} — Obsidian workspace layouts describe its pane tree; MindVault \
                     workspaces are its own shape, so layouts do not translate. Open tabs \
                     are not carried over either.",
                    names.join(", ")
                ),
            ));
        }
    }
    // Everything else in the directory gets a named line. Known
    // files explain themselves; unknown ones are listed as-is.
    let known: &[(&str, &str)] = &[
        (
            "workspace.json",
            "The live pane layout; MindVault restores its own layout per vault.",
        ),
        (
            "graph.json",
            "Graph filter/force settings; MindVault's graph keeps its own per-vault settings.",
        ),
        (
            "canvas.json",
            "Canvas defaults; MindVault's canvas settings live in Settings → Canvas.",
        ),
        (
            "search.json",
            "Search panel state; MindVault persists its own.",
        ),
        (
            "types.json",
            "Property type assignments; MindVault infers property types from values.",
        ),
        (
            "starred.json",
            "The pre-Bookmarks starred list; superseded by bookmarks.json.",
        ),
        (
            "command-palette.json",
            "Pinned palette commands; Commander pins are MindVault's own (Settings → Hotkeys).",
        ),
        (
            "file-recovery.json",
            "Snapshot cadence; MindVault snapshots on its own schedule.",
        ),
        (
            "sync.json",
            "Obsidian Sync account state; MindVault has no sync service to attach it to.",
        ),
        (
            "publish.json",
            "Obsidian Publish state; MindVault exports a static site instead.",
        ),
    ];
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    for name in names {
        if accounted.contains(&name) || name == "plugins" {
            continue;
        }
        if name == "themes" || name == "snippets" {
            let count = std::fs::read_dir(dir.join(&name))
                .map(|entries| entries.flatten().count())
                .unwrap_or(0);
            plan.report.push(ReportEntry::new(
                ReportStatus::NotMapped,
                &name,
                format!("{count} {name} file(s)"),
                "CSS for Obsidian's DOM; MindVault is native GPUI with its own theme system.",
            ));
            continue;
        }
        let why = known
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, why)| *why)
            .unwrap_or("Not a file MindVault reads; left exactly as it is.");
        plan.report.push(ReportEntry::new(
            ReportStatus::NotMapped,
            &name,
            name.clone(),
            why,
        ));
    }
}

// ---- hotkey profiles --------------------------------------------------------

/// A named set of hotkey overrides, persisted in the global state.
/// The active profile's overrides are also the live
/// `hotkey_overrides`; switching saves the live set back into the
/// outgoing profile first, so edits made while a profile is active
/// belong to that profile.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HotkeyProfile {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) overrides: Overrides,
}

/// Cap on stored profiles; generous for humans, bounded for state.
pub(crate) const MAX_HOTKEY_PROFILES: usize = 32;

/// Clean a profile list from disk: trimmed unique names, overrides
/// validated against the registry, capped.
pub(crate) fn clean_profiles(profiles: &[HotkeyProfile]) -> Vec<HotkeyProfile> {
    let mut out: Vec<HotkeyProfile> = Vec::new();
    for profile in profiles {
        let name = profile.name.trim().to_string();
        if name.is_empty() || out.iter().any(|held| held.name == name) {
            continue;
        }
        out.push(HotkeyProfile {
            name,
            overrides: crate::commands::clean_overrides(&profile.overrides),
        });
        if out.len() >= MAX_HOTKEY_PROFILES {
            break;
        }
    }
    out
}

/// Insert or replace a profile by name. `Err` explains a refusal
/// (empty name, cap reached) for the settings message line.
pub(crate) fn upsert_profile(
    profiles: &mut Vec<HotkeyProfile>,
    name: &str,
    overrides: Overrides,
) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the profile a name first.".to_string());
    }
    if name.chars().count() > 64 {
        return Err("Profile names are capped at 64 characters.".to_string());
    }
    if let Some(existing) = profiles.iter_mut().find(|held| held.name == name) {
        existing.overrides = crate::commands::clean_overrides(&overrides);
        return Ok(());
    }
    if profiles.len() >= MAX_HOTKEY_PROFILES {
        return Err(format!(
            "At most {MAX_HOTKEY_PROFILES} hotkey profiles; delete one first."
        ));
    }
    profiles.push(HotkeyProfile {
        name: name.to_string(),
        overrides: crate::commands::clean_overrides(&overrides),
    });
    Ok(())
}

/// Export one profile as MindVault profile JSON (the format
/// [`parse_profile_export`] reads back).
pub(crate) fn export_profile_json(profile: &HotkeyProfile) -> String {
    let value = serde_json::json!({
        "mindvaultHotkeyProfile": 1,
        "name": profile.name,
        "overrides": profile.overrides,
    });
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
}

/// Export overrides in Obsidian's `hotkeys.json` shape, for going
/// back the other way. Commands with no Obsidian counterpart are
/// listed in the returned skipped set, not silently dropped.
pub(crate) fn export_obsidian_hotkeys(overrides: &Overrides) -> (String, Vec<String>) {
    let mut out = serde_json::Map::new();
    let mut skipped: Vec<String> = Vec::new();
    for (id, stored) in overrides {
        let Some(obsidian_id) = unmap_command(id) else {
            skipped.push(id.clone());
            continue;
        };
        if stored.trim().is_empty() {
            out.insert(obsidian_id.to_string(), Json::Array(Vec::new()));
            continue;
        }
        let Some(chord) = Chord::parse(stored) else {
            skipped.push(id.clone());
            continue;
        };
        let mut modifiers: Vec<Json> = Vec::new();
        if chord.primary {
            modifiers.push(Json::String("Mod".to_string()));
        }
        if chord.control {
            modifiers.push(Json::String("Ctrl".to_string()));
        }
        if chord.alt {
            modifiers.push(Json::String("Alt".to_string()));
        }
        if chord.shift {
            modifiers.push(Json::String("Shift".to_string()));
        }
        if chord.platform {
            modifiers.push(Json::String("Meta".to_string()));
        }
        out.insert(
            obsidian_id.to_string(),
            Json::Array(vec![serde_json::json!({
                "modifiers": modifiers,
                "key": obsidian_key_name(&chord.key),
            })]),
        );
    }
    (
        serde_json::to_string_pretty(&Json::Object(out)).unwrap_or_else(|_| "{}".to_string()),
        skipped,
    )
}

fn obsidian_key_name(key: &str) -> String {
    match key {
        "up" => "ArrowUp".to_string(),
        "down" => "ArrowDown".to_string(),
        "left" => "ArrowLeft".to_string(),
        "right" => "ArrowRight".to_string(),
        "space" => " ".to_string(),
        "escape" => "Escape".to_string(),
        "enter" => "Enter".to_string(),
        "tab" => "Tab".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" => "Delete".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" => "PageUp".to_string(),
        "pagedown" => "PageDown".to_string(),
        other if other.chars().count() == 1 => other.to_ascii_uppercase(),
        other => other.to_string(),
    }
}

/// Parse an exported profile file: MindVault profile JSON, or an
/// Obsidian `hotkeys.json` (translated through the command map).
/// Returns the profile plus human notes about anything adjusted.
pub(crate) fn parse_profile_export(text: &str) -> Result<(HotkeyProfile, Vec<String>), String> {
    let json: Json =
        serde_json::from_str(text).map_err(|error| format!("not valid JSON: {error}"))?;
    if json.get("mindvaultHotkeyProfile").is_some() {
        let name = get_nonempty_str(&json, "name").unwrap_or_else(|| "Imported profile".into());
        let overrides: Overrides = json
            .get("overrides")
            .cloned()
            .and_then(|value| serde_json::from_value(value).ok())
            .ok_or_else(|| "profile file has no overrides map".to_string())?;
        let cleaned = crate::commands::clean_overrides(&overrides);
        let dropped = overrides.len().saturating_sub(cleaned.len());
        let notes = if dropped > 0 {
            vec![format!(
                "{dropped} binding(s) named unknown commands or unreadable chords and were dropped."
            )]
        } else {
            Vec::new()
        };
        return Ok((
            HotkeyProfile {
                name,
                overrides: cleaned,
            },
            notes,
        ));
    }
    // Obsidian shape: command id → [{modifiers, key}].
    let Some(entries) = json.as_object() else {
        return Err("expected a MindVault profile or an Obsidian hotkeys.json object".into());
    };
    let mut overrides = Overrides::new();
    let mut notes: Vec<String> = Vec::new();
    for (obsidian_id, value) in entries.iter().take(MAX_LIST_ENTRIES) {
        let Some(mindvault_id) = map_command(obsidian_id) else {
            notes.push(format!("{obsidian_id}: no MindVault command"));
            continue;
        };
        let Some(list) = value.as_array() else {
            notes.push(format!("{obsidian_id}: not a hotkey list"));
            continue;
        };
        if list.is_empty() {
            overrides.insert(mindvault_id.to_string(), String::new());
            continue;
        }
        match list.first().and_then(obsidian_chord) {
            Some(chord) if chord.is_bindable() => {
                overrides.insert(mindvault_id.to_string(), chord.canonical());
            }
            _ => notes.push(format!("{obsidian_id}: chord not bindable in MindVault")),
        }
    }
    if overrides.is_empty() && notes.is_empty() {
        return Err("no hotkeys found in that file".into());
    }
    Ok((
        HotkeyProfile {
            name: "Obsidian hotkeys".to_string(),
            overrides,
        },
        notes,
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn temp_config(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mindvault-obsidian-import-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let config = dir.join(".obsidian");
        std::fs::create_dir_all(&config).unwrap();
        config
    }

    fn write(dir: &Path, name: &str, text: &str) {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn obsidian_live_preview_maps_to_true_live_not_legacy_blocks() {
        // `livePreview: true` in Obsidian means true Live
        // Preview, so the patch carries the new `live` id — the
        // legacy MindVault id `live-preview` would read back as
        // the block editor.
        let config = temp_config("live-preview");
        write(&config, "app.json", r#"{"livePreview":true}"#);
        let plan = plan_import(&config);
        assert_eq!(plan.patch.default_editing_mode.as_deref(), Some("live"));
        assert_eq!(
            <crate::settings::DefaultEditingMode as crate::settings::Choice>::from_id("live"),
            crate::settings::DefaultEditingMode::LivePreview
        );
    }

    #[test]
    fn full_vault_maps_what_it_should_and_reports_the_rest() {
        let config = temp_config("full");
        write(
            &config,
            "app.json",
            r##"{"readableLineLength":true,"showLineNumber":false,"vimMode":true,
                "useTab":false,"tabSize":2,"autoPairBrackets":true,"autoPairMarkdown":false,
                "defaultViewMode":"preview","livePreview":false,"useMarkdownLinks":true,
                "newLinkFormat":"relative","newFileLocation":"folder","newFileFolderPath":"Inbox",
                "attachmentFolderPath":"Assets","alwaysUpdateLinks":false,
                "userIgnoreFilters":["Archive/"],"trashOption":"local"}"##,
        );
        write(
            &config,
            "appearance.json",
            r##"{"theme":"moonstone","cssTheme":"Minimal","accentColor":"#7c3aed",
                "baseFontSize":18,"textFontFamily":"\"Inter\", sans-serif",
                "monospaceFontFamily":"JetBrains Mono","interfaceFontFamily":"Inter",
                "showRibbon":false,"enabledCssSnippets":["wide"]}"##,
        );
        write(
            &config,
            "hotkeys.json",
            r#"{"editor:toggle-bold":[{"modifiers":["Mod","Shift"],"key":"B"}],
                "app:open-settings":[],
                "some-plugin:do-thing":[{"modifiers":["Mod"],"key":"J"}],
                "editor:toggle-italics":[{"modifiers":["Mod"],"key":"I"},
                                         {"modifiers":["Alt"],"key":"I"}]}"#,
        );
        write(
            &config,
            "core-plugins.json",
            r#"{"graph":false,"daily-notes":true,"publish":true,"word-count":true}"#,
        );
        write(
            &config,
            "daily-notes.json",
            r#"{"folder":"Journal","format":"YYYY/MM/DD","template":"Templates/Daily","autorun":true}"#,
        );
        write(
            &config,
            "templates.json",
            r#"{"folder":"Templates","dateFormat":"DD MMM YYYY","timeFormat":"HH:mm"}"#,
        );
        write(
            &config,
            "bookmarks.json",
            r##"{"items":[{"type":"file","path":"Home.md","title":"Home"},
                {"type":"group","title":"Work","items":[
                    {"type":"heading","path":"Plan.md","subpath":"#Q3"},
                    {"type":"search","query":"tag:#todo"}]},
                {"type":"mystery","path":"X.md"}]}"##,
        );
        write(
            &config,
            "community-plugins.json",
            r#"["dataview","tiny-helper","dom-heavy"]"#,
        );
        write(
            &config,
            "plugins/dataview/manifest.json",
            r#"{"id":"dataview","name":"Dataview","version":"0.5.0"}"#,
        );
        write(&config, "plugins/dataview/main.js", "require(\"obsidian\")");
        write(
            &config,
            "plugins/tiny-helper/manifest.json",
            r#"{"id":"tiny-helper","name":"Tiny Helper","version":"1.0.0"}"#,
        );
        write(
            &config,
            "plugins/tiny-helper/main.js",
            "const o=require(\"obsidian\"); class P extends o.Plugin{onload(){this.addCommand({id:\"x\",name:\"X\",callback:()=>new o.Notice(\"hi\")});}} module.exports=P;",
        );
        write(
            &config,
            "plugins/dom-heavy/manifest.json",
            r#"{"id":"dom-heavy","name":"DOM Heavy","version":"2.0.0"}"#,
        );
        write(
            &config,
            "plugins/dom-heavy/main.js",
            "const o=require(\"obsidian\"); document.createElement(\"div\");",
        );
        write(
            &config,
            "workspaces.json",
            r#"{"workspaces":{"Writing":{}},"active":"Writing"}"#,
        );
        write(&config, "graph.json", "{}");
        write(&config, "mystery.dat", "binary-ish");

        let plan = plan_import(&config);
        let patch = &plan.patch;
        assert_eq!(patch.readable_line_length, Some(true));
        assert_eq!(patch.line_numbers, Some(false));
        assert_eq!(patch.vim_enabled, Some(true));
        assert_eq!(patch.indent_use_tabs, Some(false));
        assert_eq!(patch.indent_tab_width, Some(2));
        assert_eq!(patch.auto_pair, Some(true)); // either-on wins, reported partial
        assert_eq!(patch.default_view.as_deref(), Some("reading"));
        assert_eq!(patch.default_editing_mode.as_deref(), Some("source"));
        assert_eq!(patch.use_wikilinks, Some(false));
        assert_eq!(patch.link_path_style.as_deref(), Some("relative"));
        assert_eq!(
            patch.new_notes_location.as_deref(),
            Some("specified-folder")
        );
        assert_eq!(patch.new_notes_folder.as_deref(), Some("Inbox"));
        assert_eq!(patch.attachments_folder.as_deref(), Some("Assets"));
        assert_eq!(patch.auto_update_links, Some(false));
        assert_eq!(
            patch.excluded_files.as_deref(),
            Some(["Archive/".to_string()].as_slice())
        );
        assert_eq!(patch.appearance_dark, Some(false));
        assert_eq!(patch.accent_color.as_deref(), Some("#7c3aed"));
        assert_eq!(patch.base_font_size, Some(18.0));
        assert_eq!(patch.text_font_family.as_deref(), Some("Inter"));
        assert_eq!(patch.mono_font_family.as_deref(), Some("JetBrains Mono"));
        assert_eq!(patch.show_ribbon, Some(false));
        assert_eq!(patch.templates_folder.as_deref(), Some("Templates"));
        assert_eq!(patch.date_format.as_deref(), Some("DD MMM YYYY"));
        assert!(
            patch
                .core_disabled
                .as_ref()
                .is_some_and(|set| set.contains("graph") && !set.contains("daily-notes"))
        );
        assert_eq!(plan.patch.periodic.len(), 1);
        assert_eq!(plan.patch.periodic[0].1.folder, "Journal");

        assert_eq!(
            plan.hotkeys.get("toggle-bold").map(String::as_str),
            Some("primary-shift-b")
        );
        assert_eq!(
            plan.hotkeys.get("open-settings").map(String::as_str),
            Some("")
        );
        assert_eq!(
            plan.hotkeys.get("toggle-italic").map(String::as_str),
            Some("primary-i")
        );

        assert_eq!(count_bookmarks(&plan.bookmarks), 3);
        assert_eq!(plan.community_plugins.len(), 3);
        let compat = |id: &str| {
            plan.community_plugins
                .iter()
                .find(|plugin| plugin.id == id)
                .map(|plugin| &plugin.compat)
        };
        assert!(matches!(compat("dataview"), Some(PluginCompat::BuiltIn(_))));
        assert!(matches!(
            compat("tiny-helper"),
            Some(PluginCompat::ShimCandidate(_))
        ));
        assert!(matches!(
            compat("dom-heavy"),
            Some(PluginCompat::Unsupported(_))
        ));

        // The report accounts for the leftovers by name.
        let titles: Vec<&str> = plan
            .report
            .iter()
            .map(|entry| entry.title.as_str())
            .collect();
        assert!(titles.iter().any(|title| title.contains("Minimal")));
        assert!(titles.iter().any(|title| title.contains("CSS snippet")));
        assert!(titles.iter().any(|title| title.contains("workspace")));
        assert!(titles.contains(&"graph.json"));
        assert!(titles.contains(&"mystery.dat"));
        assert!(plan.count(ReportStatus::Mapped) >= 6);
        assert!(plan.report_markdown().contains("migration report"));
        let _ = std::fs::remove_dir_all(config.parent().unwrap());
    }

    #[test]
    fn malformed_and_missing_files_never_panic() {
        let config = temp_config("broken");
        write(&config, "app.json", "{not json");
        write(&config, "hotkeys.json", "[1,2,3]");
        write(&config, "core-plugins.json", "\"nope\"");
        let plan = plan_import(&config);
        assert_eq!(plan.count(ReportStatus::Error), 3);
        assert!(plan.hotkeys.is_empty());
        // An empty directory is a valid, empty plan.
        let empty = temp_config("empty");
        let plan = plan_import(&empty);
        assert_eq!(plan.patch.count(), 0);
        assert!(plan.report.is_empty());
        let _ = std::fs::remove_dir_all(config.parent().unwrap());
        let _ = std::fs::remove_dir_all(empty.parent().unwrap());
    }

    #[test]
    fn core_plugins_list_form_means_absent_is_disabled() {
        let config = temp_config("core-list");
        write(&config, "core-plugins.json", r#"["graph","canvas"]"#);
        let plan = plan_import(&config);
        let disabled = plan.patch.core_disabled.unwrap();
        assert!(!disabled.contains("graph"));
        assert!(disabled.contains("daily-notes"));
        assert!(disabled.contains("bookmarks"));
        let _ = std::fs::remove_dir_all(config.parent().unwrap());
    }

    #[test]
    fn locate_accepts_vault_root_and_config_dir() {
        let config = temp_config("locate");
        let vault = config.parent().unwrap().to_path_buf();
        assert_eq!(locate_config_dir(&vault), Some(config.clone()));
        assert_eq!(locate_config_dir(&config), Some(config.clone()));
        assert_eq!(locate_config_dir(Path::new("/nonexistent-xyz")), None);
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn chord_translation_round_trips_through_obsidian_format() {
        let hotkey = serde_json::json!({"modifiers": ["Mod", "Shift"], "key": "ArrowUp"});
        let chord = obsidian_chord(&hotkey).unwrap();
        assert_eq!(chord.canonical(), "primary-shift-up");
        let mut overrides = Overrides::new();
        overrides.insert("toggle-bold".to_string(), "primary-shift-b".to_string());
        overrides.insert("open-settings".to_string(), String::new());
        overrides.insert("quick-capture".to_string(), "primary-shift-c".to_string());
        let (text, skipped) = export_obsidian_hotkeys(&overrides);
        // quick-capture has no Obsidian counterpart: named, not dropped.
        assert_eq!(skipped, vec!["quick-capture".to_string()]);
        let (profile, notes) = parse_profile_export(&text).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            profile.overrides.get("toggle-bold").map(String::as_str),
            Some("primary-shift-b")
        );
        assert_eq!(
            profile.overrides.get("open-settings").map(String::as_str),
            Some("")
        );
    }

    #[test]
    fn profile_export_import_and_upsert_rules() {
        let profile = HotkeyProfile {
            name: "Writing".to_string(),
            overrides: [("toggle-bold".to_string(), "primary-b".to_string())]
                .into_iter()
                .collect(),
        };
        let (back, notes) = parse_profile_export(&export_profile_json(&profile)).unwrap();
        assert_eq!(back, profile);
        assert!(notes.is_empty());

        let mut profiles = Vec::new();
        assert!(upsert_profile(&mut profiles, "  ", Overrides::new()).is_err());
        upsert_profile(&mut profiles, "A", Overrides::new()).unwrap();
        upsert_profile(&mut profiles, "A", profile.overrides).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].overrides.len(), 1);
        // Unknown commands are cleaned out of a stored profile.
        let dirty = vec![HotkeyProfile {
            name: "B".to_string(),
            overrides: [("no-such-command".to_string(), "primary-x".to_string())]
                .into_iter()
                .collect(),
        }];
        assert!(clean_profiles(&dirty)[0].overrides.is_empty());
    }

    #[test]
    fn command_map_targets_exist() {
        for (from, to) in COMMAND_MAP {
            assert!(
                crate::commands::command(to).is_some(),
                "{from} maps to unknown MindVault command {to}"
            );
        }
    }
}
