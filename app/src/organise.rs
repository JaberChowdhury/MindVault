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

    for note in notes {
        for link in &note.links {
            match classify(link) {
                TargetKind::External | TargetKind::SelfFragment => {}
                TargetKind::Attachment => {
                    links_checked += 1;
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
    /// (title, path, words) of the longest notes, longest first.
    pub(crate) longest: Vec<(String, PathBuf, usize)>,
    /// (tag, notes carrying it or a descendant), most-used first.
    pub(crate) top_tags: Vec<(String, usize)>,
    pub(crate) growth: Vec<GrowthBucket>,
    pub(crate) modified_last_7_days: usize,
    pub(crate) modified_last_30_days: usize,
    /// Notes whose indexed body was truncated at the index cap, so
    /// word counts are a floor, not exact.
    pub(crate) truncated_notes: usize,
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

/// Assemble vault statistics from indexed notes, attachment paths,
/// per-note modification times (epoch seconds, `None` when the file
/// could not be stat'ed) and `now` for the recency windows.
pub(crate) fn vault_stats(
    root: Option<&Path>,
    notes: &[&IndexedNote],
    attachments: &[PathBuf],
    mtimes: &HashMap<PathBuf, i64>,
    now_epoch: i64,
) -> VaultStats {
    let reports = reports(root, notes, attachments);
    let mut words = 0usize;
    let mut characters = 0usize;
    let mut longest: Vec<(String, PathBuf, usize)> = Vec::new();
    let mut truncated_notes = 0usize;
    for note in notes {
        let count = word_count(&note.body);
        words += count;
        characters += note.body.chars().count();
        longest.push((note.title.clone(), note.path.clone(), count));
        if note.truncated {
            truncated_notes += 1;
        }
    }
    longest.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| crate::vault_index::cmp_lower(&a.0, &b.0))
    });
    longest.truncate(5);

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
    top_tags.truncate(8);

    let summaries = property_summaries(notes.iter().map(|note| {
        (
            note.path.as_path(),
            note.title.as_str(),
            crate::properties::parse(note.frontmatter.as_deref()),
        )
    }));

    let mtime_list: Vec<i64> = notes
        .iter()
        .filter_map(|note| mtimes.get(&note.path).copied())
        .collect();
    let modified_last_7_days = mtime_list
        .iter()
        .filter(|&&t| now_epoch - t <= 7 * 86_400 && t <= now_epoch + 86_400)
        .count();
    let modified_last_30_days = mtime_list
        .iter()
        .filter(|&&t| now_epoch - t <= 30 * 86_400 && t <= now_epoch + 86_400)
        .count();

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
        let mut mtimes = HashMap::new();
        // 2026-01-15 and 2026-03-02 UTC.
        mtimes.insert(PathBuf::from("/vault/Alpha.md"), 1_768_435_200);
        mtimes.insert(PathBuf::from("/vault/Beta.md"), 1_772_409_600);
        let now = 1_772_409_600 + 3 * 86_400;
        let stats = vault_stats(
            Some(Path::new("/vault")),
            &refs,
            &[PathBuf::from("/vault/pic.png")],
            &mtimes,
            now,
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
