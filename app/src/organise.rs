//! Organisation logic: vault-wide properties, health reports, vault
//! statistics, tag rename/merge rewriting, note-composer plans and
//! random-note picking. Pure logic over the vault index's parsed data
//! (no GPUI, no file IO) so every count is unit-testable against a
//! hand-built index — the panels in `app/organise.rs` only paint what
//! this module computes, and the writes go through the app's existing
//! atomic-write / dirty-buffer policy.
//!
//! Ground truth is the vault index: reports and statistics describe
//! *saved* notes exactly as indexed (links/tags/headings parsed with
//! the index's prose rules, code fences excluded). Unsaved buffer
//! edits are not in the index, so the UI says so when any note is
//! dirty instead of quietly mixing two truths.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::frontmatter;
use crate::properties::{PropValue, Property};
use crate::vault_index::{IndexedNote, Link};

// ---- link resolution -------------------------------------------------------

/// How a link target is classified before resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetKind {
    /// `https://…`, `mailto:…` — never a vault note, never broken.
    External,
    /// `[[#Heading]]` / `[[^block]]` — points inside its own note.
    SelfFragment,
    /// Names a non-markdown file (image, PDF, …): an attachment.
    Attachment,
    /// Names a note (bare title, alias, or vault-relative path).
    Note,
}

fn classify(link: &Link) -> TargetKind {
    let raw = link.target.trim();
    if raw.is_empty() {
        return TargetKind::SelfFragment;
    }
    if raw.contains("://") || raw.starts_with("mailto:") || raw.starts_with('#') {
        return TargetKind::External;
    }
    let path_part = raw.split(['#', '^']).next().unwrap_or(raw);
    if let Some((_, ext)) = path_part.rsplit_once('.')
        && !ext.is_empty()
        && ext.len() <= 10
        && ext.chars().all(|c| c.is_ascii_alphanumeric())
        && !ext.eq_ignore_ascii_case("md")
        && !ext.eq_ignore_ascii_case("markdown")
    {
        return TargetKind::Attachment;
    }
    TargetKind::Note
}

/// Percent-decode a link destination (`My%20Note` → `My Note`).
/// Invalid escapes are kept verbatim.
fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(value) = u8::from_str_radix(hex, 16)
        {
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Normalise a note target for name matching: percent-decoded,
/// backslashes to slashes, leading `./`/`/` dropped, `.md` suffix
/// dropped, lowercased. Mirrors the matching `VaultIndex::backlinks`
/// does, so a link the backlinks pane counts is never "broken" here.
fn normalize_target(raw: &str) -> String {
    let decoded = percent_decode(raw.trim()).replace('\\', "/");
    let mut text = decoded.as_str();
    loop {
        if let Some(rest) = text.strip_prefix("./") {
            text = rest;
        } else if let Some(rest) = text.strip_prefix('/') {
            text = rest;
        } else {
            break;
        }
    }
    let text = strip_md_suffix(text);
    text.to_lowercase()
}

fn strip_md_suffix(text: &str) -> &str {
    for suffix in [".md", ".markdown"] {
        if text.len() > suffix.len()
            && text[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        {
            return &text[..text.len() - suffix.len()];
        }
    }
    text
}

/// Resolve `../`/`./` segments lexically (no filesystem access).
fn resolve_relative(dir: &Path, target: &str) -> PathBuf {
    let mut out = dir.to_path_buf();
    for part in target.replace('\\', "/").split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// Name → note paths, plus the set of note paths, for resolution.
struct Resolver<'a> {
    root: Option<&'a Path>,
    /// Lowercased title / stem / alias / vault-relative path → paths.
    names: HashMap<String, Vec<PathBuf>>,
    paths: HashSet<PathBuf>,
    /// Attachment paths and their lowercased basenames/relatives.
    attachment_paths: HashSet<PathBuf>,
    attachment_names: HashSet<String>,
}

impl<'a> Resolver<'a> {
    fn new(root: Option<&'a Path>, notes: &[&IndexedNote], attachments: &[PathBuf]) -> Self {
        let mut names: HashMap<String, Vec<PathBuf>> = HashMap::new();
        let mut paths = HashSet::new();
        for note in notes {
            paths.insert(note.path.clone());
            let mut push = |name: String| {
                if !name.is_empty() {
                    names.entry(name).or_default().push(note.path.clone());
                }
            };
            push(note.title.to_lowercase());
            if let Some(stem) = note.path.file_stem().and_then(|s| s.to_str()) {
                push(stem.to_lowercase());
            }
            for alias in &note.aliases {
                push(alias.trim().to_lowercase());
            }
            if let Some(root) = root
                && let Ok(relative) = note.path.strip_prefix(root)
            {
                push(
                    strip_md_suffix(&relative.to_string_lossy().replace('\\', "/")).to_lowercase(),
                );
            }
        }
        let mut attachment_names = HashSet::new();
        for path in attachments {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                attachment_names.insert(name.to_lowercase());
            }
            if let Some(root) = root
                && let Ok(relative) = path.strip_prefix(root)
            {
                attachment_names
                    .insert(relative.to_string_lossy().replace('\\', "/").to_lowercase());
            }
        }
        Self {
            root,
            names,
            paths,
            attachment_paths: attachments.iter().cloned().collect(),
            attachment_names,
        }
    }

    /// The note paths a link resolves to (empty = broken). Duplicate
    /// titles resolve to every note carrying the name, exactly like
    /// backlinks — the duplicate-title report is where that ambiguity
    /// is surfaced, not by calling the link broken.
    fn resolve_note(&self, link: &Link, source: &Path) -> Vec<PathBuf> {
        let normalized = normalize_target(&link.target);
        if normalized.is_empty() {
            return Vec::new();
        }
        if let Some(found) = self.names.get(&normalized) {
            return found.clone();
        }
        // Obsidian resolves by bare name even when a folder prefix is
        // stale, so `old/folder/Note` still finds `Note`.
        let basename = normalized.rsplit('/').next().unwrap_or_default();
        if basename != normalized
            && let Some(found) = self.names.get(basename)
        {
            return found.clone();
        }
        // Markdown links are usually relative paths: resolve against
        // the linking note's folder and compare files directly.
        if !link.wikilink
            && let Some(dir) = source.parent()
        {
            let decoded = percent_decode(link.target.trim());
            let mut candidate = resolve_relative(dir, &decoded);
            if self.paths.contains(&candidate) {
                return vec![candidate];
            }
            if candidate.extension().is_none() {
                candidate.set_extension("md");
                if self.paths.contains(&candidate) {
                    return vec![candidate];
                }
            }
        }
        // A vault-relative path written from the root.
        if let Some(root) = self.root {
            let candidate = root.join(format!("{normalized}.md"));
            if self.paths.contains(&candidate) {
                return vec![candidate];
            }
        }
        Vec::new()
    }

    fn attachment_exists(&self, link: &Link, source: &Path) -> bool {
        let decoded = percent_decode(link.target.trim()).replace('\\', "/");
        let lower = decoded.to_lowercase();
        if self.attachment_names.contains(&lower) {
            return true;
        }
        let basename = lower.rsplit('/').next().unwrap_or_default();
        if self.attachment_names.contains(basename) {
            return true;
        }
        if let Some(dir) = source.parent() {
            let candidate = resolve_relative(dir, &decoded);
            if self.attachment_paths.contains(&candidate) {
                return true;
            }
        }
        if let Some(root) = self.root
            && self.attachment_paths.contains(&root.join(&decoded))
        {
            return true;
        }
        false
    }
}

// ---- reports ----------------------------------------------------------------

/// Which report the panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReportKind {
    Orphans,
    DeadEnds,
    BrokenLinks,
    DuplicateTitles,
}

impl ReportKind {
    pub(crate) const ALL: [ReportKind; 4] = [
        ReportKind::Orphans,
        ReportKind::DeadEnds,
        ReportKind::BrokenLinks,
        ReportKind::DuplicateTitles,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            ReportKind::Orphans => "Orphans",
            ReportKind::DeadEnds => "Dead ends",
            ReportKind::BrokenLinks => "Broken links",
            ReportKind::DuplicateTitles => "Duplicate titles",
        }
    }

    pub(crate) fn explanation(self) -> &'static str {
        match self {
            ReportKind::Orphans => {
                "No resolved links in or out — nothing in the vault points here, and the note points nowhere."
            }
            ReportKind::DeadEnds => {
                "Linked from elsewhere, but the note itself links to no other note."
            }
            ReportKind::BrokenLinks => {
                "Link targets that resolve to no note or attachment in the vault."
            }
            ReportKind::DuplicateTitles => {
                "Titles shared by more than one note — bare [[wikilinks]] to them are ambiguous."
            }
        }
    }
}

/// One broken link: the note carrying it and the target as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BrokenLink {
    pub(crate) source: PathBuf,
    pub(crate) source_title: String,
    pub(crate) target: String,
    pub(crate) embed: bool,
}

/// The four vault-health reports, computed in one pass.
#[derive(Clone, Debug, Default)]
pub(crate) struct Reports {
    /// Notes with no resolved incoming or outgoing links.
    pub(crate) orphans: Vec<(PathBuf, String)>,
    /// Notes with incoming links but no resolved outgoing links.
    pub(crate) dead_ends: Vec<(PathBuf, String)>,
    pub(crate) broken: Vec<BrokenLink>,
    /// (title, notes carrying it), only titles with more than one.
    pub(crate) duplicates: Vec<(String, Vec<(PathBuf, String)>)>,
    /// Total internal links examined (for the panel's summary line).
    pub(crate) links_checked: usize,
    /// Resolved incoming link count per note path (analytics hubs).
    pub(crate) incoming: HashMap<PathBuf, usize>,
    /// Resolved outgoing link count per note path.
    pub(crate) outgoing: HashMap<PathBuf, usize>,
    /// External (http/mailto) links, never broken.
    pub(crate) external_links: usize,
    /// Links/embeds naming attachments (existing or broken).
    pub(crate) attachment_links: usize,
}

impl Reports {
    pub(crate) fn count(&self, kind: ReportKind) -> usize {
        match kind {
            ReportKind::Orphans => self.orphans.len(),
            ReportKind::DeadEnds => self.dead_ends.len(),
            ReportKind::BrokenLinks => self.broken.len(),
            ReportKind::DuplicateTitles => self.duplicates.len(),
        }
    }

    /// The report as a markdown list — what Copy and Export produce.
    pub(crate) fn to_markdown(&self, kind: ReportKind, vault_name: &str) -> String {
        let mut out = format!(
            "# {} — {}\n\n{}\n\n",
            kind.label(),
            vault_name,
            kind.explanation()
        );
        match kind {
            ReportKind::Orphans | ReportKind::DeadEnds => {
                let rows = if kind == ReportKind::Orphans {
                    &self.orphans
                } else {
                    &self.dead_ends
                };
                if rows.is_empty() {
                    out.push_str("None.\n");
                }
                for (path, title) in rows {
                    out.push_str(&format!("- [[{title}]] — `{}`\n", path.display()));
                }
            }
            ReportKind::BrokenLinks => {
                if self.broken.is_empty() {
                    out.push_str("None.\n");
                }
                for link in &self.broken {
                    let mark = if link.embed { "!" } else { "" };
                    out.push_str(&format!(
                        "- [[{}]] → {mark}[[{}]]\n",
                        link.source_title, link.target
                    ));
                }
            }
            ReportKind::DuplicateTitles => {
                if self.duplicates.is_empty() {
                    out.push_str("None.\n");
                }
                for (title, notes) in &self.duplicates {
                    out.push_str(&format!("- **{title}**\n"));
                    for (path, _) in notes {
                        out.push_str(&format!("  - `{}`\n", path.display()));
                    }
                }
            }
        }
        out
    }
}

/// Compute the reports from indexed notes. Self-links count for
/// neither direction (a note linking only to itself is still an
/// orphan); external links and same-note fragments are ignored;
/// embeds of existing attachments count as outgoing links.
pub(crate) fn reports(
    root: Option<&Path>,
    notes: &[&IndexedNote],
    attachments: &[PathBuf],
) -> Reports {
    let resolver = Resolver::new(root, notes, attachments);
    let mut incoming: HashMap<PathBuf, usize> = HashMap::new();
    let mut outgoing: HashMap<PathBuf, usize> = HashMap::new();
    let mut broken: Vec<BrokenLink> = Vec::new();
    let mut broken_seen: HashSet<(PathBuf, String)> = HashSet::new();
    let mut links_checked = 0usize;
    let mut external_links = 0usize;
    let mut attachment_links = 0usize;

    for note in notes {
        for link in &note.links {
            match classify(link) {
                TargetKind::External => external_links += 1,
                TargetKind::SelfFragment => {}
                TargetKind::Attachment => {
                    links_checked += 1;
                    attachment_links += 1;
                    if resolver.attachment_exists(link, &note.path) {
                        *outgoing.entry(note.path.clone()).or_default() += 1;
                    } else if broken_seen
                        .insert((note.path.clone(), link.target.trim().to_lowercase()))
                    {
                        broken.push(BrokenLink {
                            source: note.path.clone(),
                            source_title: note.title.clone(),
                            target: link.target.trim().to_string(),
                            embed: link.embed,
                        });
                    }
                }
                TargetKind::Note => {
                    links_checked += 1;
                    let resolved = resolver.resolve_note(link, &note.path);
                    if resolved.is_empty() {
                        if broken_seen
                            .insert((note.path.clone(), link.target.trim().to_lowercase()))
                        {
                            broken.push(BrokenLink {
                                source: note.path.clone(),
                                source_title: note.title.clone(),
                                target: link.target.trim().to_string(),
                                embed: link.embed,
                            });
                        }
                    } else {
                        let mut counts_out = false;
                        for target in resolved {
                            if target != note.path {
                                *incoming.entry(target).or_default() += 1;
                                counts_out = true;
                            }
                        }
                        if counts_out {
                            *outgoing.entry(note.path.clone()).or_default() += 1;
                        }
                    }
                }
            }
        }
    }

    let mut orphans = Vec::new();
    let mut dead_ends = Vec::new();
    for note in notes {
        let has_in = incoming.get(&note.path).copied().unwrap_or(0) > 0;
        let has_out = outgoing.get(&note.path).copied().unwrap_or(0) > 0;
        if !has_in && !has_out {
            orphans.push((note.path.clone(), note.title.clone()));
        } else if has_in && !has_out {
            dead_ends.push((note.path.clone(), note.title.clone()));
        }
    }
    let by_title = |a: &(PathBuf, String), b: &(PathBuf, String)| {
        crate::vault_index::cmp_lower(&a.1, &b.1).then_with(|| a.0.cmp(&b.0))
    };
    orphans.sort_by(by_title);
    dead_ends.sort_by(by_title);
    broken.sort_by(|a, b| {
        crate::vault_index::cmp_lower(&a.source_title, &b.source_title)
            .then_with(|| crate::vault_index::cmp_lower(&a.target, &b.target))
    });

    let mut by_lower_title: HashMap<String, Vec<(PathBuf, String)>> = HashMap::new();
    for note in notes {
        by_lower_title
            .entry(note.title.to_lowercase())
            .or_default()
            .push((note.path.clone(), note.title.clone()));
    }
    let mut duplicates: Vec<(String, Vec<(PathBuf, String)>)> = by_lower_title
        .into_values()
        .filter(|group| group.len() > 1)
        .map(|mut group| {
            group.sort_by(|a, b| a.0.cmp(&b.0));
            let title = group.first().map(|(_, t)| t.clone()).unwrap_or_default();
            (title, group)
        })
        .collect();
    duplicates.sort_by(|a, b| crate::vault_index::cmp_lower(&a.0, &b.0));

    Reports {
        orphans,
        dead_ends,
        broken,
        duplicates,
        links_checked,
        incoming,
        outgoing,
        external_links,
        attachment_links,
    }
}

// ---- properties aggregation -------------------------------------------------

/// One property key across the vault.
#[derive(Clone, Debug)]
pub(crate) struct PropertySummary {
    /// Display casing (first seen).
    pub(crate) key: String,
    /// Notes carrying the key.
    pub(crate) count: usize,
    /// Distinct value kinds seen, e.g. `["Date", "Text"]`.
    pub(crate) kinds: Vec<&'static str>,
    /// Notes carrying it: (path, title, value display), by title.
    pub(crate) notes: Vec<(PathBuf, String, String)>,
}

/// Aggregate frontmatter properties over the vault. Keys group
/// case-insensitively (Obsidian treats `Status`/`status` as one
/// property); a note carrying the key twice still counts once.
pub(crate) fn property_summaries<'a>(
    per_note: impl IntoIterator<Item = (&'a Path, &'a str, Vec<Property>)>,
) -> Vec<PropertySummary> {
    let mut by_key: HashMap<String, PropertySummary> = HashMap::new();
    for (path, title, props) in per_note {
        let mut seen_here: HashSet<String> = HashSet::new();
        for prop in props {
            let lower = prop.key.to_lowercase();
            let entry = by_key
                .entry(lower.clone())
                .or_insert_with(|| PropertySummary {
                    key: prop.key.clone(),
                    count: 0,
                    kinds: Vec::new(),
                    notes: Vec::new(),
                });
            let kind_label = match &prop.value {
                PropValue::Raw(_) => "Complex YAML",
                PropValue::Text(_) | PropValue::Empty => "Text",
                PropValue::Number(_) => "Number",
                PropValue::Bool(_) => "Checkbox",
                PropValue::Date(_) => "Date",
                PropValue::List(_) => "List",
                PropValue::Tags(_) => "Tags",
            };
            if !entry.kinds.contains(&kind_label) {
                entry.kinds.push(kind_label);
            }
            if seen_here.insert(lower) {
                entry.count += 1;
                entry
                    .notes
                    .push((path.to_path_buf(), title.to_string(), prop.value.display()));
            }
        }
    }
    let mut summaries: Vec<PropertySummary> = by_key.into_values().collect();
    for summary in &mut summaries {
        summary.kinds.sort_unstable();
        summary
            .notes
            .sort_by(|a, b| crate::vault_index::cmp_lower(&a.1, &b.1).then_with(|| a.0.cmp(&b.0)));
    }
    summaries.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| crate::vault_index::cmp_lower(&a.key, &b.key))
    });
    summaries
}

// ---- vault statistics --------------------------------------------------------

/// One month of the growth chart: notes whose file was last modified
/// in that month, and the running total up to and including it.
/// (Modification time is what the filesystem honestly offers; a
/// note edited today counts toward today, which the panel labels.)
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GrowthBucket {
    pub(crate) label: String,
    pub(crate) modified: usize,
    pub(crate) cumulative: usize,
}

/// Words in a note body: whitespace-separated tokens containing at
/// least one alphanumeric (so `---`, `[[ ]]` punctuation does not
/// inflate the count).
pub(crate) fn word_count(body: &str) -> usize {
    body.split_whitespace()
        .filter(|token| token.chars().any(|c| c.is_alphanumeric()))
        .count()
}

/// (year, month) for a Unix timestamp, UTC. Civil-from-days
/// algorithm; no calendar dependency needed for a monthly bucket.
pub(crate) fn year_month(epoch_secs: i64) -> (i64, u32) {
    let days = epoch_secs.div_euclid(86_400);
    // Howard Hinnant's civil_from_days, shifted to 1970-01-01.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    (year, month as u32)
}

/// Monthly growth buckets from modification times, oldest first,
/// capped at the most recent `max_buckets` months (older months
/// fold into the first bucket's cumulative base).
pub(crate) fn growth_buckets(mtimes: &[i64], max_buckets: usize) -> Vec<GrowthBucket> {
    let mut by_month: Vec<((i64, u32), usize)> = Vec::new();
    for &mtime in mtimes {
        let key = year_month(mtime);
        match by_month.iter_mut().find(|(k, _)| *k == key) {
            Some((_, count)) => *count += 1,
            None => by_month.push((key, 1)),
        }
    }
    by_month.sort_by_key(|(key, _)| *key);
    let total: usize = by_month.iter().map(|(_, c)| *c).sum();
    let skip = by_month.len().saturating_sub(max_buckets.max(1));
    let mut cumulative: usize = by_month[..skip].iter().map(|(_, c)| *c).sum();
    let mut buckets = Vec::new();
    for ((year, month), count) in by_month.into_iter().skip(skip) {
        cumulative += count;
        buckets.push(GrowthBucket {
            label: format!("{year}-{month:02}"),
            modified: count,
            cumulative,
        });
    }
    debug_assert_eq!(
        buckets.last().map(|b| b.cumulative),
        (total > 0).then_some(total)
    );
    buckets
}

/// File metadata the app stats once per index revision (never per
/// frame): modification/creation epoch seconds when the filesystem
/// offers them, and size in bytes.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FileMeta {
    pub(crate) modified: Option<i64>,
    pub(crate) created: Option<i64>,
    pub(crate) size: u64,
}

/// Which statistics tab the panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum StatsTab {
    #[default]
    Overview,
    Writing,
    Links,
    Tags,
    Health,
}

impl StatsTab {
    pub(crate) const ALL: [StatsTab; 5] = [
        StatsTab::Overview,
        StatsTab::Writing,
        StatsTab::Links,
        StatsTab::Tags,
        StatsTab::Health,
    ];
    pub(crate) fn label(self) -> &'static str {
        match self {
            StatsTab::Overview => "Overview",
            StatsTab::Writing => "Writing",
            StatsTab::Links => "Links",
            StatsTab::Tags => "Tags & properties",
            StatsTab::Health => "Health",
        }
    }
    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|tab| tab.label().to_lowercase().starts_with(id))
    }
}

/// One month of activity: notes last modified / created that month.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MonthActivity {
    pub(crate) label: String,
    pub(crate) modified: usize,
    pub(crate) created: usize,
    pub(crate) cumulative: usize,
}

/// A clickable note row: (title, path, detail).
pub(crate) type NoteRow = (String, PathBuf, String);

#[derive(Clone, Debug, Default)]
pub(crate) struct VaultStats {
    pub(crate) notes: usize,
    pub(crate) words: usize,
    pub(crate) characters: usize,
    pub(crate) links: usize,
    pub(crate) broken_links: usize,
    pub(crate) distinct_tags: usize,
    pub(crate) tag_assignments: usize,
    pub(crate) distinct_properties: usize,
    pub(crate) attachments: usize,
    pub(crate) average_words: usize,
    pub(crate) longest: Vec<(String, PathBuf, usize)>,
    pub(crate) top_tags: Vec<(String, usize)>,
    pub(crate) growth: Vec<GrowthBucket>,
    pub(crate) modified_last_7_days: usize,
    pub(crate) modified_last_30_days: usize,
    pub(crate) truncated_notes: usize,
    // Overview
    pub(crate) folders: usize,
    pub(crate) notes_bytes: u64,
    pub(crate) attachments_bytes: u64,
    /// (kind label, count, bytes) most bytes first.
    pub(crate) attachment_types: Vec<(String, usize, u64)>,
    pub(crate) largest_attachments: Vec<(String, PathBuf, u64)>,
    /// (bucket label, notes) words-per-note histogram.
    pub(crate) words_hist: Vec<(String, usize)>,
    /// (top folder, notes) most first.
    pub(crate) top_folders: Vec<(String, usize)>,
    pub(crate) median_words: usize,
    pub(crate) reading_minutes: usize,
    // Writing / activity (last-modified based, labelled honestly)
    pub(crate) monthly: Vec<MonthActivity>,
    /// Notes modified per day, oldest first, last 364 days.
    pub(crate) heatmap: Vec<usize>,
    /// Weekday (Mon=0) of `heatmap[0]`, for grid alignment.
    pub(crate) heatmap_start_weekday: usize,
    pub(crate) weekday: [usize; 7],
    pub(crate) hour: [usize; 24],
    pub(crate) active_days_30: usize,
    pub(crate) active_days_90: usize,
    pub(crate) current_streak: usize,
    pub(crate) longest_streak: usize,
    pub(crate) shortest: Vec<(String, PathBuf, usize)>,
    pub(crate) recently_modified: Vec<NoteRow>,
    pub(crate) headings: usize,
    pub(crate) code_blocks: usize,
    pub(crate) mermaid_blocks: usize,
    pub(crate) images: usize,
    pub(crate) tables: usize,
    pub(crate) tasks_open: usize,
    pub(crate) tasks_done: usize,
    pub(crate) notes_with_open_tasks: usize,
    // Links
    pub(crate) external_links: usize,
    pub(crate) attachment_links: usize,
    pub(crate) avg_links_x10: usize,
    pub(crate) hubs: Vec<NoteRow>,
    pub(crate) linkers: Vec<NoteRow>,
    pub(crate) orphans: Vec<NoteRow>,
    pub(crate) dead_ends: Vec<NoteRow>,
    pub(crate) broken: Vec<NoteRow>,
    pub(crate) link_hist: Vec<(String, usize)>,
    // Tags & properties
    pub(crate) untagged: usize,
    pub(crate) tag_pairs: Vec<(String, String, usize)>,
    pub(crate) property_usage: Vec<(String, usize)>,
    pub(crate) notes_with_properties: usize,
    pub(crate) notes_without_properties: usize,
    // Health
    pub(crate) empty_notes: Vec<NoteRow>,
    pub(crate) stub_notes: Vec<NoteRow>,
    pub(crate) duplicate_groups: usize,
    pub(crate) duplicates: Vec<NoteRow>,
    pub(crate) stale_90: usize,
    pub(crate) stale_180: Vec<NoteRow>,
}

fn attachment_kind(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "avif" | "ico" => "Images",
        "pdf" => "PDFs",
        "mp3" | "wav" | "ogg" | "flac" | "m4a" => "Audio",
        "mp4" | "mov" | "webm" | "mkv" => "Video",
        "zip" | "tar" | "gz" | "7z" | "rar" => "Archives",
        "canvas" => "Canvas",
        "todo" => "Todo boards",
        _ => "Other",
    }
}

/// Content element counts from one note body. Fence-aware: headings
/// come from the index; tasks/tables only count outside fences.
#[derive(Default)]
struct ContentCounts {
    code_blocks: usize,
    mermaid_blocks: usize,
    images: usize,
    tables: usize,
    tasks_open: usize,
    tasks_done: usize,
}

fn content_counts(body: &str) -> ContentCounts {
    let mut counts = ContentCounts::default();
    let mut fence: Option<String> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some(marker) = fence.clone() {
            if trimmed.starts_with(&marker) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let marker: String = trimmed.chars().take(3).collect();
            let lang = trimmed[3..].trim().to_lowercase();
            counts.code_blocks += 1;
            if lang == "mermaid" {
                counts.mermaid_blocks += 1;
            }
            fence = Some(marker);
            continue;
        }
        // Embeds `![[..]]` plus markdown images `![..](..)` (the
        // latter pattern also matches the former's prefix).
        counts.images += line.matches("![").count();
        let task = trimmed
            .strip_prefix("- [")
            .or_else(|| trimmed.strip_prefix("* ["))
            .or_else(|| trimmed.strip_prefix("+ ["));
        if let Some(rest) = task {
            if rest.starts_with(" ]") {
                counts.tasks_open += 1;
            } else if rest.starts_with("x]") || rest.starts_with("X]") {
                counts.tasks_done += 1;
            }
        }
        // Table separator row: |---|---| (counts once per table).
        let t = trimmed.trim_matches('|');
        if trimmed.starts_with('|')
            && t.contains('-')
            && t.chars().all(|c| matches!(c, '-' | ':' | '|' | ' '))
        {
            counts.tables += 1;
        }
    }
    counts
}

/// Consecutive-day streaks from a set of active epoch days.
fn streaks(active: &HashSet<i64>, today: i64) -> (usize, usize) {
    let mut longest = 0usize;
    for &day in active {
        if active.contains(&(day - 1)) {
            continue;
        }
        let mut len = 0usize;
        while active.contains(&(day + len as i64)) {
            len += 1;
        }
        longest = longest.max(len);
    }
    let mut current = 0usize;
    let mut day = if active.contains(&today) {
        today
    } else {
        today - 1
    };
    while active.contains(&day) {
        current += 1;
        day -= 1;
    }
    (current, longest)
}

/// Assemble vault statistics from indexed notes, attachments
/// (path, bytes), per-note file metadata and `now`. `tz_offset_secs`
/// shifts activity buckets to local time. Computed once per index
/// revision by the caller and cached — never per frame.
pub(crate) fn vault_stats(
    root: Option<&Path>,
    notes: &[&IndexedNote],
    attachments: &[(PathBuf, u64)],
    meta: &HashMap<PathBuf, FileMeta>,
    now_epoch: i64,
    tz_offset_secs: i64,
) -> VaultStats {
    let attachment_paths: Vec<PathBuf> = attachments.iter().map(|(p, _)| p.clone()).collect();
    let reports = reports(root, notes, &attachment_paths);
    let mut words = 0usize;
    let mut characters = 0usize;
    let mut per_note_words: Vec<(String, PathBuf, usize)> = Vec::new();
    let mut truncated_notes = 0usize;
    let mut content = ContentCounts::default();
    let mut headings = 0usize;
    let mut notes_with_open_tasks = 0usize;
    for note in notes {
        let count = word_count(&note.body);
        words += count;
        characters += note.body.chars().count();
        per_note_words.push((note.title.clone(), note.path.clone(), count));
        if note.truncated {
            truncated_notes += 1;
        }
        headings += note.headings.len();
        let c = content_counts(&note.body);
        if c.tasks_open > 0 {
            notes_with_open_tasks += 1;
        }
        content.code_blocks += c.code_blocks;
        content.mermaid_blocks += c.mermaid_blocks;
        content.images += c.images;
        content.tables += c.tables;
        content.tasks_open += c.tasks_open;
        content.tasks_done += c.tasks_done;
    }
    let mut longest = per_note_words.clone();
    longest.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| crate::vault_index::cmp_lower(&a.0, &b.0))
    });
    let mut shortest: Vec<_> = per_note_words
        .iter()
        .filter(|(_, _, w)| *w > 0)
        .cloned()
        .collect();
    shortest.sort_by(|a, b| {
        a.2.cmp(&b.2)
            .then_with(|| crate::vault_index::cmp_lower(&a.0, &b.0))
    });
    shortest.truncate(5);
    longest.truncate(5);

    let mut sorted_words: Vec<usize> = per_note_words.iter().map(|(_, _, w)| *w).collect();
    sorted_words.sort_unstable();
    let median_words = sorted_words
        .get(sorted_words.len() / 2)
        .copied()
        .unwrap_or(0);
    let hist_buckets: [(&str, usize, usize); 7] = [
        ("0", 0, 0),
        ("1–99", 1, 99),
        ("100–499", 100, 499),
        ("500–999", 500, 999),
        ("1k–2.4k", 1000, 2499),
        ("2.5k–4.9k", 2500, 4999),
        ("5k+", 5000, usize::MAX),
    ];
    let words_hist: Vec<(String, usize)> = hist_buckets
        .iter()
        .map(|(label, lo, hi)| {
            (
                label.to_string(),
                sorted_words.iter().filter(|w| *w >= lo && *w <= hi).count(),
            )
        })
        .collect();

    // Folders (distinct parents + top-level distribution).
    let mut folder_set: HashSet<PathBuf> = HashSet::new();
    let mut top_folders_map: HashMap<String, usize> = HashMap::new();
    for note in notes {
        if let Some(parent) = note.path.parent() {
            folder_set.insert(parent.to_path_buf());
        }
        let top = root
            .and_then(|r| note.path.strip_prefix(r).ok())
            .and_then(|rel| {
                let mut parts = rel.components();
                match (parts.next(), parts.next()) {
                    (Some(first), Some(_)) => {
                        Some(first.as_os_str().to_string_lossy().into_owned())
                    }
                    _ => None,
                }
            })
            .unwrap_or_else(|| "(vault root)".to_string());
        *top_folders_map.entry(top).or_default() += 1;
    }
    let mut top_folders: Vec<(String, usize)> = top_folders_map.into_iter().collect();
    top_folders.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| crate::vault_index::cmp_lower(&a.0, &b.0))
    });
    top_folders.truncate(8);

    // Attachments by kind + largest.
    let mut type_map: HashMap<&'static str, (usize, u64)> = HashMap::new();
    for (path, size) in attachments {
        let entry = type_map.entry(attachment_kind(path)).or_default();
        entry.0 += 1;
        entry.1 += size;
    }
    let mut attachment_types: Vec<(String, usize, u64)> = type_map
        .into_iter()
        .map(|(k, (c, b))| (k.to_string(), c, b))
        .collect();
    attachment_types.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.1.cmp(&a.1)));
    let mut largest_attachments: Vec<(String, PathBuf, u64)> = attachments
        .iter()
        .map(|(p, s)| {
            (
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                p.clone(),
                *s,
            )
        })
        .collect();
    largest_attachments.sort_by_key(|a| std::cmp::Reverse(a.2));
    largest_attachments.truncate(8);

    // Tags.
    let tag_tree = crate::tags::aggregate(notes.iter().map(|note| note.tags.as_slice()));
    let mut top_tags: Vec<(String, usize)> = Vec::new();
    fn collect(nodes: &[crate::tags::TagNode], out: &mut Vec<(String, usize)>) {
        for node in nodes {
            out.push((node.path.clone(), node.count));
            collect(&node.children, out);
        }
    }
    collect(&tag_tree, &mut top_tags);
    let distinct_tags = top_tags.len();
    top_tags.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| crate::vault_index::cmp_lower(&a.0, &b.0))
    });
    top_tags.truncate(12);
    let untagged = notes.iter().filter(|n| n.tags.is_empty()).count();
    let mut pair_map: HashMap<(String, String), usize> = HashMap::new();
    for note in notes {
        let mut tags: Vec<String> = note.tags.iter().map(|t| t.to_lowercase()).collect();
        tags.sort();
        tags.dedup();
        for i in 0..tags.len() {
            for j in (i + 1)..tags.len() {
                *pair_map
                    .entry((tags[i].clone(), tags[j].clone()))
                    .or_default() += 1;
            }
        }
    }
    let mut tag_pairs: Vec<(String, String, usize)> =
        pair_map.into_iter().map(|((a, b), c)| (a, b, c)).collect();
    tag_pairs.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    tag_pairs.retain(|(_, _, c)| *c > 1);
    tag_pairs.truncate(8);

    // Properties.
    let summaries = property_summaries(notes.iter().map(|note| {
        (
            note.path.as_path(),
            note.title.as_str(),
            crate::properties::parse(note.frontmatter.as_deref()),
        )
    }));
    let property_usage: Vec<(String, usize)> = summaries
        .iter()
        .take(12)
        .map(|s| (s.key.clone(), s.count))
        .collect();
    let notes_with_properties = notes
        .iter()
        .filter(|n| !crate::properties::parse(n.frontmatter.as_deref()).is_empty())
        .count();

    // Activity from mtimes (local-shifted).
    let mtime_list: Vec<i64> = notes
        .iter()
        .filter_map(|note| meta.get(&note.path).and_then(|m| m.modified))
        .collect();
    let modified_last_7_days = mtime_list
        .iter()
        .filter(|&&t| now_epoch - t <= 7 * 86_400 && t <= now_epoch + 86_400)
        .count();
    let modified_last_30_days = mtime_list
        .iter()
        .filter(|&&t| now_epoch - t <= 30 * 86_400 && t <= now_epoch + 86_400)
        .count();
    let local = |t: i64| t + tz_offset_secs;
    let today = local(now_epoch).div_euclid(86_400);
    let mut heatmap = vec![0usize; 364];
    let heat_start = today - 363;
    let mut weekday = [0usize; 7];
    let mut hour = [0usize; 24];
    let mut active_days: HashSet<i64> = HashSet::new();
    for &t in &mtime_list {
        let lt = local(t);
        let day = lt.div_euclid(86_400);
        if day >= heat_start && day <= today {
            heatmap[(day - heat_start) as usize] += 1;
        }
        if day <= today {
            active_days.insert(day);
            // Epoch day 0 (1970-01-01) was a Thursday; Mon=0.
            weekday[((day + 3).rem_euclid(7)) as usize] += 1;
            hour[(lt.rem_euclid(86_400) / 3600) as usize] += 1;
        }
    }
    let (current_streak, longest_streak) = streaks(&active_days, today);
    let active_days_30 = active_days.iter().filter(|d| today - **d < 30).count();
    let active_days_90 = active_days.iter().filter(|d| today - **d < 90).count();

    // Monthly modified vs created, contiguous last 12 months.
    let (now_year, now_month) = year_month(local(now_epoch));
    let mut monthly = Vec::new();
    let mut cumulative_base = 0usize;
    for back in (0..12i64).rev() {
        let total_months = now_year * 12 + (now_month as i64 - 1) - back;
        let (year, month) = (
            total_months.div_euclid(12),
            (total_months.rem_euclid(12) + 1) as u32,
        );
        let modified = mtime_list
            .iter()
            .filter(|&&t| year_month(local(t)) == (year, month))
            .count();
        let created = notes
            .iter()
            .filter_map(|n| meta.get(&n.path).and_then(|m| m.created))
            .filter(|&t| year_month(local(t)) == (year, month))
            .count();
        if back == 11 {
            cumulative_base = mtime_list
                .iter()
                .filter(|&&t| {
                    let (y, m) = year_month(local(t));
                    y * 12 + m as i64 - 1 < total_months
                })
                .count();
        }
        cumulative_base += modified;
        monthly.push(MonthActivity {
            label: format!("{year}-{month:02}"),
            modified,
            created,
            cumulative: cumulative_base,
        });
    }

    let mut recent: Vec<(i64, String, PathBuf)> = notes
        .iter()
        .filter_map(|n| {
            meta.get(&n.path)
                .and_then(|m| m.modified)
                .map(|t| (t, n.title.clone(), n.path.clone()))
        })
        .collect();
    recent.sort_by_key(|a| std::cmp::Reverse(a.0));
    let recently_modified: Vec<NoteRow> = recent
        .into_iter()
        .take(8)
        .map(|(t, title, path)| {
            let days = ((now_epoch - t).max(0)) / 86_400;
            let detail = match days {
                0 => "today".to_string(),
                1 => "yesterday".to_string(),
                d => format!("{d}d ago"),
            };
            (title, path, detail)
        })
        .collect();

    // Links.
    let title_of: HashMap<&Path, &str> = notes
        .iter()
        .map(|n| (n.path.as_path(), n.title.as_str()))
        .collect();
    let ranked = |map: &HashMap<PathBuf, usize>, unit: &str| -> Vec<NoteRow> {
        let mut rows: Vec<NoteRow> = map
            .iter()
            .filter(|(_, c)| **c > 0)
            .map(|(path, count)| {
                (
                    title_of
                        .get(path.as_path())
                        .copied()
                        .unwrap_or("")
                        .to_string(),
                    path.clone(),
                    format!("{count} {unit}"),
                )
            })
            .collect();
        rows.sort_by(|a, b| {
            let ca: usize =
                a.2.split(' ')
                    .next()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
            let cb: usize =
                b.2.split(' ')
                    .next()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
            cb.cmp(&ca)
                .then_with(|| crate::vault_index::cmp_lower(&a.0, &b.0))
        });
        rows.truncate(8);
        rows
    };
    let link_buckets: [(&str, usize, usize); 6] = [
        ("0", 0, 0),
        ("1", 1, 1),
        ("2–3", 2, 3),
        ("4–6", 4, 6),
        ("7–10", 7, 10),
        ("11+", 11, usize::MAX),
    ];
    let link_hist: Vec<(String, usize)> = link_buckets
        .iter()
        .map(|(label, lo, hi)| {
            (
                label.to_string(),
                notes
                    .iter()
                    .filter(|n| {
                        let total = reports.incoming.get(&n.path).copied().unwrap_or(0)
                            + reports.outgoing.get(&n.path).copied().unwrap_or(0);
                        total >= *lo && total <= *hi
                    })
                    .count(),
            )
        })
        .collect();

    // Health.
    let words_of: HashMap<&Path, usize> = per_note_words
        .iter()
        .map(|(_, p, w)| (p.as_path(), *w))
        .collect();
    let mut empty_notes: Vec<NoteRow> = notes
        .iter()
        .filter(|n| words_of.get(n.path.as_path()).copied().unwrap_or(0) == 0)
        .map(|n| (n.title.clone(), n.path.clone(), "empty".to_string()))
        .collect();
    empty_notes.sort_by(|a, b| crate::vault_index::cmp_lower(&a.0, &b.0));
    let mut stub_notes: Vec<NoteRow> = notes
        .iter()
        .filter(|n| {
            let w = words_of.get(n.path.as_path()).copied().unwrap_or(0);
            (1..50).contains(&w)
        })
        .map(|n| {
            (
                n.title.clone(),
                n.path.clone(),
                format!(
                    "{} words",
                    words_of.get(n.path.as_path()).copied().unwrap_or(0)
                ),
            )
        })
        .collect();
    stub_notes.sort_by(|a, b| crate::vault_index::cmp_lower(&a.0, &b.0));
    let stale = |days: i64| -> Vec<NoteRow> {
        let mut rows: Vec<(i64, NoteRow)> = notes
            .iter()
            .filter_map(|n| {
                let t = meta.get(&n.path).and_then(|m| m.modified)?;
                (now_epoch - t > days * 86_400).then(|| {
                    (
                        t,
                        (
                            n.title.clone(),
                            n.path.clone(),
                            format!("{}d ago", (now_epoch - t) / 86_400),
                        ),
                    )
                })
            })
            .collect();
        rows.sort_by_key(|(t, _)| *t);
        rows.into_iter().map(|(_, row)| row).collect()
    };
    let stale_90 = stale(90).len();
    let mut stale_180 = stale(180);
    stale_180.truncate(10);
    let duplicates: Vec<NoteRow> = reports
        .duplicates
        .iter()
        .flat_map(|(title, group)| {
            group.iter().map(move |(path, _)| {
                (
                    title.clone(),
                    path.clone(),
                    path.parent()
                        .and_then(|p| p.file_name())
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                )
            })
        })
        .take(12)
        .collect();

    VaultStats {
        notes: notes.len(),
        words,
        characters,
        links: reports.links_checked,
        broken_links: reports.broken.len(),
        distinct_tags,
        tag_assignments: notes.iter().map(|note| note.tags.len()).sum(),
        distinct_properties: summaries.len(),
        attachments: attachments.len(),
        average_words: if notes.is_empty() {
            0
        } else {
            words / notes.len()
        },
        longest,
        top_tags,
        growth: growth_buckets(&mtime_list, 24),
        modified_last_7_days,
        modified_last_30_days,
        truncated_notes,
        folders: folder_set.len(),
        notes_bytes: meta.values().map(|m| m.size).sum(),
        attachments_bytes: attachments.iter().map(|(_, s)| *s).sum(),
        attachment_types,
        largest_attachments,
        words_hist,
        top_folders,
        median_words,
        reading_minutes: words / 200,
        monthly,
        heatmap,
        heatmap_start_weekday: ((heat_start + 3).rem_euclid(7)) as usize,
        weekday,
        hour,
        active_days_30,
        active_days_90,
        current_streak,
        longest_streak,
        shortest,
        recently_modified,
        headings,
        code_blocks: content.code_blocks,
        mermaid_blocks: content.mermaid_blocks,
        images: content.images,
        tables: content.tables,
        tasks_open: content.tasks_open,
        tasks_done: content.tasks_done,
        notes_with_open_tasks,
        external_links: reports.external_links,
        attachment_links: reports.attachment_links,
        avg_links_x10: if notes.is_empty() {
            0
        } else {
            reports.links_checked * 10 / notes.len()
        },
        hubs: ranked(&reports.incoming, "in"),
        linkers: ranked(&reports.outgoing, "out"),
        orphans: reports
            .orphans
            .iter()
            .take(12)
            .map(|(p, t)| (t.clone(), p.clone(), "no links".to_string()))
            .collect(),
        dead_ends: reports
            .dead_ends
            .iter()
            .take(12)
            .map(|(p, t)| (t.clone(), p.clone(), "no outgoing".to_string()))
            .collect(),
        broken: reports
            .broken
            .iter()
            .take(12)
            .map(|b| {
                (
                    b.source_title.clone(),
                    b.source.clone(),
                    format!("→ {}", b.target),
                )
            })
            .collect(),
        link_hist,
        untagged,
        tag_pairs,
        property_usage,
        notes_with_properties,
        notes_without_properties: notes.len() - notes_with_properties,
        empty_notes,
        stub_notes,
        duplicate_groups: reports.duplicates.len(),
        duplicates,
        stale_90,
        stale_180,
    }
}

// ---- tag rename / merge -------------------------------------------------------

/// Validate a tag the user typed for a rename: optional leading `#`,
/// `/`-nested segments of letters/digits/`_`/`-`, at least one
/// letter or underscore overall (the index's tag rule). Returns the
/// normalised tag without `#`.
pub(crate) fn validate_tag(raw: &str) -> Result<String, String> {
    let tag = raw.trim().trim_start_matches('#').trim();
    if tag.is_empty() {
        return Err("Enter a tag name".to_string());
    }
    for segment in tag.split('/') {
        if segment.is_empty() {
            return Err("Tag segments cannot be empty".to_string());
        }
        if !segment
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
        {
            return Err(format!(
                "'{segment}' has characters a tag cannot contain (letters, digits, _ and - only)"
            ));
        }
    }
    if !tag.chars().any(|c| c.is_alphabetic() || c == '_') {
        return Err("A tag needs at least one letter".to_string());
    }
    Ok(tag.to_string())
}

/// Does `tag` equal `old` or nest under it (case-insensitive)?
fn tag_matches(tag: &str, old_lower: &str) -> Option<String> {
    // Returns the suffix to keep (`/sub/…`), or "" for an exact match.
    let lower = tag.to_lowercase();
    if lower == old_lower {
        return Some(String::new());
    }
    let rest = lower.strip_prefix(old_lower)?;
    if rest.starts_with('/') {
        // Preserve the suffix's original casing.
        Some(tag[old_lower.len()..].to_string())
    } else {
        None
    }
}

/// Rewrite one frontmatter tag token (`work`, `#work`, `"work"`,
/// `'#work/sub'`), preserving quotes and a leading `#`.
fn rewrite_tag_token(token: &str, old_lower: &str, new_tag: &str) -> Option<String> {
    let trimmed = token.trim();
    let (quote, inner) = match trimmed.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        Some(inner) => ("\"", inner),
        None => match trimmed
            .strip_prefix('\'')
            .and_then(|t| t.strip_suffix('\''))
        {
            Some(inner) => ("'", inner),
            None => ("", trimmed),
        },
    };
    let (hash, bare) = match inner.strip_prefix('#') {
        Some(bare) => ("#", bare),
        None => ("", inner),
    };
    let suffix = tag_matches(bare.trim(), old_lower)?;
    Some(format!("{quote}{hash}{new_tag}{suffix}{quote}"))
}

/// Rewrite the `tags:`/`tag:` entries of a frontmatter block.
/// Returns (new block, replacements). Handles flow lists, scalars
/// and block lists; merging deduplicates the resulting list so a
/// note carrying both tags ends up carrying the merged tag once.
fn rewrite_frontmatter_tags(block: &str, old_lower: &str, new_tag: &str) -> (String, usize) {
    let mut out_lines: Vec<String> = Vec::new();
    let mut replacements = 0usize;
    // Block-list state: inside a top-level tags: key, collecting its
    // `- item` lines so duplicates created by a merge can be dropped.
    let mut in_tags_block = false;
    let mut seen_items: HashSet<String> = HashSet::new();

    for line in block.lines() {
        let trimmed = line.trim();
        let is_top_level =
            !line.starts_with([' ', '\t']) && trimmed.contains(':') && !trimmed.starts_with("- ");
        if is_top_level {
            let (key, value) = trimmed.split_once(':').unwrap_or((trimmed, ""));
            let key_lower = key.trim().to_ascii_lowercase();
            in_tags_block = key_lower == "tags" || key_lower == "tag";
            seen_items.clear();
            if in_tags_block {
                let value = value.trim();
                if value.is_empty() {
                    out_lines.push(line.to_string());
                    continue;
                }
                if let Some(inner) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                    let mut items: Vec<String> = Vec::new();
                    let mut seen: HashSet<String> = HashSet::new();
                    for item in inner.split(',') {
                        let item = item.trim();
                        if item.is_empty() {
                            continue;
                        }
                        let rewritten = rewrite_tag_token(item, old_lower, new_tag);
                        if rewritten.is_some() {
                            replacements += 1;
                        }
                        let item = rewritten.unwrap_or_else(|| item.to_string());
                        let dedupe_key = item
                            .trim_matches(['"', '\''])
                            .trim_start_matches('#')
                            .to_lowercase();
                        if seen.insert(dedupe_key) {
                            items.push(item);
                        }
                    }
                    let indent_len = line.len() - line.trim_start().len();
                    out_lines.push(format!(
                        "{}{}: [{}]",
                        &line[..indent_len],
                        key.trim(),
                        items.join(", ")
                    ));
                    continue;
                }
                // Scalar: `tags: work` (possibly quoted).
                if let Some(rewritten) = rewrite_tag_token(value, old_lower, new_tag) {
                    replacements += 1;
                    let indent_len = line.len() - line.trim_start().len();
                    out_lines.push(format!(
                        "{}{}: {}",
                        &line[..indent_len],
                        key.trim(),
                        rewritten
                    ));
                    continue;
                }
            }
            out_lines.push(line.to_string());
            continue;
        }
        if in_tags_block && trimmed.starts_with("- ") {
            let item = trimmed[2..].trim();
            let rewritten = rewrite_tag_token(item, old_lower, new_tag);
            if rewritten.is_some() {
                replacements += 1;
            }
            let item = rewritten.unwrap_or_else(|| item.to_string());
            let dedupe_key = item
                .trim_matches(['"', '\''])
                .trim_start_matches('#')
                .to_lowercase();
            if !seen_items.insert(dedupe_key) {
                // Merge created a duplicate: drop this line.
                continue;
            }
            let indent_len = line.len() - line.trim_start().len();
            out_lines.push(format!("{}- {}", &line[..indent_len], item));
            continue;
        }
        if !trimmed.is_empty() && !line.starts_with([' ', '\t']) {
            in_tags_block = false;
        }
        out_lines.push(line.to_string());
    }
    let mut out = out_lines.join("\n");
    if block.ends_with('\n') {
        out.push('\n');
    }
    (out, replacements)
}

/// Rewrite inline `#tags` in one body line, skipping inline code
/// spans. The tag pattern is the index's (`extract_tags`): `#` at
/// line start or after whitespace/`(`/`[`/quote, tag characters,
/// trailing `-`/`/` not part of the tag.
fn rewrite_inline_tags(line: &str, old_lower: &str, new_tag: &str) -> (String, usize) {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut replacements = 0usize;
    let mut i = 0usize;
    let mut copied_up_to = 0usize;
    while i < bytes.len() {
        // Skip inline code spans wholesale.
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let mut j = i + run;
            let mut closed = None;
            while j < bytes.len() {
                if bytes[j] == b'`' {
                    let close_run = bytes[j..].iter().take_while(|&&b| b == b'`').count();
                    if close_run == run {
                        closed = Some(j + close_run);
                        break;
                    }
                    j += close_run;
                } else {
                    j += 1;
                }
            }
            i = closed.unwrap_or(i + run);
            continue;
        }
        if bytes[i] != b'#' {
            i += 1;
            continue;
        }
        let preceded_ok =
            i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'(' | b'[' | b'"' | b'\'');
        if !preceded_ok {
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut end = start;
        for (offset, c) in line[start..].char_indices() {
            if c.is_alphanumeric() || matches!(c, '_' | '-' | '/') {
                end = start + offset + c.len_utf8();
            } else {
                break;
            }
        }
        let raw_tag = &line[start..end];
        let core = raw_tag.trim_matches(['-', '/']);
        let core_end =
            start + (raw_tag.len() - raw_tag.trim_start_matches(['-', '/']).len()) + core.len();
        if !core.is_empty()
            && core.chars().any(|c| c.is_alphabetic() || c == '_')
            && let Some(suffix) = tag_matches(core, old_lower)
        {
            out.push_str(&line[copied_up_to..start]);
            out.push_str(new_tag);
            out.push_str(&suffix);
            copied_up_to = core_end;
            replacements += 1;
        }
        i = end.max(i + 1);
    }
    if replacements == 0 {
        return (line.to_string(), 0);
    }
    out.push_str(&line[copied_up_to..]);
    (out, replacements)
}

/// Rewrite every occurrence of tag `old` (and its nested children)
/// to `new_tag` in a note's full contents: frontmatter `tags:` plus
/// inline `#tags`, never inside fenced or inline code. Returns the
/// new contents and replacement count, or `None` when nothing
/// matched. Renaming onto an existing tag is a merge: frontmatter
/// lists deduplicate; inline duplicates are left as written (two
/// `#merged` in prose is harmless and rewriting prose away would
/// surprise).
pub(crate) fn rewrite_tag(contents: &str, old: &str, new_tag: &str) -> Option<(String, usize)> {
    let old_lower = old.trim().trim_start_matches('#').to_lowercase();
    if old_lower.is_empty() || old_lower == new_tag.to_lowercase() {
        return None;
    }
    let (frontmatter, body) = frontmatter::split(contents);
    let mut total = 0usize;
    let new_frontmatter = frontmatter.map(|block| {
        let (rewritten, count) = rewrite_frontmatter_tags(&block, &old_lower, new_tag);
        total += count;
        rewritten
    });

    let mut out_lines: Vec<String> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for raw_line in body.split('\n') {
        let (line, cr) = match raw_line.strip_suffix('\r') {
            Some(line) => (line, "\r"),
            None => (raw_line, ""),
        };
        let trimmed = line.trim_start();
        let fence_run = trimmed
            .chars()
            .next()
            .filter(|c| *c == '`' || *c == '~')
            .map(|c| (c, trimmed.chars().take_while(|ch| *ch == c).count()))
            .filter(|(_, count)| *count >= 3);
        match fence {
            Some((marker, len)) => {
                if let Some((c, count)) = fence_run
                    && c == marker
                    && count >= len
                {
                    fence = None;
                }
                out_lines.push(raw_line.to_string());
                continue;
            }
            None => {
                if let Some(run) = fence_run {
                    fence = Some(run);
                    out_lines.push(raw_line.to_string());
                    continue;
                }
            }
        }
        let (rewritten, count) = rewrite_inline_tags(line, &old_lower, new_tag);
        total += count;
        out_lines.push(format!("{rewritten}{cr}"));
    }
    if total == 0 {
        return None;
    }
    let new_body = out_lines.join("\n");
    Some((
        frontmatter::join(new_frontmatter.as_deref(), &new_body),
        total,
    ))
}

/// Count what a rename would change in one note's contents, without
/// keeping the result (the dialog's live preview).
pub(crate) fn preview_tag_rewrite(contents: &str, old: &str, new_tag: &str) -> usize {
    rewrite_tag(contents, old, new_tag).map_or(0, |(_, count)| count)
}

// ---- note composer --------------------------------------------------------------

/// A filesystem-safe note title from arbitrary text: path/markdown
/// metacharacters dropped, whitespace collapsed, length capped.
pub(crate) fn sanitize_title(raw: &str) -> String {
    let mut title = String::new();
    for c in raw.chars() {
        match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#' | '^' | '[' | ']' => {
                title.push(' ')
            }
            c if c.is_control() => title.push(' '),
            c => title.push(c),
        }
    }
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let title: String = title.chars().take(80).collect();
    title.trim().trim_matches('.').trim().to_string()
}

/// Title for an extracted selection: its first heading, else its
/// first non-empty line (markdown markers stripped), else fallback.
pub(crate) fn extract_title(selection: &str, fallback: &str) -> String {
    for line in selection.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let text = trimmed
            .trim_start_matches('#')
            .trim()
            .trim_start_matches(['-', '*', '>', ' '])
            .trim();
        let title = sanitize_title(text);
        if !title.is_empty() {
            return title;
        }
    }
    sanitize_title(fallback)
}

/// Body for the extracted note: the selection verbatim under a
/// heading, unless it already starts with a heading.
pub(crate) fn extracted_note_body(title: &str, selection: &str) -> String {
    let selection = selection.trim();
    if selection.starts_with('#') {
        format!("{selection}\n")
    } else {
        format!("# {title}\n\n{selection}\n")
    }
}

/// Replace `body[start..end]` with a wikilink to `title` — what the
/// source note keeps after extraction. Offsets are clamped to char
/// boundaries by the caller having taken them from the document.
pub(crate) fn body_with_link_left(body: &str, start: usize, end: usize, title: &str) -> String {
    let start = start.min(body.len());
    let end = end.clamp(start, body.len());
    let mut out = String::with_capacity(body.len() + title.len() + 4);
    out.push_str(&body[..start]);
    out.push_str("[[");
    out.push_str(title);
    out.push_str("]]");
    out.push_str(&body[end..]);
    out
}

/// One section of a split: heading title and the section's full
/// markdown (heading line included).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SplitSection {
    pub(crate) title: String,
    pub(crate) body: String,
}

/// A heading-aware split plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SplitPlan {
    pub(crate) level: u8,
    /// Everything before the first split heading (kept in the
    /// original note, above the links to the new notes).
    pub(crate) preamble: String,
    pub(crate) sections: Vec<SplitSection>,
}

/// Plan splitting `body` at its headings: the shallowest level
/// below H1 with at least two headings wins (H2 preferred, then
/// H3…). Fenced code is never split. `None` when no level has two
/// or more headings — splitting into one note is not a split.
pub(crate) fn plan_split(body: &str) -> Option<SplitPlan> {
    // (byte offset of line start, level, title)
    let mut headings: Vec<(usize, u8, String)> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut offset = 0usize;
    for line in body.split_inclusive('\n') {
        let text = line.trim_end_matches(['\n', '\r']);
        let trimmed = text.trim_start();
        let fence_run = trimmed
            .chars()
            .next()
            .filter(|c| *c == '`' || *c == '~')
            .map(|c| (c, trimmed.chars().take_while(|ch| *ch == c).count()))
            .filter(|(_, count)| *count >= 3);
        match fence {
            Some((marker, len)) => {
                if let Some((c, count)) = fence_run
                    && c == marker
                    && count >= len
                {
                    fence = None;
                }
            }
            None => {
                if let Some(run) = fence_run {
                    fence = Some(run);
                } else if text.len() - trimmed.len() <= 3 {
                    let level = trimmed.chars().take_while(|c| *c == '#').count();
                    if (2..=6).contains(&level) {
                        let rest = &trimmed[level..];
                        if rest.starts_with([' ', '\t']) {
                            let title = rest.trim().trim_end_matches('#').trim();
                            if !title.is_empty() {
                                headings.push((offset, level as u8, title.to_string()));
                            }
                        }
                    }
                }
            }
        }
        offset += line.len();
    }
    let level = (2..=6u8).find(|level| headings.iter().filter(|h| h.1 == *level).count() >= 2)?;
    let starts: Vec<&(usize, u8, String)> = headings.iter().filter(|h| h.1 == level).collect();
    let preamble = body[..starts[0].0].trim_end().to_string();
    let mut sections = Vec::new();
    for (index, (start, _, title)) in starts.iter().enumerate() {
        let end = starts
            .get(index + 1)
            .map(|(next, _, _)| *next)
            .unwrap_or(body.len());
        let section_body = body[*start..end].trim_end().to_string();
        sections.push(SplitSection {
            title: sanitize_title(title),
            body: format!("{section_body}\n"),
        });
    }
    // A section whose title sanitises away cannot become a file.
    if sections.iter().any(|section| section.title.is_empty()) {
        return None;
    }
    Some(SplitPlan {
        level,
        preamble,
        sections,
    })
}

/// What the original note becomes after a split: its preamble plus
/// a link list to the new section notes.
pub(crate) fn split_index_body(preamble: &str, created_titles: &[String]) -> String {
    let mut out = String::new();
    if !preamble.trim().is_empty() {
        out.push_str(preamble.trim_end());
        out.push_str("\n\n");
    }
    for title in created_titles {
        out.push_str(&format!("- [[{title}]]\n"));
    }
    out
}

// ---- random note ------------------------------------------------------------------

/// Pick an index in `0..len` from `seed`, avoiding `exclude` when
/// there is any other choice. Xorshift64 — no RNG dependency for
/// one dice roll; the caller seeds from the clock.
pub(crate) fn pick_random(seed: u64, len: usize, exclude: Option<usize>) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let mut state = seed | 1;
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    let mut pick = (state % len as u64) as usize;
    if len > 1 && Some(pick) == exclude {
        pick = (pick + 1) % len;
    }
    Some(pick)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexed(path: &str, title: &str, contents: &str) -> IndexedNote {
        IndexedNote::parse(PathBuf::from(path), title.to_string(), contents)
    }

    fn fixture() -> Vec<IndexedNote> {
        vec![
            indexed(
                "/vault/Alpha.md",
                "Alpha",
                "---\nstatus: active\ntags: [project/alpha, work]\n---\n# Alpha\nLinks [[Beta]] and [[Missing Note]] and [web](https://example.com). #work\n",
            ),
            indexed("/vault/Beta.md", "Beta", "# Beta\nBack to [[Alpha]].\n"),
            indexed("/vault/Dead.md", "Dead", "# Dead\nNo outgoing links.\n"),
            indexed(
                "/vault/Orphan.md",
                "Orphan",
                "# Orphan\nAlone. [[Orphan]]\n",
            ),
            indexed(
                "/vault/sub/Alpha.md",
                "Alpha",
                "# Alpha two\nLinks [[Dead]] and ![[pic.png]] and ![[gone.png]].\n",
            ),
            indexed(
                "/vault/Gamma.md",
                "Gamma",
                "---\naliases: [G]\nstatus: done\nrating: 5\n---\n# Gamma\nSee [[G]] self alias and [[Beta#Heading]].\n",
            ),
        ]
    }

    #[test]
    fn reports_match_ground_truth() {
        let notes = fixture();
        let refs: Vec<&IndexedNote> = notes.iter().collect();
        let attachments = vec![PathBuf::from("/vault/pic.png")];
        let reports = reports(Some(Path::new("/vault")), &refs, &attachments);

        let orphan_titles: Vec<&str> = reports.orphans.iter().map(|(_, t)| t.as_str()).collect();
        // Orphan links only to itself; Gamma's only resolved link is
        // its own alias plus Beta — wait, Beta counts, so Gamma has
        // outgoing and no incoming: neither orphan nor dead end.
        assert_eq!(orphan_titles, vec!["Orphan"]);
        let dead_titles: Vec<&str> = reports.dead_ends.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(dead_titles, vec!["Dead"]);

        let broken: Vec<(&str, &str)> = reports
            .broken
            .iter()
            .map(|b| (b.source_title.as_str(), b.target.as_str()))
            .collect();
        assert_eq!(
            broken,
            vec![("Alpha", "gone.png"), ("Alpha", "Missing Note")]
        );

        assert_eq!(reports.duplicates.len(), 1);
        assert_eq!(reports.duplicates[0].0, "Alpha");
        assert_eq!(reports.duplicates[0].1.len(), 2);
    }

    #[test]
    fn reports_markdown_lists_rows() {
        let notes = fixture();
        let refs: Vec<&IndexedNote> = notes.iter().collect();
        let reports = reports(Some(Path::new("/vault")), &refs, &[]);
        let md = reports.to_markdown(ReportKind::BrokenLinks, "vault");
        assert!(md.contains("[[Alpha]] → [[Missing Note]]"), "{md}");
        let md = reports.to_markdown(ReportKind::Orphans, "vault");
        assert!(md.contains("- [[Orphan]]"), "{md}");
    }

    #[test]
    fn property_summaries_count_kinds_and_notes() {
        let notes = fixture();
        let summaries = property_summaries(notes.iter().map(|note| {
            (
                note.path.as_path(),
                note.title.as_str(),
                crate::properties::parse(note.frontmatter.as_deref()),
            )
        }));
        let status = summaries
            .iter()
            .find(|s| s.key == "status")
            .expect("status");
        assert_eq!(status.count, 2);
        assert_eq!(status.kinds, vec!["Text"]);
        assert_eq!(status.notes.len(), 2);
        let rating = summaries
            .iter()
            .find(|s| s.key == "rating")
            .expect("rating");
        assert_eq!(rating.count, 1);
        assert_eq!(rating.kinds, vec!["Number"]);
        // Most-used first.
        assert_eq!(summaries[0].key, "status");
    }

    #[test]
    fn stats_counts_and_growth() {
        let notes = fixture();
        let refs: Vec<&IndexedNote> = notes.iter().collect();
        let mut meta = HashMap::new();
        // 2026-01-15 and 2026-03-02 UTC.
        for (path, t) in [
            ("/vault/Alpha.md", 1_768_435_200),
            ("/vault/Beta.md", 1_772_409_600),
        ] {
            meta.insert(
                PathBuf::from(path),
                FileMeta {
                    modified: Some(t),
                    created: Some(t),
                    size: 100,
                },
            );
        }
        let now = 1_772_409_600 + 3 * 86_400;
        let stats = vault_stats(
            Some(Path::new("/vault")),
            &refs,
            &[(PathBuf::from("/vault/pic.png"), 2048)],
            &meta,
            now,
            0,
        );
        assert_eq!(stats.notes, 6);
        assert!(stats.words > 20, "words {}", stats.words);
        assert_eq!(stats.broken_links, 2);
        assert_eq!(stats.distinct_tags, 3); // work, project, project/alpha
        assert_eq!(stats.modified_last_7_days, 1);
        assert_eq!(stats.modified_last_30_days, 1);
        assert_eq!(stats.growth.len(), 2);
        assert_eq!(stats.growth[0].label, "2026-01");
        assert_eq!(stats.growth[1].cumulative, 2);
        assert_eq!(year_month(0), (1970, 1));
        assert_eq!(year_month(1_768_435_200), (2026, 1));
    }

    #[test]
    fn analytics_distributions_heatmap_tasks_health() {
        let notes = [
            indexed(
                "/vault/A.md",
                "A",
                "# A\n- [ ] open\n- [x] done\n[[B]] #work #db\n![[pic.png]]\n| a |\n|---|\n| 1 |\n```rust\ncode\n```\n```mermaid\ngraph TD\n```\nword word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word\n",
            ),
            indexed(
                "/vault/B.md",
                "B",
                "# B\n[[A]] #work #db\nword word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word\n",
            ),
            indexed("/vault/Empty.md", "Empty", ""),
            indexed("/vault/Stub.md", "Stub", "tiny note\n"),
        ];
        let refs: Vec<&IndexedNote> = notes.iter().collect();
        let now = 1_772_409_600; // 2026-03-02 UTC
        let mut meta = HashMap::new();
        for (path, days_ago) in [
            ("/vault/A.md", 0),
            ("/vault/B.md", 1),
            ("/vault/Empty.md", 200),
            ("/vault/Stub.md", 2),
        ] {
            meta.insert(
                PathBuf::from(path),
                FileMeta {
                    modified: Some(now - days_ago * 86_400),
                    created: Some(now - 40 * 86_400),
                    size: 500,
                },
            );
        }
        let stats = vault_stats(
            Some(Path::new("/vault")),
            &refs,
            &[
                (PathBuf::from("/vault/pic.png"), 3000),
                (PathBuf::from("/vault/doc.pdf"), 1000),
            ],
            &meta,
            now,
            0,
        );
        assert_eq!(stats.tasks_open, 1);
        assert_eq!(stats.tasks_done, 1);
        assert_eq!(stats.code_blocks, 2);
        assert_eq!(stats.mermaid_blocks, 1);
        assert_eq!(stats.tables, 1);
        assert_eq!(stats.images, 1);
        assert_eq!(stats.heatmap.len(), 364);
        assert_eq!(stats.heatmap[363], 1); // A modified today
        assert_eq!(stats.current_streak, 3); // today, yesterday, 2d ago
        assert_eq!(stats.active_days_30, 3);
        assert_eq!(stats.monthly.len(), 12);
        assert_eq!(stats.monthly[11].modified, 2); // Mar: A + B (Mar 1)
        assert_eq!(stats.empty_notes.len(), 1);
        assert_eq!(stats.stub_notes.len(), 1);
        assert_eq!(stats.stale_180.len(), 1);
        assert_eq!(stats.untagged, 2);
        assert_eq!(stats.tag_pairs.len(), 1); // work+db twice
        assert_eq!(stats.attachment_types[0].0, "Images");
        assert_eq!(stats.notes_bytes, 2000);
        assert_eq!(stats.words_hist.iter().map(|(_, c)| c).sum::<usize>(), 4);
        assert_eq!(stats.link_hist.iter().map(|(_, c)| c).sum::<usize>(), 4);
        assert_eq!(stats.hubs.len(), 2);
        assert!(stats.median_words > 0);
    }

    #[test]
    fn streaks_math() {
        let active: HashSet<i64> = [10, 11, 12, 20, 21].into_iter().collect();
        assert_eq!(streaks(&active, 12), (3, 3));
        assert_eq!(streaks(&active, 13), (3, 3)); // yesterday still counts
        assert_eq!(streaks(&active, 15), (0, 3));
    }

    #[test]
    fn word_count_ignores_punctuation_tokens() {
        assert_eq!(word_count("# Title\n\n- one two\n---\n[[Link]]\n"), 4);
    }

    #[test]
    fn tag_rewrite_inline_nested_and_code_safe() {
        let contents = "# Note\n#work and #work/project and #Workshop and `#work` code.\n\n```\n#work fenced\n```\nSee [[Other#work]] and https://x.test/#work\n";
        let (out, count) = rewrite_tag(contents, "work", "job").expect("rewrite");
        assert_eq!(count, 2);
        assert!(out.contains("#job and #job/project"), "{out}");
        assert!(out.contains("#Workshop"), "{out}");
        assert!(out.contains("`#work` code"), "{out}");
        assert!(out.contains("#work fenced"), "{out}");
        assert!(out.contains("[[Other#work]]"), "{out}");
    }

    #[test]
    fn tag_rewrite_frontmatter_forms_and_merge_dedupes() {
        let flow = "---\ntags: [work, job, work/sub]\nstatus: active\n---\nBody #work\n";
        let (out, count) = rewrite_tag(flow, "work", "job").expect("flow");
        assert_eq!(count, 3);
        assert!(out.contains("tags: [job, job/sub]"), "{out}");
        assert!(out.contains("status: active"), "{out}");
        assert!(out.contains("Body #job"), "{out}");

        let block = "---\ntags:\n  - work\n  - job\n  - other\n---\nBody\n";
        let (out, count) = rewrite_tag(block, "work", "job").expect("block");
        assert_eq!(count, 1);
        assert_eq!(out.matches("- job").count(), 1, "{out}");
        assert!(out.contains("- other"), "{out}");

        let scalar = "---\ntag: \"#work\"\n---\nBody\n";
        let (out, count) = rewrite_tag(scalar, "work", "job").expect("scalar");
        assert_eq!(count, 1);
        assert!(out.contains("tag: \"#job\""), "{out}");

        // No match / same tag: no rewrite.
        assert!(rewrite_tag("Body #other\n", "work", "job").is_none());
        assert!(rewrite_tag("Body #work\n", "work", "work").is_none());
        assert_eq!(
            preview_tag_rewrite("Body #work #work/x\n", "work", "job"),
            2
        );
    }

    #[test]
    fn validate_tag_rules() {
        assert_eq!(validate_tag("#work/project").expect("ok"), "work/project");
        assert!(validate_tag("").is_err());
        assert!(validate_tag("work//x").is_err());
        assert!(validate_tag("123").is_err());
        assert!(validate_tag("has space").is_err());
    }

    #[test]
    fn composer_extract_and_split() {
        assert_eq!(extract_title("## Deep Dive\ntext", "x"), "Deep Dive");
        assert_eq!(
            extract_title("\n- first line here\n", "x"),
            "first line here"
        );
        assert_eq!(sanitize_title("a/b: c?"), "a b c");
        assert_eq!(
            body_with_link_left("before SELECT after", 7, 13, "New Note"),
            "before [[New Note]] after"
        );
        assert_eq!(extracted_note_body("T", "hello"), "# T\n\nhello\n");

        let body = "# Title\nIntro.\n\n## One\nFirst.\n\n```\n## Not a heading\n```\n\n## Two\nSecond.\n\n### Nested\nDeep.\n";
        let plan = plan_split(body).expect("plan");
        assert_eq!(plan.level, 2);
        assert_eq!(plan.preamble, "# Title\nIntro.");
        assert_eq!(plan.sections.len(), 2);
        assert_eq!(plan.sections[0].title, "One");
        assert!(plan.sections[0].body.contains("## Not a heading"));
        assert!(plan.sections[1].body.contains("### Nested"));
        assert_eq!(
            split_index_body(&plan.preamble, &["One".into(), "Two".into()]),
            "# Title\nIntro.\n\n- [[One]]\n- [[Two]]\n"
        );
        assert!(plan_split("# Only\n\n## Solo\ntext\n").is_none());
    }

    #[test]
    fn random_pick_avoids_current() {
        assert_eq!(pick_random(42, 0, None), None);
        assert_eq!(pick_random(42, 1, Some(0)), Some(0));
        for seed in 0..50u64 {
            let pick = pick_random(seed * 7919 + 1, 5, Some(2)).expect("pick");
            assert_ne!(pick, 2);
            assert!(pick < 5);
        }
    }
}
