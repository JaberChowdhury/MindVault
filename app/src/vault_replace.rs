//! Search & replace across the whole vault, with a preview the user
//! confirms per file and per match before anything is written.
//!
//! The matching itself is the find bar's ([`crate::find_replace`]):
//! plain or regex, case and whole-word toggles, `$1` capture expansion
//! in regex mode — one matcher for the note and for the vault, so the
//! two can never disagree about what a query means. The optional file
//! filter is the search panel's query language ([`crate::search`]):
//! `path:Projects`, `tag:#work`, `[status:draft]`, `-path:Archive`, …
//! evaluated over the vault index's metadata plus the live buffers.
//! Candidate files are the explorer's notes union the vault index's
//! paths; the index's (possibly truncated) bodies are never used as a
//! rewrite source — closed notes are read fresh from disk and open
//! notes use their live buffer, dirty or not.
//!
//! ## Data safety, in order
//!
//! 1. Nothing is written from the preview alone: Apply re-reads every
//!    confirmed file (or re-reads the live buffer) and refuses any
//!    whose content hash moved since the preview, so a stale preview
//!    can never clobber an edit made in between — in this app, in
//!    another editor, or by a sync client.
//! 2. Before a file changes, its exact pre-replace contents are
//!    snapshotted into file recovery (`SnapshotKind::VaultReplace`,
//!    forced past the throttle). If the snapshot cannot be taken
//!    (too large, IO error) that file is skipped, not replaced
//!    unprotected.
//! 3. Closed and clean-open files are written with
//!    [`crate::save::atomic_write`] (temp file + rename), and the
//!    watcher is told the write was ours.
//! 4. A dirty open buffer is edited in place through
//!    `Document::apply` — one undo step, unsaved edits preserved,
//!    nothing written to disk behind the user's back. It stays dirty;
//!    the next save (or autosave) carries the replacement.
//! 5. Notes in a disk conflict, or whose file went missing, are shown
//!    blocked in the preview and cannot be confirmed.
//! 6. Frontmatter and code (fenced blocks and inline spans) are
//!    excluded unless the user explicitly includes them.
//!
//! Undo guidance shown in the dialog is the honest version: open
//! notes undo with Ctrl/Cmd+Z; every changed file also has the
//! pre-replace snapshot in file recovery. There is no vault-wide
//! undo button, and the dialog does not pretend otherwise.
//!
//! This module owns the pure half (preview computation, code-range
//! detection, applying a confirmed selection to text, the closed-file
//! write) plus the dialog state and rendering. The app wiring — which
//! buffers are dirty, the watcher bookkeeping, saving clean open
//! notes — lives in `app/vault_replace_pane.rs`, next to the buffers
//! it has to respect, mirroring `link_rewrite.rs` / `quick_capture.rs`.
//!
//! Bezel-first: the dialog is a Bezel `TextField` trio over the
//! scrim + card frame Settings/Quick Capture use, `scroll::pane` for
//! the preview list, Lucide glyphs, theme colours and tooltips. There
//! is no Bezel multi-file diff/confirm primitive to reuse; the rows
//! are built from the same stack/div primitives as the palette rows.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, Entity, SharedString, actions, prelude::*, px};
use theme::Theme;
use ui::icons::glyph;
use ui::input::TextField;
use ui::scroll::{self, Axes};
use ui::stack;

use crate::app::NotesApp;
use crate::find_replace::{FindOptions, replacements};

actions!(
    mindvault_vault_replace,
    [VaultReplaceConfirm, VaultReplaceDismiss]
);

/// The dialog fields' key context, so Enter can mean "refresh the
/// preview" and Escape "close" only while a dialog field holds the
/// keyboard (the find bar's pattern).
pub(crate) const VAULT_REPLACE_CONTEXT: &str = "MindVaultVaultReplace";

/// Preview caps. A preview that hits one says so in the dialog and
/// Apply only ever touches what was shown and confirmed — a capped
/// preview must never look like the whole vault.
pub(crate) const MAX_PREVIEW_FILES: usize = 500;
pub(crate) const MAX_MATCHES_PER_FILE: usize = 200;
pub(crate) const MAX_PREVIEW_MATCHES: usize = 5_000;

/// How a vault replace matches. The find options are the find bar's;
/// the two inclusions default off (protected), because rewriting YAML
/// properties or code examples is the surprising outcome.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReplaceOptions {
    pub(crate) find: FindOptions,
    pub(crate) include_frontmatter: bool,
    pub(crate) include_code: bool,
}

/// Which part of a note a match sits in. Ranges are byte offsets into
/// that part's text (frontmatter block or body), matching how the app
/// stores them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Region {
    Frontmatter,
    Body,
}

/// One match in the preview: where it is, what it becomes, and the
/// line it sits on before/after (diff-ish context with the changed
/// span highlighted by the renderer).
#[derive(Clone, Debug)]
pub(crate) struct MatchPreview {
    pub(crate) region: Region,
    pub(crate) range: Range<usize>,
    pub(crate) replacement: String,
    /// 1-based line in the whole file.
    pub(crate) line: usize,
    pub(crate) in_code: bool,
    pub(crate) included: bool,
    /// The match's line as it stands, windowed if very long.
    pub(crate) before: String,
    pub(crate) before_range: Range<usize>,
    /// The same line with this one match replaced.
    pub(crate) after: String,
    pub(crate) after_range: Range<usize>,
}

/// One file's slice of the preview.
#[derive(Clone, Debug)]
pub(crate) struct FilePreview {
    pub(crate) path: PathBuf,
    /// Vault-relative path with `/` separators, for display.
    pub(crate) rel_path: String,
    /// Index into `NotesApp::notes`, when the explorer knows the file.
    pub(crate) note: Option<usize>,
    pub(crate) open: bool,
    pub(crate) dirty: bool,
    /// Why this file cannot be replaced (disk conflict, missing
    /// file). Blocked files render with their matches but no live
    /// checkbox, and Apply skips them.
    pub(crate) blocked: Option<String>,
    pub(crate) included: bool,
    pub(crate) matches: Vec<MatchPreview>,
    /// Hash of the exact full contents the preview was computed
    /// from; Apply re-verifies it before touching the file.
    pub(crate) source_hash: u64,
    /// Matches beyond [`MAX_MATCHES_PER_FILE`] that are not shown
    /// (and therefore never applied).
    pub(crate) hidden_matches: usize,
}

impl FilePreview {
    pub(crate) fn selected_count(&self) -> usize {
        if self.blocked.is_some() || !self.included {
            return 0;
        }
        self.matches.iter().filter(|m| m.included).count()
    }
}

/// Compute one file's preview from its split frontmatter/body.
/// `None` when nothing matches (the common case — no allocation
/// beyond the scan). Errors are the regex compiler's, user-facing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn preview_file(
    path: PathBuf,
    rel_path: String,
    note: Option<usize>,
    open: bool,
    dirty: bool,
    blocked: Option<String>,
    frontmatter: Option<&str>,
    body: &str,
    query: &str,
    replacement: &str,
    options: ReplaceOptions,
) -> Result<Option<FilePreview>, String> {
    let full = crate::frontmatter::join(frontmatter, body);
    let source_hash = crate::watcher::content_hash(full.as_bytes());
    // Byte offset of the body in the joined file (join may insert a
    // newline after a fence with no terminator).
    let body_offset = full.len() - body.len();

    let mut matches: Vec<MatchPreview> = Vec::new();
    let mut hidden_matches = 0usize;

    let mut collect =
        |region: Region, text: &str, offset: usize, code: &[Range<usize>]| -> Result<(), String> {
            for (range, expanded) in replacements(text, query, replacement, options.find)? {
                let in_code = code.iter().any(|span| ranges_overlap(span, &range));
                if in_code && !options.include_code {
                    continue;
                }
                if matches.len() >= MAX_MATCHES_PER_FILE {
                    hidden_matches += 1;
                    continue;
                }
                let (before, before_range, after, after_range) =
                    line_context(text, &range, &expanded);
                let line = full[..offset + range.start].matches('\n').count() + 1;
                matches.push(MatchPreview {
                    region,
                    range,
                    replacement: expanded,
                    line,
                    in_code,
                    included: true,
                    before,
                    before_range,
                    after,
                    after_range,
                });
            }
            Ok(())
        };

    if options.include_frontmatter
        && let Some(raw) = frontmatter
    {
        // Frontmatter has no code fences; the code toggle does not
        // gate it, the frontmatter toggle does.
        collect(Region::Frontmatter, raw, 0, &[])?;
    }
    let code = code_ranges(body);
    collect(Region::Body, body, body_offset, &code)?;

    if matches.is_empty() {
        return Ok(None);
    }
    Ok(Some(FilePreview {
        path,
        rel_path,
        note,
        open,
        dirty,
        included: blocked.is_none(),
        blocked,
        matches,
        source_hash,
        hidden_matches,
    }))
}

fn ranges_overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

/// Apply a file's confirmed matches to its split text, returning the
/// new frontmatter/body and how many replacements landed. Only
/// matches the user left included, in a file left included, move;
/// everything else is byte-for-byte the input. This is the dirty-
/// buffer path's pure half: the buffer's unsaved text is the input,
/// so unsaved edits survive by construction.
pub(crate) fn apply_to_text(
    frontmatter: Option<&str>,
    body: &str,
    file: &FilePreview,
) -> (Option<String>, String, usize) {
    if file.blocked.is_some() || !file.included {
        return (frontmatter.map(str::to_string), body.to_string(), 0);
    }
    let mut count = 0usize;
    let mut apply_region = |text: &str, region: Region| -> String {
        let mut out = text.to_string();
        let selected: Vec<&MatchPreview> = file
            .matches
            .iter()
            .filter(|m| m.included && m.region == region)
            .collect();
        // Back-to-front so each range still names the same text.
        for m in selected.into_iter().rev() {
            if out.get(m.range.clone()).is_some() {
                out.replace_range(m.range.clone(), &m.replacement);
                count += 1;
            }
        }
        out
    };
    let new_frontmatter = frontmatter.map(|raw| apply_region(raw, Region::Frontmatter));
    let new_body = apply_region(body, Region::Body);
    (new_frontmatter, new_body, count)
}

/// The confirmed body edits, back-to-front, for `Document::apply`
/// (one undo step in an open note).
pub(crate) fn selected_body_edits(file: &FilePreview) -> Vec<(Range<usize>, String)> {
    if file.blocked.is_some() || !file.included {
        return Vec::new();
    }
    file.matches
        .iter()
        .filter(|m| m.included && m.region == Region::Body)
        .rev()
        .map(|m| (m.range.clone(), m.replacement.clone()))
        .collect()
}

/// Replace a closed file on disk from its confirmed preview: verify
/// the file still holds exactly what was previewed, snapshot that
/// version into file recovery, then atomically write the replaced
/// contents. Returns the replacement count; every refusal is a
/// user-facing reason and leaves the file untouched. The app layer
/// uses this for closed notes (and then updates watcher/index
/// bookkeeping); open notes go through the buffer instead.
pub(crate) fn apply_to_closed_file(
    vault: &Path,
    file: &FilePreview,
    query: &str,
    replacement: &str,
    options: ReplaceOptions,
) -> Result<usize, String> {
    if let Some(reason) = &file.blocked {
        return Err(format!("{}: {reason}", file.rel_path));
    }
    if file.selected_count() == 0 {
        return Ok(0);
    }
    let raw = std::fs::read_to_string(&file.path)
        .map_err(|error| format!("{}: could not re-read ({error})", file.rel_path))?;
    if crate::watcher::content_hash(raw.as_bytes()) != file.source_hash {
        return Err(format!(
            "{} changed since the preview — left alone; refresh the preview",
            file.rel_path
        ));
    }
    let (frontmatter, body) = crate::frontmatter::split(&raw);
    // Recompute against the verified bytes: the selected indices
    // must still name the same matches the user confirmed.
    let recomputed = preview_file(
        file.path.clone(),
        file.rel_path.clone(),
        file.note,
        file.open,
        file.dirty,
        None,
        frontmatter.as_deref(),
        &body,
        query,
        replacement,
        options,
    )?
    .ok_or_else(|| format!("{}: matches vanished since the preview", file.rel_path))?;
    if recomputed.matches.len() != file.matches.len()
        || recomputed
            .matches
            .iter()
            .zip(&file.matches)
            .any(|(a, b)| a.range != b.range || a.region != b.region)
    {
        return Err(format!(
            "{} changed since the preview — left alone; refresh the preview",
            file.rel_path
        ));
    }
    let (new_frontmatter, new_body, count) = apply_to_text(frontmatter.as_deref(), &body, file);
    if count == 0 {
        return Ok(0);
    }
    snapshot_before(vault, file, &raw)?;
    let new_full = crate::frontmatter::join(new_frontmatter.as_deref(), &new_body);
    crate::save::atomic_write(&file.path, &new_full)
        .map_err(|error| format!("{}: {error}", file.rel_path))?;
    Ok(count)
}

/// Snapshot the exact pre-replace contents, forced past the throttle.
/// A file whose snapshot cannot be taken is not replaced: the
/// snapshot is the way back for closed notes.
pub(crate) fn snapshot_before(
    vault: &Path,
    file: &FilePreview,
    contents: &str,
) -> Result<(), String> {
    let relative = crate::recovery::relative_note_path(vault, &file.path)
        .ok_or_else(|| format!("{} is outside the vault", file.rel_path))?;
    match crate::recovery::take_snapshot(
        vault,
        &relative,
        contents,
        crate::recovery::SnapshotKind::VaultReplace,
        crate::recovery::now_ms(),
        true,
    ) {
        Ok(crate::recovery::SnapshotOutcome::Written(_))
        | Ok(crate::recovery::SnapshotOutcome::SkippedUnchanged) => Ok(()),
        Ok(crate::recovery::SnapshotOutcome::SkippedTooLarge) => Err(format!(
            "{} is too large to snapshot — left alone",
            file.rel_path
        )),
        Ok(crate::recovery::SnapshotOutcome::SkippedThrottled) => Err(format!(
            "{}: snapshot throttled — left alone; try again in a minute",
            file.rel_path
        )),
        Err(error) => Err(format!(
            "{}: could not snapshot before replacing ({error}) — left alone",
            file.rel_path
        )),
    }
}

/// Byte ranges of `body` that are code: fenced blocks (``` / ~~~,
/// fences included) and inline code spans outside them. Indented
/// code blocks are not detected — too easily confused with nested
/// list content (the same call `link_rewrite` makes).
pub(crate) fn code_ranges(body: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut fence: Option<(u8, usize, usize)> = None; // marker, run length, start offset
    let mut offset = 0usize;
    for chunk in body.split_inclusive('\n') {
        let line = chunk.trim_end_matches(['\n', '\r']);
        let line_end = offset + chunk.len();
        match fence {
            Some((marker, len, start)) => {
                if is_closing_fence(line, marker, len) {
                    ranges.push(start..line_end);
                    fence = None;
                }
            }
            None => {
                if let Some((marker, len)) = opening_fence(line) {
                    fence = Some((marker, len, offset));
                } else {
                    inline_code_ranges(line, offset, &mut ranges);
                }
            }
        }
        offset = line_end;
    }
    if let Some((_, _, start)) = fence {
        // Unterminated fence: code to the end of the note.
        ranges.push(start..body.len());
    }
    ranges
}

/// An opening fence: up to three leading spaces, then a run of 3+
/// backticks or tildes. A backtick fence's info string may not itself
/// contain backticks (CommonMark), which keeps ```` ```code``` ````
/// inline spans out of fence detection.
fn opening_fence(line: &str) -> Option<(u8, usize)> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    if i > 3 || i >= bytes.len() {
        return None;
    }
    let marker = bytes[i];
    if marker != b'`' && marker != b'~' {
        return None;
    }
    let mut j = i;
    while j < bytes.len() && bytes[j] == marker {
        j += 1;
    }
    if j - i < 3 {
        return None;
    }
    if marker == b'`' && line[j..].contains('`') {
        return None;
    }
    Some((marker, j - i))
}

fn is_closing_fence(line: &str, marker: u8, opening_len: usize) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    if i > 3 {
        return false;
    }
    let mut j = i;
    while j < bytes.len() && bytes[j] == marker {
        j += 1;
    }
    j - i >= opening_len && line[j..].trim().is_empty()
}

/// Inline code spans on one line: a run of backticks closed by a run
/// of the same length. Unclosed runs are literal text.
fn inline_code_ranges(line: &str, offset: usize, ranges: &mut Vec<Range<usize>>) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < bytes.len() && bytes[j] == b'`' {
            j += 1;
        }
        let run = j - i;
        // Find a closing run of exactly this length.
        let mut k = j;
        let mut closed = None;
        while k < bytes.len() {
            if bytes[k] == b'`' {
                let mut l = k;
                while l < bytes.len() && bytes[l] == b'`' {
                    l += 1;
                }
                if l - k == run {
                    closed = Some(l);
                    break;
                }
                k = l;
            } else {
                k += 1;
            }
        }
        match closed {
            Some(end) => {
                ranges.push(offset + i..offset + end);
                i = end;
            }
            None => i = j,
        }
    }
}

/// The match's line before/after, windowed around the match when the
/// line is long, with the changed span's range in each. A multi-line
/// match/replacement shows its first line plus an ellipsis marker —
/// the preview is context, the ranges are the truth.
fn line_context(
    text: &str,
    range: &Range<usize>,
    replacement: &str,
) -> (String, Range<usize>, String, Range<usize>) {
    let line_start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[range.start..]
        .find('\n')
        .map_or(text.len(), |i| range.start + i);
    let line = text[line_start..line_end].trim_end_matches('\r');
    let match_start = range.start - line_start;
    let match_end = (range.end.min(line_start + line.len())) - line_start;
    let multiline = range.end > line_start + line.len();

    // Window long lines to ~160 bytes around the match, on char
    // boundaries, with ellipses where text was cut.
    const WINDOW: usize = 160;
    let (mut start, mut end) = (0usize, line.len());
    if line.len() > WINDOW {
        start = match_start.saturating_sub(60);
        while start > 0 && !line.is_char_boundary(start) {
            start -= 1;
        }
        end = (match_end + 60).min(line.len());
        while end < line.len() && !line.is_char_boundary(end) {
            end += 1;
        }
    }
    let prefix = if start > 0 { "…" } else { "" };
    let suffix = if end < line.len() || multiline {
        "…"
    } else {
        ""
    };
    let before = format!("{prefix}{}{suffix}", &line[start..end]);
    let before_range = prefix.len() + (match_start - start)..prefix.len() + (match_end - start);

    let replacement_first = replacement.lines().next().unwrap_or("");
    let replacement_suffix = if replacement.contains('\n') {
        "…"
    } else {
        ""
    };
    let after = format!(
        "{prefix}{}{replacement_first}{replacement_suffix}{}{suffix}",
        &line[start..match_start],
        &line[match_end..end]
    );
    let after_start = prefix.len() + (match_start - start);
    let after_range = after_start..after_start + replacement_first.len();
    (before, before_range, after, after_range)
}

// ---- dialog state -----------------------------------------------------------

/// The vault-replace dialog's state. The preview is a snapshot: any
/// change to the fields or toggles clears it (see
/// `vault_replace_pane`), so Apply can only ever run on exactly what
/// is on screen.
pub(crate) struct VaultReplaceState {
    pub(crate) open: bool,
    pub(crate) query: Entity<TextField>,
    pub(crate) replacement: Entity<TextField>,
    /// Optional search-operator filter (`path:… tag:… [key:value]`).
    pub(crate) filter: Entity<TextField>,
    pub(crate) options: ReplaceOptions,
    pub(crate) preview: Vec<FilePreview>,
    /// True once a preview has been computed for the current fields
    /// (distinguishes "no preview yet" from "preview found nothing").
    pub(crate) previewed: bool,
    /// Exactly what the preview was computed from:
    /// `(find, replace, filter, options)`. Field-change events are
    /// delivered asynchronously, so an echo of seeding the fields
    /// can land after the preview; comparing against this keeps
    /// that echo from discarding a valid preview, and Apply refuses
    /// if the fields have moved since.
    pub(crate) previewed_for: Option<(String, String, String, ReplaceOptions)>,
    pub(crate) scanned: usize,
    pub(crate) truncated: bool,
    /// Files that could not be read / were too large, capped for
    /// display; the count is honest even when the list is not.
    pub(crate) skipped: Vec<String>,
    pub(crate) skipped_total: usize,
    pub(crate) error: Option<String>,
    /// Outcome of the last Apply (counts + undo guidance).
    pub(crate) message: Option<String>,
    pub(crate) focus_next: bool,
}

impl VaultReplaceState {
    pub(crate) fn new(cx: &mut Context<NotesApp>) -> Self {
        let field = |cx: &mut Context<NotesApp>, placeholder: &'static str| {
            cx.new(|cx| {
                TextField::new(cx)
                    .with_placeholder(placeholder)
                    .with_key_context(VAULT_REPLACE_CONTEXT)
            })
        };
        Self {
            open: false,
            query: field(cx, "Find in vault…"),
            replacement: field(cx, "Replace with…  ($1 in regex mode)"),
            filter: field(
                cx,
                "Only in files matching…  (path:  tag:  [key:value]  -path:)",
            ),
            options: ReplaceOptions::default(),
            preview: Vec::new(),
            previewed: false,
            previewed_for: None,
            scanned: 0,
            truncated: false,
            skipped: Vec::new(),
            skipped_total: 0,
            error: None,
            message: None,
            focus_next: false,
        }
    }

    /// Drop the preview: the fields/toggles it was computed from no
    /// longer match what is on screen.
    pub(crate) fn invalidate(&mut self) {
        self.preview.clear();
        self.previewed = false;
        self.previewed_for = None;
        self.truncated = false;
        self.skipped.clear();
        self.skipped_total = 0;
        self.error = None;
    }

    pub(crate) fn total_matches(&self) -> usize {
        self.preview.iter().map(|f| f.matches.len()).sum()
    }

    pub(crate) fn selected_matches(&self) -> usize {
        self.preview.iter().map(FilePreview::selected_count).sum()
    }

    pub(crate) fn selected_files(&self) -> usize {
        self.preview
            .iter()
            .filter(|f| f.selected_count() > 0)
            .count()
    }
}

// ---- dialog UI --------------------------------------------------------------

fn highlighted(theme: &Theme, text: &str, range: &Range<usize>, strike: bool) -> AnyElement {
    let style = gpui::HighlightStyle {
        color: Some(if strike { theme.danger } else { theme.success }),
        background_color: Some(if strike { theme.danger } else { theme.success }.opacity(0.18)),
        font_weight: Some(gpui::FontWeight::SEMIBOLD),
        strikethrough: strike.then(|| gpui::StrikethroughStyle {
            thickness: px(theme::layout::LENGTH_1),
            color: Some(theme.danger),
        }),
        ..Default::default()
    };
    gpui::div()
        .flex_1()
        .min_w_0()
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .text_color(theme.text_muted)
        .child(gpui::StyledText::new(text.to_string()).with_highlights([(range.clone(), style)]))
        .into_any_element()
}

/// A checkbox: Bezel has no standalone checkbox primitive the app
/// uses elsewhere (the properties pane draws its own), so this is
/// the same bordered box + check glyph, with a tooltip.
fn checkbox(
    theme: &Theme,
    id: String,
    checked: bool,
    enabled: bool,
    tip: &'static str,
    cx: &mut Context<NotesApp>,
    on_click: impl Fn(&mut NotesApp, &mut Context<NotesApp>) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(SharedString::from(id))
        .flex_none()
        .w(px(theme::layout::WIDTH_16))
        .h(px(theme::layout::HEIGHT_16))
        .rounded(px(theme::corner::radius(4.0)))
        .border_1()
        .border_color(if checked && enabled {
            theme.accent
        } else {
            theme.border
        })
        .bg(if checked && enabled {
            theme.accent.opacity(0.25)
        } else {
            theme.surface_raised
        })
        .flex()
        .items_center()
        .justify_center()
        .when(enabled, |el| {
            el.cursor_pointer().hover(move |style| style.bg(hover))
        })
        .tooltip(move |window, cx| ui::tooltip::Tooltip::text(tip, window, cx))
        .on_click(cx.listener(move |this, _, _, cx| {
            if enabled {
                on_click(this, cx);
            }
        }))
        .when(checked, |el| {
            el.child(
                ui::icons::icon(glyph::Check)
                    .size(crate::ui_tokens::icon_11())
                    .text_color(if enabled {
                        theme.accent
                    } else {
                        theme.text_faint
                    }),
            )
        })
        .into_any_element()
}

fn toggle(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
    tip: &'static str,
    active: bool,
    option: &'static str,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(id)
        .flex_none()
        .px(px(theme::layout::space_8()))
        .py(px(theme::layout::space_4()))
        .rounded(px(theme::corner::radius(6.0)))
        .border_1()
        .border_color(if active {
            theme.accent
        } else {
            theme.border_faint
        })
        .bg(if active {
            theme.element_hover
        } else {
            theme.surface_raised
        })
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .text_color(if active { theme.text } else { theme.text_muted })
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .tooltip(move |window, cx| ui::tooltip::Tooltip::text(tip, window, cx))
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_vault_replace_option(option, cx)))
        .child(label)
        .into_any_element()
}

fn button(
    theme: &Theme,
    id: &'static str,
    label: String,
    tip: &'static str,
    primary: bool,
    enabled: bool,
    cx: &mut Context<NotesApp>,
    on_click: impl Fn(&mut NotesApp, &mut Context<NotesApp>) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(id)
        .flex_none()
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_6()))
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_color(if primary && enabled {
            theme.accent
        } else {
            theme.border_faint
        })
        .bg(if primary && enabled {
            theme.accent.opacity(0.22)
        } else {
            theme.surface_raised
        })
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .text_color(if enabled {
            theme.text
        } else {
            theme.text_faint
        })
        .when(enabled, |el| {
            el.cursor_pointer().hover(move |style| style.bg(hover))
        })
        .tooltip(move |window, cx| ui::tooltip::Tooltip::text(tip, window, cx))
        .on_click(cx.listener(move |this, _, _, cx| {
            if enabled {
                on_click(this, cx);
            }
        }))
        .child(label)
        .into_any_element()
}

/// The vault search & replace dialog: find/replace/filter fields,
/// match toggles, the grouped preview with per-file and per-match
/// checkboxes, count summary, and Apply. Nothing here writes; Apply
/// is the only path to disk (see module docs).
pub(crate) fn render(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let state = app.vault_replace_state();
    let hover = theme.element_hover;
    let options = state.options;

    let mut list = stack::column().gap(px(theme::layout::space_10()));
    if !state.previewed {
        list = list.child(
            gpui::div()
                .px(px(theme::layout::space_4()))
                .py(px(theme::layout::space_10()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(
                    "Type what to find, then Preview. Every match is listed here, \
                     grouped by file, and nothing changes until you confirm with \
                     Replace. Frontmatter and code are left alone unless you \
                     include them above.",
                ),
        );
    } else if state.preview.is_empty() {
        list = list.child(
            gpui::div()
                .px(px(theme::layout::space_4()))
                .py(px(theme::layout::space_10()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(format!(
                    "No matches in {} scanned note{}.",
                    state.scanned,
                    if state.scanned == 1 { "" } else { "s" }
                )),
        );
    }
    for (file_index, file) in state.preview.iter().enumerate() {
        let blocked = file.blocked.is_some();
        let mut group = stack::column()
            .gap(px(theme::layout::space_3()))
            .px(px(theme::layout::space_10()))
            .py(px(theme::layout::space_8()))
            .rounded(px(theme::corner::radius(8.0)))
            .border_1()
            .border_color(theme.border_faint)
            .bg(theme.surface_raised.opacity(0.5));
        let badges = {
            let mut parts: Vec<String> = Vec::new();
            if file.dirty {
                parts.push("unsaved buffer — edited in place, not written".to_string());
            } else if file.open {
                parts.push("open".to_string());
            }
            if let Some(reason) = &file.blocked {
                parts.push(reason.clone());
            }
            if file.hidden_matches > 0 {
                parts.push(format!(
                    "+{} more match{} not shown (never applied)",
                    file.hidden_matches,
                    if file.hidden_matches == 1 { "" } else { "es" }
                ));
            }
            parts.join(" · ")
        };
        group = group.child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(checkbox(
                    theme,
                    format!("vault-replace-file-{file_index}"),
                    file.included && !blocked,
                    !blocked,
                    "Include this file in the replace",
                    cx,
                    move |this, cx| this.toggle_vault_replace_file(file_index, cx),
                ))
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w_0()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(if blocked {
                            theme.text_faint
                        } else {
                            theme.text
                        })
                        .child(file.rel_path.clone()),
                )
                .child(
                    gpui::div()
                        .flex_none()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_muted)
                        .child(format!(
                            "{} match{}",
                            file.matches.len(),
                            if file.matches.len() == 1 { "" } else { "es" }
                        )),
                ),
        );
        if !badges.is_empty() {
            group = group.child(
                gpui::div()
                    .pl(px(theme::layout::space_24()))
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(if blocked {
                        theme.danger
                    } else {
                        theme.text_faint
                    })
                    .child(badges),
            );
        }
        for (match_index, m) in file.matches.iter().enumerate() {
            let dimmed = blocked || !file.included || !m.included;
            group = group.child(
                stack::row()
                    .items_start()
                    .gap(px(theme::layout::space_8()))
                    .pl(px(theme::layout::space_24()))
                    .child(checkbox(
                        theme,
                        format!("vault-replace-match-{file_index}-{match_index}"),
                        m.included && !blocked,
                        !blocked && file.included,
                        "Include this match in the replace",
                        cx,
                        move |this, cx| {
                            this.toggle_vault_replace_match(file_index, match_index, cx)
                        },
                    ))
                    .child(
                        gpui::div()
                            .flex_none()
                            .w(px(theme::layout::WIDTH_44))
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(theme.text_faint)
                            .child(format!("L{}", m.line)),
                    )
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(theme::layout::space_1()))
                            .when(dimmed, |col| col.opacity(0.45))
                            .child(highlighted(theme, &m.before, &m.before_range, true))
                            .child(highlighted(theme, &m.after, &m.after_range, false)),
                    )
                    .when(m.region == Region::Frontmatter || m.in_code, |row| {
                        row.child(
                            gpui::div()
                                .flex_none()
                                .px(px(theme::layout::space_6()))
                                .py(px(theme::layout::space_2()))
                                .rounded(px(theme::corner::radius(5.0)))
                                .bg(theme.element_hover)
                                .text_size(crate::ui_tokens::TEXT_CAPTION)
                                .text_color(theme.text_muted)
                                .child(if m.region == Region::Frontmatter {
                                    "frontmatter"
                                } else {
                                    "code"
                                }),
                        )
                    }),
            );
        }
        list = list.child(group);
    }

    let summary = if state.previewed {
        format!(
            "{} of {} match{} in {} of {} file{} selected · {} notes scanned{}",
            state.selected_matches(),
            state.total_matches(),
            if state.total_matches() == 1 { "" } else { "es" },
            state.selected_files(),
            state.preview.len(),
            if state.preview.len() == 1 { "" } else { "s" },
            state.scanned,
            if state.truncated {
                " · preview capped — narrow the search to see the rest"
            } else {
                ""
            },
        )
    } else {
        "No preview yet".to_string()
    };

    let mut card = gpui::div()
        .id("vault-replace-card")
        .w(px(theme::layout::WIDTH_880))
        // Compact windows: never wider/taller than the window.
        .max_w_full()
        .max_h_full()
        .h(px(theme::layout::HEIGHT_760))
        .rounded(px(theme::corner::radius(12.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.modal_bg())
.shadow(theme::hig::Elevation::Dialog.shadows())
        .p(px(theme::layout::space_20()))
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_10()))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(
                    ui::icons::icon(glyph::Replace)
                        .size(crate::ui_tokens::icon_16())
                        .text_color(theme.accent),
                )
                .child(
                    gpui::div()
                        .flex_1()
                        .text_size(crate::ui_tokens::TEXT_HEADLINE)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child("Search and replace in vault"),
                )
                .child(
                    gpui::div()
                        .id("vault-replace-close")
                        .px(px(theme::layout::space_6()))
                        .py(px(theme::layout::space_4()))
                        .rounded(px(theme::corner::radius(6.0)))
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover))
                        .tooltip(|window, cx| {
                            ui::tooltip::Tooltip::text(
                                "Close without replacing (Esc)",
                                window,
                                cx,
                            )
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_vault_replace(cx)
                        }))
                        .child(
                            ui::icons::icon(glyph::X)
                                .size(crate::ui_tokens::icon_14())
                                .text_color(theme.text_muted),
                        ),
                ),
        )
        .child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(gpui::div().flex_1().min_w_0().child(state.query.clone()))
                .child(toggle(
                    theme,
                    "vault-replace-toggle-case",
                    "Aa",
                    "Match case",
                    options.find.case_sensitive,
                    "case",
                    cx,
                ))
                .child(toggle(
                    theme,
                    "vault-replace-toggle-regex",
                    ".*",
                    "Regular expression ($1 expands captures in the replacement)",
                    options.find.regex,
                    "regex",
                    cx,
                ))
                .child(toggle(
                    theme,
                    "vault-replace-toggle-word",
                    "Word",
                    "Whole word only",
                    options.find.whole_word,
                    "word",
                    cx,
                )),
        )
        .child(state.replacement.clone())
        .child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(gpui::div().flex_1().min_w_0().child(state.filter.clone()))
                .child(toggle(
                    theme,
                    "vault-replace-toggle-frontmatter",
                    "Frontmatter",
                    "Also replace inside YAML frontmatter (off by default: properties are protected)",
                    options.include_frontmatter,
                    "frontmatter",
                    cx,
                ))
                .child(toggle(
                    theme,
                    "vault-replace-toggle-code",
                    "Code",
                    "Also replace inside code fences and inline code (off by default: code is protected)",
                    options.include_code,
                    "code",
                    cx,
                )),
        );

    if let Some(error) = &state.error {
        card = card.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.danger)
                .child(error.clone()),
        );
    }
    if state.skipped_total > 0 {
        card = card.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.danger)
                .child(format!(
                    "{} file{} skipped: {}",
                    state.skipped_total,
                    if state.skipped_total == 1 { "" } else { "s" },
                    state.skipped.join("; ")
                )),
        );
    }
    if let Some(message) = &state.message {
        card = card.child(
            gpui::div()
                .px(px(theme::layout::space_10()))
                .py(px(theme::layout::space_8()))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(theme.success.opacity(0.12))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .child(message.clone()),
        );
    }

    card = card
        .child(
            scroll::pane("vault-replace-preview", Axes::Vertical)
                .flex_1()
                .min_h_0()
                .child(list),
        )
        .child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w_0()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_muted)
                        .child(summary),
                )
                .child(button(
                    theme,
                    "vault-replace-select-all",
                    "Select all".to_string(),
                    "Include every file and match in the preview",
                    false,
                    state.previewed && !state.preview.is_empty(),
                    cx,
                    |this, cx| this.set_vault_replace_all(true, cx),
                ))
                .child(button(
                    theme,
                    "vault-replace-select-none",
                    "Select none".to_string(),
                    "Exclude every file and match in the preview",
                    false,
                    state.previewed && !state.preview.is_empty(),
                    cx,
                    |this, cx| this.set_vault_replace_all(false, cx),
                ))
                .child(button(
                    theme,
                    "vault-replace-preview-button",
                    "Preview".to_string(),
                    "Scan the vault and list every match (Enter). Writes nothing.",
                    false,
                    true,
                    cx,
                    |this, cx| this.refresh_vault_replace_preview(cx),
                ))
                .child(button(
                    theme,
                    "vault-replace-apply",
                    format!(
                        "Replace {} selected",
                        state.selected_matches()
                    ),
                    "Replace only the checked matches. A snapshot of each changed file is taken first.",
                    true,
                    state.previewed && state.selected_matches() > 0,
                    cx,
                    |this, cx| this.apply_vault_replace(cx),
                )),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(
                    "Enter refreshes the preview · Esc closes. Before any file changes, \
                     its current contents are snapshotted to file recovery; open notes \
                     also undo with Ctrl/Cmd+Z. Unsaved buffers are edited in place and \
                     stay unsaved — nothing is written behind your back.",
                ),
        );

    gpui::div()
        .id("vault-replace-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.scrim())
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_vault_replace(cx)),
        )
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(card)
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::fs;

    fn options(case: bool, regex: bool, word: bool) -> ReplaceOptions {
        ReplaceOptions {
            find: FindOptions {
                case_sensitive: case,
                regex,
                whole_word: word,
            },
            ..ReplaceOptions::default()
        }
    }

    fn preview(
        frontmatter: Option<&str>,
        body: &str,
        query: &str,
        replacement: &str,
        options: ReplaceOptions,
    ) -> Option<FilePreview> {
        preview_file(
            PathBuf::from("/vault/Note.md"),
            "Note.md".to_string(),
            Some(0),
            false,
            false,
            None,
            frontmatter,
            body,
            query,
            replacement,
            options,
        )
        .unwrap()
    }

    #[test]
    fn preview_groups_matches_with_line_context() {
        let file = preview(
            None,
            "# Title\nThe cat sat.\nAnother CAT here.\n",
            "cat",
            "dog",
            options(false, false, false),
        )
        .unwrap();
        assert_eq!(file.matches.len(), 2);
        assert_eq!(file.matches[0].line, 2);
        assert_eq!(file.matches[0].before, "The cat sat.");
        assert_eq!(
            &file.matches[0].before[file.matches[0].before_range.clone()],
            "cat"
        );
        assert_eq!(file.matches[0].after, "The dog sat.");
        assert_eq!(file.matches[1].line, 3);
        assert_eq!(file.selected_count(), 2);
        assert!(
            preview(
                None,
                "nothing here\n",
                "cat",
                "dog",
                options(false, false, false)
            )
            .is_none()
        );
    }

    #[test]
    fn preview_regex_expands_captures_and_whole_word_filters() {
        let file = preview(
            None,
            "Due 2026-12-21, scatter cat.\n",
            r"(\d{4})-(\d{2})-(\d{2})",
            "$3/$2/$1",
            options(false, true, false),
        )
        .unwrap();
        assert_eq!(file.matches[0].replacement, "21/12/2026");
        assert_eq!(file.matches[0].after, "Due 21/12/2026, scatter cat.");

        let file = preview(
            None,
            "cat scatter cat.\n",
            "cat",
            "dog",
            options(false, false, true),
        )
        .unwrap();
        assert_eq!(file.matches.len(), 2);
        // Bad regex is an error, not an empty preview.
        assert!(
            preview_file(
                PathBuf::from("/vault/N.md"),
                "N.md".into(),
                None,
                false,
                false,
                None,
                None,
                "text",
                "(",
                "x",
                options(false, true, false),
            )
            .is_err()
        );
    }

    #[test]
    fn frontmatter_and_code_are_protected_by_default() {
        let frontmatter = "---\ntitle: cat\n---\n";
        let body = "The cat.\n\n```\ncat in fence\n```\n\nUse `cat` inline.\n";
        let file = preview(
            Some(frontmatter),
            body,
            "cat",
            "dog",
            options(false, false, false),
        )
        .unwrap();
        assert_eq!(file.matches.len(), 1, "only the prose match");
        assert_eq!(file.matches[0].line, 4);

        let mut opts = options(false, false, false);
        opts.include_frontmatter = true;
        opts.include_code = true;
        let file = preview(Some(frontmatter), body, "cat", "dog", opts).unwrap();
        assert_eq!(file.matches.len(), 4);
        assert_eq!(file.matches[0].region, Region::Frontmatter);
        assert!(file.matches.iter().filter(|m| m.in_code).count() == 2);
    }

    #[test]
    fn excluded_files_and_matches_are_untouched() {
        let body = "cat one, cat two, cat three\n";
        let mut file = preview(None, body, "cat", "dog", options(false, false, false)).unwrap();
        file.matches[1].included = false;
        let (_, new_body, count) = apply_to_text(None, body, &file);
        assert_eq!(count, 2);
        assert_eq!(new_body, "dog one, cat two, dog three\n");

        file.included = false;
        let (_, new_body, count) = apply_to_text(None, body, &file);
        assert_eq!(count, 0);
        assert_eq!(new_body, body);

        file.included = true;
        file.blocked = Some("changed on disk".to_string());
        let (_, new_body, count) = apply_to_text(None, body, &file);
        assert_eq!(count, 0);
        assert_eq!(new_body, body);
        assert_eq!(file.selected_count(), 0);
    }

    #[test]
    fn dirty_buffer_edits_preserve_unsaved_text() {
        // The buffer holds unsaved work the disk has never seen; the
        // replace must land inside it without dropping a byte of it.
        let frontmatter = "---\ntitle: Draft\n---\n";
        let body = "Unsaved intro about the cat.\n\nHalf-written thought — do not lose\n";
        let file = preview(
            Some(frontmatter),
            body,
            "cat",
            "dog",
            options(false, false, false),
        )
        .unwrap();
        let (new_frontmatter, new_body, count) = apply_to_text(Some(frontmatter), body, &file);
        assert_eq!(count, 1);
        assert_eq!(new_frontmatter.as_deref(), Some(frontmatter));
        assert_eq!(
            new_body,
            "Unsaved intro about the dog.\n\nHalf-written thought — do not lose\n"
        );
        // The Document::apply edits name the same ranges, back-to-front.
        let edits = selected_body_edits(&file);
        assert_eq!(edits.len(), 1);
        assert_eq!(&body[edits[0].0.clone()], "cat");
    }

    struct TempVault(PathBuf);

    impl TempVault {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "mindvault-vault-replace-{name}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn write(&self, rel: &str, contents: &str) -> PathBuf {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&path, contents).unwrap();
            path
        }
    }

    impl Drop for TempVault {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn disk_preview(vault: &TempVault, rel: &str, query: &str, replacement: &str) -> FilePreview {
        let path = vault.0.join(rel);
        let raw = fs::read_to_string(&path).unwrap();
        let (frontmatter, body) = crate::frontmatter::split(&raw);
        preview_file(
            path,
            rel.to_string(),
            None,
            false,
            false,
            None,
            frontmatter.as_deref(),
            &body,
            query,
            replacement,
            options(false, false, false),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn closed_file_apply_snapshots_first_and_writes_atomically() {
        let vault = TempVault::new("atomic");
        let path = vault.write("Notes/Cat.md", "---\ntitle: cat\n---\nThe cat sat.\n");
        let other = vault.write("Other.md", "A cat elsewhere.\n");
        let file = disk_preview(&vault, "Notes/Cat.md", "cat", "dog");

        let count =
            apply_to_closed_file(&vault.0, &file, "cat", "dog", options(false, false, false))
                .unwrap();
        assert_eq!(count, 1);
        // Frontmatter protected, body replaced, exact bytes.
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "---\ntitle: cat\n---\nThe dog sat.\n"
        );
        // The excluded-by-omission file is untouched.
        assert_eq!(fs::read_to_string(&other).unwrap(), "A cat elsewhere.\n");
        // A pre-replace snapshot holds the original, labelled as such.
        let snapshots = crate::recovery::list_snapshots(&vault.0, Path::new("Notes/Cat.md"));
        assert_eq!(snapshots.len(), 1);
        assert_eq!(
            snapshots[0].kind,
            crate::recovery::SnapshotKind::VaultReplace
        );
        assert_eq!(
            crate::recovery::read_snapshot(&snapshots[0]).unwrap(),
            "---\ntitle: cat\n---\nThe cat sat.\n"
        );
        // No temp files left beside the note.
        let names: Vec<String> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["Cat.md".to_string()]);
    }

    #[test]
    fn stale_preview_is_refused_and_file_untouched() {
        let vault = TempVault::new("stale");
        let path = vault.write("Note.md", "The cat sat.\n");
        let file = disk_preview(&vault, "Note.md", "cat", "dog");
        // Someone else edits the file between preview and apply.
        fs::write(&path, "The cat sat. External edit!\n").unwrap();
        let result =
            apply_to_closed_file(&vault.0, &file, "cat", "dog", options(false, false, false));
        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "The cat sat. External edit!\n"
        );
        // And no snapshot was minted for a replace that never ran.
        assert!(crate::recovery::list_snapshots(&vault.0, Path::new("Note.md")).is_empty());
    }

    #[test]
    fn code_ranges_cover_fences_and_inline_spans() {
        let body =
            "a `code` b\n\n```rust\nlet cat = 1;\n```\n\n~~~\ncat\n~~~\n\n``cat ` tick`` end\n";
        let ranges = code_ranges(body);
        let covered: Vec<&str> = ranges.iter().map(|r| &body[r.clone()]).collect();
        assert_eq!(
            covered,
            vec![
                "`code`",
                "```rust\nlet cat = 1;\n```\n",
                "~~~\ncat\n~~~\n",
                "``cat ` tick``",
            ]
        );
        // Unterminated fence runs to the end.
        let ranges = code_ranges("text\n```\ncat\n");
        assert_eq!(ranges, vec![5..13]);
    }
}
