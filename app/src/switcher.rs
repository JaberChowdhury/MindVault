//! Quick switcher (Ctrl/Cmd+O): Obsidian's "Find or create a note…"
//! modal, over every file in the vault.
//!
//! Bezel-first, same deliberate exception as the command palette (see
//! `commands.rs`): `ui::palette::CommandPalette` takes fixed string
//! items and filters by prefix/substring, so it cannot rank fuzzy
//! matches, expand `note#heading` rows, or show aliases/paths. The
//! overlay here is app-layer: a Bezel `TextField` over rows ranked by
//! the fuzzy scorer below, painted with the theme/stack/icon/tooltip
//! primitives on the palette's scrim shell.
//!
//! Performance: the entry snapshot (titles, vault-relative paths,
//! frontmatter aliases and headings from `vault_index`, attachments)
//! is built once when the switcher opens — never a vault rescan per
//! keystroke. It is rebuilt only if the index revision or the
//! note/attachment counts change while the modal is up (the index
//! build landing, a watcher create). Ranking is a bounded scan over
//! pre-lowercased fields with the result capped at [`MAX_ROWS`], so a
//! 10k-note vault stays responsive per keystroke; heading expansion
//! only walks the best [`MAX_HEADING_NOTES`] note matches.
//!
//! Semantics (Obsidian reference #25): empty query lists recent files
//! first; mixed file types (`.base`, `.canvas`, `.excalidraw.md`,
//! attachments) sit beside notes with vault-relative paths; Enter
//! opens, Ctrl/Cmd+Enter opens in a new tab, Ctrl/Cmd+Alt+Enter opens
//! to the right (split), Shift+Enter creates the typed note. A
//! "Create new note" row also appears when nothing matches exactly,
//! so plain Enter creates a missing note instead of doing nothing.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Context, Entity, Focusable as _, InteractiveElement as _, KeyBinding, Window,
    actions, prelude::*, px,
};
use theme::Theme;
use ui::icons::glyph;
use ui::input::TextField;
use ui::stack;
use ui::tooltip::Tooltip;

use crate::app::NotesApp;

actions!(
    mindvault_switcher,
    [
        SwitcherNext,
        SwitcherPrevious,
        SwitcherConfirm,
        SwitcherConfirmNewTab,
        SwitcherConfirmSplit,
        SwitcherCreate,
        SwitcherDismiss,
        SwitcherPageNext,
        SwitcherPagePrevious,
        SwitcherFirst,
        SwitcherLast,
    ]
);

/// The query field's key context, so Enter/arrows mean switcher things
/// only while the field holds the keyboard.
pub(crate) const SWITCHER_CONTEXT: &str = "MindVaultQuickSwitcher";

/// Rows ranking ever returns (the modal paints a window of these).
pub(crate) const MAX_ROWS: usize = 50;
/// Note matches whose headings are expanded for a `note#heading` query.
const MAX_HEADING_NOTES: usize = 25;
/// Recent files remembered per vault (persisted, write-through).
pub(crate) const MAX_RECENT_FILES: usize = 50;

/// What a switcher entry opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Note(usize),
    Attachment(usize),
}

/// Display kind, for the row icon and badge. Mirrors the explorer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Note,
    Drawing,
    Canvas,
    Base,
    Todo,
    Image,
    Pdf,
    Audio,
    Video,
    Archive,
    Other,
}

impl Kind {
    fn icon(self) -> &'static [u8] {
        match self {
            Kind::Note => glyph::FileText,
            Kind::Drawing => glyph::Pencil,
            Kind::Canvas => glyph::SquareDashed,
            Kind::Base => glyph::Table,
            Kind::Todo => glyph::ListTodo,
            Kind::Image => glyph::FileImage,
            Kind::Pdf => glyph::FileType,
            Kind::Audio => glyph::FileMusic,
            Kind::Video => glyph::FileVideoCamera,
            Kind::Archive => glyph::FileArchive,
            Kind::Other => glyph::File,
        }
    }

    /// Short badge for non-note rows (`BASE`, `CANVAS`, …); notes and
    /// drawings read as themselves, like Obsidian's list.
    fn badge(self) -> Option<&'static str> {
        match self {
            Kind::Note | Kind::Drawing => None,
            Kind::Canvas => Some("CANVAS"),
            Kind::Base => Some("BASE"),
            Kind::Todo => Some("TODO"),
            Kind::Image => Some("IMAGE"),
            Kind::Pdf => Some("PDF"),
            Kind::Audio => Some("AUDIO"),
            Kind::Video => Some("VIDEO"),
            Kind::Archive => Some("ARCHIVE"),
            Kind::Other => Some("FILE"),
        }
    }
}

/// One file in the snapshot. Lowercased copies are precomputed once so
/// per-keystroke ranking never allocates per entry.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub(crate) target: Target,
    pub(crate) kind: Kind,
    /// Display title: note stem (drawings keep `.excalidraw`), file
    /// name with extension for everything else.
    pub(crate) title: String,
    /// Vault-relative path as shown (notes without `.md`, drawings as
    /// `name.excalidraw`, other files with their extension).
    pub(crate) rel_path: String,
    /// Absolute path, for recents; `None` for unsaved in-memory notes.
    pub(crate) path: Option<PathBuf>,
    pub(crate) aliases: Vec<String>,
    pub(crate) headings: Vec<String>,
    /// 0 = most recent; `None` = not in the recent list.
    pub(crate) recent_rank: Option<usize>,
    title_lower: String,
    rel_lower: String,
    aliases_lower: Vec<String>,
    headings_lower: Vec<String>,
}

impl Entry {
    pub(crate) fn new(
        target: Target,
        kind: Kind,
        title: String,
        rel_path: String,
        path: Option<PathBuf>,
        aliases: Vec<String>,
        headings: Vec<String>,
        recent_rank: Option<usize>,
    ) -> Self {
        Self {
            title_lower: title.to_lowercase(),
            rel_lower: rel_path.to_lowercase(),
            aliases_lower: aliases.iter().map(|a| a.to_lowercase()).collect(),
            headings_lower: headings.iter().map(|h| h.to_lowercase()).collect(),
            target,
            kind,
            title,
            rel_path,
            path,
            aliases,
            headings,
            recent_rank,
        }
    }
}

/// One ranked row the modal can paint and Enter can pick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    File {
        entry: usize,
        /// Set when the row is a `note#heading` jump.
        heading: Option<String>,
        /// The alias that matched, when the title itself did not.
        matched_alias: Option<String>,
    },
    /// Create the typed note (no exact match exists).
    Create { name: String },
}

/// A parsed switcher query: the note part and, after the first `#`,
/// the heading part. `#heading` alone searches headings vault-wide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Query {
    pub(crate) note: String,
    pub(crate) heading: Option<String>,
}

pub(crate) fn parse_query(raw: &str) -> Query {
    match raw.split_once('#') {
        Some((note, heading)) => Query {
            note: note.trim().to_string(),
            heading: Some(heading.trim().to_string()),
        },
        None => Query {
            note: raw.trim().to_string(),
            heading: None,
        },
    }
}

/// Fuzzy subsequence score of `query` (already lowercased, may hold
/// several space-separated tokens, each of which must match) against
/// `candidate_lower`. `None` is no match. Rewards exact/prefix/
/// substring hits, word starts and consecutive runs; penalises gaps
/// and long candidates — so `prjplan` finds "Project Plan" and an
/// exact title beats a longer title merely containing the words.
pub(crate) fn fuzzy_score(query_lower: &str, candidate_lower: &str) -> Option<i32> {
    let query = query_lower.trim();
    if query.is_empty() {
        return Some(0);
    }
    let mut total = 0i32;
    for token in query.split_whitespace() {
        total += token_score(token, candidate_lower)?;
    }
    if candidate_lower == query {
        total += 200;
    } else if candidate_lower.starts_with(query) {
        total += 80;
    } else if candidate_lower.contains(query) {
        total += 40;
    }
    // Shorter candidates are the tighter match for the same query.
    total -= (candidate_lower.chars().count() / 6) as i32;
    Some(total)
}

fn token_score(token: &str, candidate_lower: &str) -> Option<i32> {
    let haystack: Vec<char> = candidate_lower.chars().collect();
    let mut score = 0i32;
    let mut at = 0usize;
    let mut previous_match: Option<usize> = None;
    for wanted in token.chars() {
        let mut found = None;
        while at < haystack.len() {
            if haystack[at] == wanted {
                found = Some(at);
                at += 1;
                break;
            }
            at += 1;
        }
        let index = found?;
        score += 10;
        if index == 0
            || matches!(
                haystack[index - 1],
                ' ' | '-' | '_' | '/' | '.' | '(' | '[' | ':'
            )
        {
            score += 24; // word start
        }
        if index > 0 && previous_match == Some(index - 1) {
            score += 12; // consecutive run
        }
        if let Some(previous) = previous_match {
            // Gap between matched characters: small penalty, capped,
            // so scattered matches rank below tight ones.
            let gap = index.saturating_sub(previous + 1) as i32;
            score -= gap.min(10);
        }
        previous_match = Some(index);
    }
    Some(score)
}

/// Score one entry against the note part of a query: title first,
/// then aliases, then the vault-relative path. Returns the score and
/// the alias that won, when an alias (not the title) was the match.
fn entry_score(query_lower: &str, entry: &Entry) -> Option<(i32, Option<String>)> {
    let title = fuzzy_score(query_lower, &entry.title_lower).map(|s| s + 60);
    let mut best: Option<(i32, Option<String>)> = title.map(|s| (s, None));
    for (alias, alias_lower) in entry.aliases.iter().zip(&entry.aliases_lower) {
        if let Some(score) = fuzzy_score(query_lower, alias_lower).map(|s| s + 40)
            && best.as_ref().is_none_or(|(held, _)| score > *held)
        {
            best = Some((score, Some(alias.clone())));
        }
    }
    if let Some(score) = fuzzy_score(query_lower, &entry.rel_lower)
        && best.as_ref().is_none_or(|(held, _)| score > *held)
    {
        best = Some((score, None));
    }
    // A small recency nudge: among near-equal matches the file you
    // opened last week beats the one from last year, but recency
    // never outranks a clearly better textual match.
    if let (Some((score, _)), Some(rank)) = (&mut best, entry.recent_rank) {
        *score += (12usize.saturating_sub(rank)) as i32;
    }
    best
}

/// Whether some entry is an exact title/alias match for `note_lower`,
/// in which case no create row is offered.
fn has_exact_match(note_lower: &str, entries: &[Entry]) -> bool {
    entries.iter().any(|entry| {
        entry.title_lower == note_lower
            || entry.aliases_lower.iter().any(|a| a == note_lower)
            || entry.rel_lower == note_lower
    })
}

/// Rank `entries` for `raw_query`, best first, capped at [`MAX_ROWS`].
///
/// - Empty query: recent files first (most recent first), then the
///   rest alphabetically by vault-relative path.
/// - `note`: fuzzy over title/aliases/path (see [`entry_score`]).
/// - `note#heading`: heading rows of the best-matching notes whose
///   headings fuzzy-match the heading part (empty heading part lists
///   every heading of those notes). `#heading` alone searches
///   headings across the whole vault.
/// - A trailing create row appears when the note part names no exact
///   title/alias and is a creatable note name, so Enter on a missing
///   note creates it (Shift+Enter creates regardless of selection).
pub(crate) fn rank(raw_query: &str, entries: &[Entry]) -> Vec<Row> {
    let query = parse_query(raw_query);
    let note_lower = query.note.to_lowercase();
    let mut rows: Vec<Row> = Vec::new();

    if query.note.is_empty() && query.heading.is_none() {
        let mut order: Vec<usize> = (0..entries.len()).collect();
        order.sort_by(|&a, &b| {
            let (ea, eb) = (&entries[a], &entries[b]);
            match (ea.recent_rank, eb.recent_rank) {
                (Some(ra), Some(rb)) => ra.cmp(&rb),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => ea.rel_lower.cmp(&eb.rel_lower),
            }
        });
        rows.extend(order.into_iter().take(MAX_ROWS).map(|entry| Row::File {
            entry,
            heading: None,
            matched_alias: None,
        }));
        return rows;
    }

    // Note matches, best first (all notes when only `#heading` typed).
    let mut scored: Vec<(i32, usize, Option<String>)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if query.note.is_empty() {
            // Heading-only search: only notes/drawings carry headings.
            if !entry.headings.is_empty() {
                scored.push((0, index, None));
            }
        } else if let Some((score, alias)) = entry_score(&note_lower, entry) {
            scored.push((score, index, alias));
        }
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| entries[a.1].rel_lower.cmp(&entries[b.1].rel_lower))
    });

    match &query.heading {
        None => {
            rows.extend(
                scored
                    .into_iter()
                    .take(MAX_ROWS)
                    .map(|(_, entry, matched_alias)| Row::File {
                        entry,
                        heading: None,
                        matched_alias,
                    }),
            );
        }
        Some(heading_part) => {
            let heading_lower = heading_part.to_lowercase();
            let mut heading_rows: Vec<(i32, usize, usize, String)> = Vec::new();
            for (note_score, entry_index, _) in scored.into_iter().take(MAX_HEADING_NOTES) {
                let entry = &entries[entry_index];
                for (at, (heading, heading_lower_text)) in
                    entry.headings.iter().zip(&entry.headings_lower).enumerate()
                {
                    let score = if heading_lower.is_empty() {
                        Some(0)
                    } else {
                        fuzzy_score(&heading_lower, heading_lower_text)
                    };
                    if let Some(score) = score {
                        // The note match dominates; the heading match
                        // orders headings within/across near notes.
                        heading_rows.push((
                            note_score * 4 + score,
                            entry_index,
                            at,
                            heading.clone(),
                        ));
                    }
                }
            }
            heading_rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
            rows.extend(
                heading_rows
                    .into_iter()
                    .take(MAX_ROWS)
                    .map(|(_, entry, _, heading)| Row::File {
                        entry,
                        heading: Some(heading),
                        matched_alias: None,
                    }),
            );
        }
    }

    // No create row mid-heading-search: `note#heading` is a jump,
    // and Shift+Enter still creates the note part if wanted.
    if query.heading.is_none()
        && !query.note.is_empty()
        && !has_exact_match(&note_lower, entries)
        && let Some(name) = create_name(&query.note)
    {
        rows.truncate(MAX_ROWS - 1);
        rows.push(Row::Create { name });
    }
    rows
}

/// The note name a create action would make from the typed text, or
/// `None` when it cannot name a note inside the vault: empty, an
/// absolute/`..` path, control characters, or a name that is only an
/// extension. Folders in the name (`Projects/New idea`) are kept —
/// creating makes them, as a wikilink create does. A trailing `.md`
/// is stripped.
pub(crate) fn create_name(raw: &str) -> Option<String> {
    let mut name = raw.trim().replace('\\', "/");
    if name.to_lowercase().ends_with(".md") {
        name.truncate(name.len() - 3);
    }
    let name = name.trim().trim_matches('/');
    if name.is_empty() || name.chars().any(|c| c.is_control()) {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in name.split('/') {
        let part = part.trim();
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        parts.push(part);
    }
    let last = parts.last()?;
    if last.trim_matches('.').is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

/// Record `path` at the front of a recent-files list: deduplicated,
/// capped. Pure so the policy is testable without the app.
pub(crate) fn record_recent(recents: &mut Vec<PathBuf>, path: PathBuf) {
    recents.retain(|held| held != &path);
    recents.insert(0, path);
    recents.truncate(MAX_RECENT_FILES);
}

/// Display path for a vault file: vault-relative, notes without
/// `.md`, drawings as `name.excalidraw`, everything else verbatim.
/// Files outside the vault (or no vault) fall back to the file name.
pub(crate) fn display_rel_path(vault: Option<&Path>, path: &Path, kind: Kind) -> String {
    let relative = vault
        .and_then(|vault| path.strip_prefix(vault).ok())
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .filter(|rel| !rel.is_empty())
        .unwrap_or_else(|| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned())
        });
    match kind {
        Kind::Note | Kind::Drawing => relative
            .strip_suffix(".md")
            .or_else(|| relative.strip_suffix(".MD"))
            .unwrap_or(&relative)
            .to_string(),
        Kind::Canvas
        | Kind::Base
        | Kind::Todo
        | Kind::Image
        | Kind::Pdf
        | Kind::Audio
        | Kind::Video
        | Kind::Archive
        | Kind::Other => relative,
    }
}

/// How a confirmed row opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenMode {
    Current,
    NewTab,
    SplitRight,
}

/// The switcher overlay's state: the query field, the active row, and
/// the entry snapshot taken when it opened (see the module docs).
pub(crate) struct SwitcherState {
    pub(crate) query: Entity<TextField>,
    pub(crate) active: usize,
    entries: Vec<Entry>,
    /// What the snapshot was built from: (index revision, notes len,
    /// attachments len). A change while open rebuilds it.
    snapshot_key: Option<(u64, usize, usize)>,
}

impl SwitcherState {
    pub(crate) fn new(cx: &mut Context<NotesApp>) -> Self {
        Self {
            query: cx.new(|cx| {
                TextField::new(cx)
                    .with_placeholder("Find or create a note…")
                    .with_key_context(SWITCHER_CONTEXT)
            }),
            active: 0,
            entries: Vec::new(),
            snapshot_key: None,
        }
    }
}

/// Bind the switcher's navigation/confirm keys, scoped to its query
/// field. Called once from `NotesApp::init`, beside the palette keys.
pub(crate) fn bind(cx: &mut App) {
    let ctx = Some(SWITCHER_CONTEXT);
    let primary_enter = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    let primary_alt_enter = if cfg!(target_os = "macos") {
        "cmd-alt-enter"
    } else {
        "ctrl-alt-enter"
    };
    cx.bind_keys([
        KeyBinding::new("down", SwitcherNext, ctx),
        KeyBinding::new("up", SwitcherPrevious, ctx),
        KeyBinding::new("enter", SwitcherConfirm, ctx),
        KeyBinding::new(primary_enter, SwitcherConfirmNewTab, ctx),
        KeyBinding::new(primary_alt_enter, SwitcherConfirmSplit, ctx),
        // Obsidian's footer also promises ctrl+alt+enter on macOS.
        KeyBinding::new("ctrl-alt-enter", SwitcherConfirmSplit, ctx),
        KeyBinding::new("shift-enter", SwitcherCreate, ctx),
        KeyBinding::new("escape", SwitcherDismiss, ctx),
        KeyBinding::new("ctrl-n", SwitcherNext, ctx),
        KeyBinding::new("ctrl-p", SwitcherPrevious, ctx),
        KeyBinding::new("pagedown", SwitcherPageNext, ctx),
        KeyBinding::new("pageup", SwitcherPagePrevious, ctx),
        KeyBinding::new("home", SwitcherFirst, ctx),
        KeyBinding::new("end", SwitcherLast, ctx),
        // Tab stays in the switcher instead of walking focus out
        // from under the modal.
        KeyBinding::new("tab", SwitcherNext, ctx),
        KeyBinding::new("shift-tab", SwitcherPrevious, ctx),
    ]);
}

/// Footer hint text, platform-aware (reference #25's hint bar).
fn footer_hints() -> String {
    let primary = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!(
        "{primary} ↵ to open in new tab · {primary} alt ↵ to open to the right · shift ↵ to create · # for headings"
    )
}

impl NotesApp {
    /// Open the quick switcher with a fresh query, keyboard in the
    /// field, snapshot taken now.
    pub(crate) fn open_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switcher_open = true;
        self.switcher.active = 0;
        self.switcher.snapshot_key = None;
        self.refresh_switcher_snapshot(cx);
        self.switcher
            .query
            .update(cx, |field, cx| field.set_content("", cx));
        let handle = self.switcher.query.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(crate) fn close_switcher(&mut self, cx: &mut Context<Self>) {
        if self.switcher_open {
            self.switcher_open = false;
            // Focus was in the query field; hand it back or typing
            // goes nowhere after Esc.
            self.refocus_editor();
            cx.notify();
        }
    }

    pub(crate) fn toggle_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.switcher_open {
            self.close_switcher(cx);
        } else {
            self.open_switcher(window, cx);
        }
    }

    /// Rebuild the entry snapshot if what it was built from changed.
    /// Cheap key check per render/confirm; the rebuild itself walks
    /// the in-memory note/attachment lists and the vault index —
    /// never the disk.
    pub(crate) fn refresh_switcher_snapshot(&mut self, _cx: &mut Context<Self>) {
        let key = (
            self.index.revision(),
            self.notes.len(),
            self.attachments.len(),
        );
        if self.switcher.snapshot_key == Some(key) {
            return;
        }
        self.switcher.snapshot_key = Some(key);
        // Recent order: files opened through the switcher (persisted),
        // then this session's visit history and open tabs.
        let mut recent_paths: Vec<PathBuf> = Vec::new();
        for path in self
            .recent_files
            .iter()
            .cloned()
            .chain(self.switcher_recent_paths())
        {
            if !recent_paths.contains(&path) {
                recent_paths.push(path);
            }
        }
        let recent_rank = |path: Option<&Path>| {
            path.and_then(|path| recent_paths.iter().position(|held| held == path))
        };
        let vault = self.vault_path.as_deref();
        let mut entries: Vec<Entry> = Vec::with_capacity(self.notes.len() + self.attachments.len());
        for (index, note) in self.notes.iter().enumerate() {
            let kind = match &note.path {
                Some(path) if crate::excalidraw::is_drawing_path(path) => Kind::Drawing,
                _ => Kind::Note,
            };
            // Aliases/headings come from the vault index; while it is
            // still building, fall back to what the note itself holds
            // (frontmatter is kept verbatim, loaded bodies scan).
            let indexed = note.path.as_deref().and_then(|path| self.index.get(path));
            let (aliases, headings) = match indexed {
                Some(indexed) => (
                    indexed.aliases.clone(),
                    indexed
                        .headings
                        .iter()
                        .map(|(_, text)| text.clone())
                        .collect(),
                ),
                None => {
                    let aliases = note
                        .frontmatter
                        .as_deref()
                        .map(|raw| crate::vault_index::parse_frontmatter_fields(raw).1)
                        .unwrap_or_default();
                    let headings = crate::vault_index::extract_headings(
                        &note.source.lines().collect::<Vec<_>>(),
                    )
                    .into_iter()
                    .map(|(_, text)| text)
                    .collect();
                    (aliases, headings)
                }
            };
            let rel_path = match &note.path {
                Some(path) => display_rel_path(vault, path, kind),
                None => note.title.clone(),
            };
            entries.push(Entry::new(
                Target::Note(index),
                kind,
                note.title.clone(),
                rel_path,
                note.path.clone(),
                aliases,
                headings,
                recent_rank(note.path.as_deref()),
            ));
        }
        for (index, attachment) in self.attachments.iter().enumerate() {
            let kind = match attachment.kind {
                crate::attachments::Kind::Canvas => Kind::Canvas,
                crate::attachments::Kind::Base => Kind::Base,
                crate::attachments::Kind::Todo => Kind::Todo,
                crate::attachments::Kind::Image => Kind::Image,
                crate::attachments::Kind::Pdf => Kind::Pdf,
                crate::attachments::Kind::Audio => Kind::Audio,
                crate::attachments::Kind::Video => Kind::Video,
                crate::attachments::Kind::Archive => Kind::Archive,
                crate::attachments::Kind::Other => Kind::Other,
            };
            entries.push(Entry::new(
                Target::Attachment(index),
                kind,
                attachment.name.clone(),
                display_rel_path(vault, &attachment.path, kind),
                Some(attachment.path.clone()),
                Vec::new(),
                Vec::new(),
                recent_rank(Some(&attachment.path)),
            ));
        }
        self.switcher.entries = entries;
    }

    /// Rows for the current query — the same ranking render paints
    /// and Enter picks from.
    pub(crate) fn switcher_rows(&mut self, cx: &mut Context<Self>) -> Vec<Row> {
        self.refresh_switcher_snapshot(cx);
        let query = self.switcher.query.read(cx).content().to_string();
        rank(&query, &self.switcher.entries)
    }

    pub(crate) fn switcher_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.switcher_rows(cx).len();
        if len == 0 {
            return;
        }
        self.switcher.active =
            (self.switcher.active as isize + delta).rem_euclid(len as isize) as usize;
        cx.notify();
    }

    /// PageUp/PageDown/Home/End: clamped jump, no wrap.
    pub(crate) fn switcher_jump(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.switcher_rows(cx).len();
        if len == 0 {
            return;
        }
        self.switcher.active = if delta == isize::MAX {
            len - 1
        } else if delta == isize::MIN {
            0
        } else {
            (self.switcher.active as isize + delta).clamp(0, len as isize - 1) as usize
        };
        cx.notify();
    }

    pub(crate) fn switcher_hover(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.switcher.active != index {
            self.switcher.active = index;
            cx.notify();
        }
    }

    /// Enter / Ctrl+Enter / Ctrl+Alt+Enter on the active row.
    pub(crate) fn switcher_confirm(
        &mut self,
        mode: OpenMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.switcher_rows(cx);
        let Some(row) = rows
            .get(self.switcher.active.min(rows.len().saturating_sub(1)))
            .cloned()
        else {
            return;
        };
        self.switcher_open_row(row, mode, window, cx);
    }

    /// Shift+Enter: create the typed note whatever row is active
    /// (an exact match opens instead of duplicating, via the same
    /// create path a wikilink uses).
    pub(crate) fn switcher_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.switcher.query.read(cx).content().to_string();
        let query = parse_query(&raw);
        let Some(name) = create_name(&query.note) else {
            self.show_notice("Type a note name to create it", cx);
            return;
        };
        self.switcher_open_row(Row::Create { name }, OpenMode::Current, window, cx);
    }

    /// Mouse path: open row `index` in the current pane.
    pub(crate) fn switcher_click(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.switcher_rows(cx);
        if let Some(row) = rows.get(index).cloned() {
            self.switcher_open_row(row, OpenMode::Current, window, cx);
        }
    }

    fn switcher_open_row(
        &mut self,
        row: Row,
        mode: OpenMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Resolve everything the row needs before closing: closing
        // notifies, and the snapshot indices must still mean the
        // same notes when the open runs.
        let resolved = match &row {
            Row::File { entry, heading, .. } => self
                .switcher
                .entries
                .get(*entry)
                .map(|entry| (entry.target, entry.path.clone(), heading.clone())),
            Row::Create { .. } => None,
        };
        self.close_switcher(cx);
        match row {
            Row::Create { name } => {
                self.create_note_for_wikilink(&name, cx);
                if mode == OpenMode::SplitRight
                    && let Some(note) = self.created_note_index(&name)
                {
                    self.open_note_to_right(note, cx);
                }
                if let Some(note) = self.created_note_index(&name) {
                    self.remember_recent_file(note, cx);
                }
            }
            Row::File { .. } => {
                let Some((target, path, heading)) = resolved else {
                    return;
                };
                if let Some(path) = path {
                    record_recent(&mut self.recent_files, path);
                    self.persist_state(cx);
                }
                match target {
                    Target::Note(note) => {
                        match mode {
                            OpenMode::Current => self.show(note, cx),
                            OpenMode::NewTab => self.open_note_new_tab(note, cx),
                            OpenMode::SplitRight => self.open_note_to_right(note, cx),
                        }
                        if let Some(heading) = heading {
                            self.jump_to_heading(note, &heading, window, cx);
                        }
                    }
                    Target::Attachment(index) => {
                        // Canvas/base/drawing/attachment panes replace
                        // the editor area; there is no tab or split
                        // for them yet, so say so rather than
                        // silently ignoring the modifier.
                        if mode == OpenMode::SplitRight {
                            self.show_notice(
                                "Opened in the main pane — split applies to notes",
                                cx,
                            );
                        }
                        self.open_attachment(index, cx);
                    }
                }
            }
        }
    }

    /// The note a create just made (or already had), by vault path
    /// when there is a vault, else by title.
    fn created_note_index(&self, name: &str) -> Option<usize> {
        if let Some(vault) = &self.vault_path
            && let Some(path) = crate::wikilinks::create_path(vault, name)
            && let Some(note) = self.note_index_for_path(&path)
        {
            return Some(note);
        }
        let title = name.rsplit('/').next().unwrap_or(name);
        self.notes.iter().rposition(|note| note.title == title)
    }

    fn remember_recent_file(&mut self, note: usize, cx: &mut Context<Self>) {
        if let Some(path) = self.notes.get(note).and_then(|note| note.path.clone()) {
            record_recent(&mut self.recent_files, path);
            self.persist_state(cx);
        }
    }
}

/// The quick-switcher overlay: query field over ranked file rows
/// (icon, title, alias/heading, vault-relative path, kind badge) with
/// Obsidian's footer hint bar, on the palette's scrim shell. Twelve
/// rows show; the window follows the active row.
pub(crate) fn render_switcher(
    app: &mut NotesApp,
    theme: &Theme,
    window: &gpui::Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let rows = app.switcher_rows(cx);
    let query = app.switcher.query.read(cx).content().to_string();
    let active = if rows.is_empty() {
        0
    } else {
        app.switcher.active.min(rows.len() - 1)
    };
    let visible = crate::layout::palette_visible_rows(f32::from(window.viewport_size().height));
    let start = active
        .saturating_sub(visible - 1)
        .min(rows.len().saturating_sub(visible));

    let mut list = stack::column().gap(px(theme::layout::space_2()));
    if rows.is_empty() {
        list = list.child(
            gpui::div()
                .px(px(theme::layout::space_10()))
                .py(px(theme::layout::space_8()))
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(theme.text_muted)
                .child(if query.trim().is_empty() {
                    "No files in this vault yet — type a name and press Shift+Enter to create a note"
                } else {
                    "No matching files"
                }),
        );
    }
    for (offset, row) in rows.iter().skip(start).take(visible).enumerate() {
        let index = start + offset;
        let is_active = index == active;
        list = list.child(switcher_row(app, theme, row, index, is_active, cx));
    }

    let header = stack::row()
        .w_full()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .child(
            gpui::div()
                .flex_1()
                .min_w_0()
                .child(app.switcher.query.clone()),
        )
        .child(
            gpui::div()
                .id("switcher-close")
                .flex_none()
                .cursor_pointer()
                .tooltip(|window, cx| Tooltip::text("Close quick switcher (Esc)", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.close_switcher(cx)))
                .child(
                    ui::icons::icon(glyph::X)
                        .size(crate::ui_tokens::icon_15())
                        .text_color(theme.text_muted),
                ),
        );

    let mut footer = footer_hints();
    if app.index_building {
        footer.push_str(" · indexing vault — aliases/headings may be incomplete");
    }

    let card = gpui::div()
        .id("quick-switcher-card")
        .w(px(theme::layout::WIDTH_640))
        .max_w_full()
        .rounded(px(theme::corner::radius(12.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.modal_bg())
        .shadow(theme::hig::Elevation::Dialog.shadows())
        .p(px(theme::layout::space_12()))
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_10()))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(header)
        .child(list)
        .child(
            gpui::div()
                .w_full()
                .text_center()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(footer),
        );

    gpui::div()
        .id("quick-switcher-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .flex_col()
        .items_center()
        .pt(px(theme::layout::space_96()))
        .bg(theme.scrim())
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_switcher(cx)),
        )
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(card)
        .into_any_element()
}

fn switcher_row(
    app: &NotesApp,
    theme: &Theme,
    row: &Row,
    index: usize,
    is_active: bool,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let (icon, title, detail, badge, tooltip) = match row {
        Row::File {
            entry,
            heading,
            matched_alias,
        } => {
            let Some(entry) = app.switcher.entries.get(*entry) else {
                return gpui::div().into_any_element();
            };
            let title = match heading {
                Some(heading) => format!("{} › {}", entry.title, heading),
                None => entry.title.clone(),
            };
            let detail = match matched_alias {
                Some(alias) => format!("alias: {alias} · {}", entry.rel_path),
                None if !entry.aliases.is_empty() && heading.is_none() => {
                    format!("{} · alias: {}", entry.rel_path, entry.aliases.join(", "))
                }
                None => entry.rel_path.clone(),
            };
            let tooltip = match heading {
                Some(heading) => format!("{}#{heading}", entry.rel_path),
                None => entry.rel_path.clone(),
            };
            (
                if heading.is_some() {
                    glyph::Hash
                } else {
                    entry.kind.icon()
                },
                title,
                detail,
                entry.kind.badge(),
                tooltip,
            )
        }
        Row::Create { name } => (
            glyph::Plus,
            format!("Create new note: {name}"),
            "↵ or shift ↵ creates it in the vault".to_string(),
            None,
            format!("Create {name}.md"),
        ),
    };
    gpui::div()
        .id(gpui::SharedString::from(format!("switcher-row-{index}")))
        .flex()
        .items_center()
        .gap(px(theme::layout::space_10()))
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_7()))
        .rounded(px(theme::corner::radius(8.0)))
        .when(is_active, |row| row.bg(theme.element_hover))
        .cursor_pointer()
        .tooltip(move |window, cx| Tooltip::text(tooltip.clone(), window, cx))
        .on_mouse_move(cx.listener(move |this, _, _, cx| this.switcher_hover(index, cx)))
        .on_click(cx.listener(move |this, _, window, cx| this.switcher_click(index, window, cx)))
        .child(
            ui::icons::icon(icon)
                .size(crate::ui_tokens::icon_15())
                .flex_none()
                .text_color(if is_active {
                    theme.accent
                } else {
                    theme.text_muted
                }),
        )
        .child(
            gpui::div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    gpui::div()
                        .truncate()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .text_color(theme.text)
                        .child(title),
                )
                .child(
                    gpui::div()
                        .truncate()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_faint)
                        .child(detail),
                ),
        )
        .when_some(badge, |row, badge| {
            row.child(
                gpui::div()
                    .flex_none()
                    .px(px(theme::layout::space_6()))
                    .py(px(theme::layout::space_2()))
                    .rounded(px(theme::corner::radius(4.0)))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border_faint)
                    .text_size(crate::ui_tokens::TEXT_CAPTION)
                    .text_color(theme.text_muted)
                    .child(badge),
            )
        })
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn entry(
        title: &str,
        rel: &str,
        aliases: &[&str],
        headings: &[&str],
        recent: Option<usize>,
    ) -> Entry {
        Entry::new(
            Target::Note(0),
            Kind::Note,
            title.to_string(),
            rel.to_string(),
            None,
            aliases.iter().map(|a| a.to_string()).collect(),
            headings.iter().map(|h| h.to_string()).collect(),
            recent,
        )
    }

    fn titles(rows: &[Row], entries: &[Entry]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                Row::File { entry, heading, .. } => match heading {
                    Some(heading) => format!("{}#{heading}", entries[*entry].title),
                    None => entries[*entry].title.clone(),
                },
                Row::Create { name } => format!("create:{name}"),
            })
            .collect()
    }

    #[test]
    fn fuzzy_ranking_is_not_substring() {
        let entries = vec![
            entry("Project Plan", "Work/Project Plan", &[], &[], None),
            entry("Private Journal", "Private Journal", &[], &[], None),
            entry("Shopping", "Shopping", &[], &[], None),
        ];
        // A subsequence no substring filter would accept.
        let rows = rank("prjplan", &entries);
        assert_eq!(titles(&rows, &entries).first().unwrap(), "Project Plan");
        // Exact title beats a longer title containing the words.
        let entries = vec![
            entry("Plan", "Plan", &[], &[], None),
            entry("Project Plan", "Work/Project Plan", &[], &[], None),
        ];
        let rows = rank("plan", &entries);
        assert_eq!(titles(&rows, &entries).first().unwrap(), "Plan");
        // Word starts (initials) beat scattered letters.
        let entries = vec![
            entry("Data Base", "Data Base", &[], &[], None),
            entry("Database", "Database", &[], &[], None),
        ];
        let rows = rank("db", &entries);
        assert_eq!(titles(&rows, &entries).first().unwrap(), "Data Base");
        // Multi-token: every token must match somewhere.
        assert!(
            rank("project zzz", &entries)
                .iter()
                .all(|row| matches!(row, Row::Create { .. }))
        );
    }

    #[test]
    fn aliases_are_searchable_and_reported() {
        let entries = vec![
            entry(
                "Quarterly Review",
                "Work/Quarterly Review",
                &["QBR", "The Big Review"],
                &[],
                None,
            ),
            entry("Shopping", "Shopping", &[], &[], None),
        ];
        let rows = rank("qbr", &entries);
        assert_eq!(titles(&rows, &entries).first().unwrap(), "Quarterly Review");
        match &rows[0] {
            Row::File { matched_alias, .. } => {
                assert_eq!(matched_alias.as_deref(), Some("QBR"));
            }
            other => panic!("expected file row, got {other:?}"),
        }
        // An exact alias match suppresses the create row.
        assert!(rows.iter().all(|row| matches!(row, Row::File { .. })));
    }

    #[test]
    fn heading_queries_expand_and_jump() {
        let entries = vec![
            entry(
                "Project Plan",
                "Work/Project Plan",
                &[],
                &["Goals", "Timeline", "Risks"],
                None,
            ),
            entry("Shopping", "Shopping", &[], &["Groceries"], None),
        ];
        // note#heading narrows to that note's matching headings.
        let rows = rank("project#time", &entries);
        assert_eq!(titles(&rows, &entries), ["Project Plan#Timeline"]);
        // note# lists every heading of the matched note.
        let rows = rank("project#", &entries);
        assert_eq!(
            titles(&rows, &entries),
            [
                "Project Plan#Goals",
                "Project Plan#Timeline",
                "Project Plan#Risks"
            ]
        );
        // #heading alone searches headings vault-wide.
        let rows = rank("#groceries", &entries);
        assert_eq!(titles(&rows, &entries), ["Shopping#Groceries"]);
        assert_eq!(
            parse_query("Note#Head"),
            Query {
                note: "Note".into(),
                heading: Some("Head".into())
            }
        );
    }

    #[test]
    fn empty_query_lists_recents_first() {
        let entries = vec![
            entry("Alpha", "Alpha", &[], &[], None),
            entry("Beta", "Beta", &[], &[], Some(1)),
            entry("Gamma", "Gamma", &[], &[], Some(0)),
            entry("Delta", "Delta", &[], &[], None),
        ];
        let rows = rank("", &entries);
        assert_eq!(titles(&rows, &entries), ["Gamma", "Beta", "Alpha", "Delta"]);
        // No create row for an empty query.
        assert!(rows.iter().all(|row| matches!(row, Row::File { .. })));
    }

    #[test]
    fn create_row_for_missing_notes_only() {
        let entries = vec![entry("Plan", "Plan", &[], &[], None)];
        // Missing note: create row is offered (and is the only row
        // when nothing matches, so Enter creates).
        let rows = rank("Brand New Idea", &entries);
        assert_eq!(
            titles(&rows, &entries).last().unwrap(),
            "create:Brand New Idea"
        );
        // Exact match: no create row.
        let rows = rank("plan", &entries);
        assert!(rows.iter().all(|row| matches!(row, Row::File { .. })));
        // Folders are kept; escapes and junk are refused.
        assert_eq!(
            create_name("Projects/New idea.md").as_deref(),
            Some("Projects/New idea")
        );
        assert_eq!(create_name("../escape"), None);
        assert_eq!(create_name("/absolute"), Some("absolute".into()));
        assert_eq!(create_name("  "), None);
        assert_eq!(create_name("a//b"), None);
        assert_eq!(create_name(".md"), None);
    }

    #[test]
    fn recents_dedupe_move_front_and_cap() {
        let mut recents: Vec<PathBuf> = Vec::new();
        for i in 0..(MAX_RECENT_FILES + 5) {
            record_recent(&mut recents, PathBuf::from(format!("/v/{i}.md")));
        }
        assert_eq!(recents.len(), MAX_RECENT_FILES);
        record_recent(&mut recents, PathBuf::from("/v/3.md"));
        assert_eq!(recents.first().unwrap(), &PathBuf::from("/v/3.md"));
        assert_eq!(
            recents
                .iter()
                .filter(|p| *p == &PathBuf::from("/v/3.md"))
                .count(),
            1
        );
    }

    #[test]
    fn display_paths_match_obsidian() {
        let vault = Path::new("/vault");
        assert_eq!(
            display_rel_path(Some(vault), Path::new("/vault/Work/Plan.md"), Kind::Note),
            "Work/Plan"
        );
        assert_eq!(
            display_rel_path(
                Some(vault),
                Path::new("/vault/Excalidraw/Sketch.excalidraw.md"),
                Kind::Drawing
            ),
            "Excalidraw/Sketch.excalidraw"
        );
        assert_eq!(
            display_rel_path(Some(vault), Path::new("/vault/Data/Tasks.base"), Kind::Base),
            "Data/Tasks.base"
        );
        assert_eq!(
            display_rel_path(Some(vault), Path::new("/vault/Board.canvas"), Kind::Canvas),
            "Board.canvas"
        );
        assert_eq!(
            display_rel_path(None, Path::new("/elsewhere/pic.png"), Kind::Image),
            "pic.png"
        );
    }

    #[test]
    fn ranking_is_capped_for_large_vaults() {
        let entries: Vec<Entry> = (0..10_000)
            .map(|i| {
                entry(
                    &format!("Note {i}"),
                    &format!("Folder/Note {i}"),
                    &[],
                    &["Heading"],
                    None,
                )
            })
            .collect();
        assert_eq!(rank("", &entries).len(), MAX_ROWS);
        assert!(rank("note", &entries).len() <= MAX_ROWS);
        assert!(rank("note#heading", &entries).len() <= MAX_ROWS);
        assert!(rank("#heading", &entries).len() <= MAX_ROWS);
    }
}
