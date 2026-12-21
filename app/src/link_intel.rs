//! Link intelligence, pure half (Wave 9): what a page preview shows,
//! which outline rows survive a filter/fold, which heading is
//! current, and the rows of the in-document backlinks section.
//!
//! Everything here works over plain data the app gathers (headings,
//! note bodies, mention rows), so it is unit-testable without a
//! window. The painting lives in `embeds.rs` (preview card),
//! `app/paint.rs` (outline + backlinks-in-document) and the settings
//! plumbing in `app/settings_panes.rs`.

use std::collections::HashSet;

// ---- page preview --------------------------------------------------------

/// Blocks a hover preview paints before it says so and stops. The
/// card scrolls, so this is a paint bound, not a reading bound: a
/// whole-note preview of a 10k-block note would otherwise build
/// every block on every frame the card is open.
pub(crate) const PREVIEW_MAX_BLOCKS: usize = 120;

/// How long gpui's `InteractiveText` tooltip waits before it asks
/// for the card (its hardcoded `DEFAULT_TOOLTIP_SHOW_DELAY`). A
/// preview delay at or under this is that wait; longer delays are
/// honoured by holding the built card back (see `embeds::hover`).
pub(crate) const PREVIEW_BASE_DELAY_MS: u64 = 500;

/// The delay choices Settings offers, in milliseconds. The floor is
/// gpui's own tooltip wait — offering less would promise a speed
/// the trigger cannot deliver.
pub(crate) const PREVIEW_DELAYS_MS: [u64; 3] = [500, 1000, 1500];

/// Snap a stored delay to the nearest offered choice, so a state
/// file written by another version still paints a selected row.
pub(crate) fn preview_delay_choice(stored_ms: u64) -> u64 {
    PREVIEW_DELAYS_MS
        .into_iter()
        .min_by_key(|choice| choice.abs_diff(stored_ms))
        .unwrap_or(PREVIEW_BASE_DELAY_MS)
}

/// Extra hold-back beyond gpui's own wait for a chosen delay.
pub(crate) fn preview_extra_delay_ms(chosen_ms: u64) -> u64 {
    preview_delay_choice(chosen_ms).saturating_sub(PREVIEW_BASE_DELAY_MS)
}

/// Whether a hover may open the preview: the feature on, and — when
/// the user asked for Obsidian's Ctrl-to-preview — the modifier
/// held. `secondary` is Cmd on macOS, Ctrl elsewhere; either counts,
/// the way Obsidian accepts the platform's command key.
pub(crate) fn preview_allowed(
    enabled: bool,
    require_ctrl: bool,
    ctrl: bool,
    secondary: bool,
) -> bool {
    enabled && (!require_ctrl || ctrl || secondary)
}

/// A preview's title line: the note, then the fragment it names.
pub(crate) fn preview_title(title: &str, heading: Option<&str>, block_id: Option<&str>) -> String {
    match (heading, block_id) {
        (_, Some(id)) => format!("{title} › ^{id}"),
        (Some(heading), None) => format!("{title} › {heading}"),
        (None, None) => title.to_string(),
    }
}

/// The honest line under a preview whose extraction was cut.
pub(crate) fn preview_truncation(total_blocks: usize) -> Option<String> {
    (total_blocks > PREVIEW_MAX_BLOCKS).then(|| {
        format!(
            "Preview shows the first {PREVIEW_MAX_BLOCKS} of {total_blocks} blocks. \
             Click the title to open the note in full."
        )
    })
}

// ---- outline -------------------------------------------------------------

/// One heading as the outline reads it: its block in the document,
/// its level (1–6) and its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Heading {
    pub(crate) block: usize,
    pub(crate) level: u8,
    pub(crate) text: String,
}

/// One outline row after filtering and folding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutlineRow {
    pub(crate) heading: Heading,
    /// A deeper heading follows before this one's section ends, so
    /// the row earns a fold chevron.
    pub(crate) has_children: bool,
    /// This row's section is folded in the outline.
    pub(crate) folded: bool,
    /// The caret/scroll current heading (see [`current_heading`]).
    pub(crate) current: bool,
}

/// Whether `heading`'s section contains a deeper heading.
fn has_children(headings: &[Heading], at: usize) -> bool {
    headings
        .get(at + 1)
        .is_some_and(|next| next.level > headings[at].level)
}

/// The outline rows to paint: a case-insensitive substring filter
/// over heading text (Obsidian's outline search), then outline
/// folding — a folded heading hides the deeper headings under it
/// until its level or shallower returns.
///
/// Filtering wins over folding: while a query is typed every match
/// shows, folded or not, because a search that hides its own hits
/// behind a fold the user cannot see is a trap. The fold state is
/// still reported on the row so the chevron stays honest.
pub(crate) fn outline_rows(
    headings: &[Heading],
    query: &str,
    folded: &HashSet<usize>,
    current: Option<usize>,
) -> Vec<OutlineRow> {
    let query = query.trim().to_lowercase();
    let mut rows = Vec::new();
    // The level whose section is currently folded away, if any.
    let mut hidden_under: Option<u8> = None;
    for (at, heading) in headings.iter().enumerate() {
        if let Some(level) = hidden_under {
            if heading.level > level {
                if query.is_empty() {
                    continue;
                }
            } else {
                hidden_under = None;
            }
        }
        let is_folded = folded.contains(&heading.block);
        if !query.is_empty() && !heading.text.to_lowercase().contains(&query) {
            // A non-matching folded heading still folds its section
            // for the rows after it when the query clears; while
            // searching it hides nothing (see above), so only track
            // the fold in the unfiltered walk.
            continue;
        }
        rows.push(OutlineRow {
            heading: heading.clone(),
            has_children: has_children(headings, at),
            folded: is_folded,
            current: current == Some(heading.block),
        });
        if is_folded && query.is_empty() {
            hidden_under = Some(heading.level);
        }
    }
    rows
}

/// The heading the reader is "in": the last heading at or before
/// `block` (the caret's block, or the topmost visible block when
/// scrolling). `None` before the first heading.
pub(crate) fn current_heading(headings: &[Heading], block: usize) -> Option<usize> {
    headings
        .iter()
        .rev()
        .find(|heading| heading.block <= block)
        .map(|heading| heading.block)
}

// ---- backlinks in document ----------------------------------------------

/// One linked mention: a line in another note that links here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkedContext {
    /// 1-based line in the linking note.
    pub(crate) line: usize,
    /// The line, trimmed and bounded for a row.
    pub(crate) context: String,
}

/// Lines of `body` that link to any of `names` (title + aliases)
/// with a wikilink — `[[Name]]`, `[[Name|alias]]`, `[[Name#head]]`,
/// `[[Name^block]]`, `![[Name]]` — case-insensitively, the way
/// resolution reads them. One row per linking line, however many
/// links the line holds. Fenced code is an example, not a link.
pub(crate) fn linked_contexts(body: &str, names: &[String]) -> Vec<LinkedContext> {
    let wanted: Vec<String> = names
        .iter()
        .map(|name| name.trim().to_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut fenced = false;
    for (index, line) in body.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced || !line.contains("[[") {
            continue;
        }
        if line_links_to(line, &wanted) {
            out.push(LinkedContext {
                line: index + 1,
                context: bounded_context(line),
            });
        }
    }
    out
}

/// Whether any wikilink on `line` names one of `wanted` (already
/// lowercased). The note part is what precedes `|`, `#` or `^`;
/// a path spelling (`folder/Name`) names the note by its last
/// segment too, as resolution's suffix rule does.
fn line_links_to(line: &str, wanted: &[String]) -> bool {
    let mut rest = line;
    while let Some(open) = rest.find("[[") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("]]") else {
            return false;
        };
        let inner = &after[..close];
        if !inner.contains("[[") {
            let note = inner
                .split(['|', '#', '^'])
                .next()
                .unwrap_or_default()
                .trim()
                .to_lowercase();
            let basename = note.rsplit('/').next().unwrap_or_default();
            if wanted.iter().any(|name| name == &note || name == basename) {
                return true;
            }
        }
        rest = &after[close + 2..];
    }
    false
}

/// A context row's text: the line trimmed, cut at a word boundary
/// past 160 chars so one huge line cannot stretch the section.
fn bounded_context(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.chars().count() <= 160 {
        return trimmed.to_string();
    }
    let cut: String = trimmed.chars().take(160).collect();
    match cut.rsplit_once(' ') {
        Some((before, _)) if !before.is_empty() => format!("{before}…"),
        _ => format!("{cut}…"),
    }
}

/// What the in-document section's header says, counts included —
/// the same words whether the section is collapsed or open, so the
/// collapsed bar still answers "is anything linking here?".
pub(crate) fn backlinks_header(linked: usize, unlinked: usize) -> String {
    match (linked, unlinked) {
        (0, 0) => "Backlinks".to_string(),
        (linked, 0) => format!("Backlinks · {linked} linked"),
        (0, unlinked) => format!("Backlinks · {unlinked} unlinked"),
        (linked, unlinked) => format!("Backlinks · {linked} linked · {unlinked} unlinked"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headings(spec: &[(usize, u8, &str)]) -> Vec<Heading> {
        spec.iter()
            .map(|(block, level, text)| Heading {
                block: *block,
                level: *level,
                text: text.to_string(),
            })
            .collect()
    }

    fn sample() -> Vec<Heading> {
        headings(&[
            (0, 1, "Atlas"),
            (2, 2, "Research"),
            (4, 3, "Sources"),
            (6, 3, "Methods"),
            (8, 2, "Plan"),
            (10, 3, "Milestones"),
            (12, 1, "Appendix"),
        ])
    }

    #[test]
    fn preview_delay_snaps_to_offered_choices() {
        assert_eq!(preview_delay_choice(500), 500);
        assert_eq!(preview_delay_choice(0), 500);
        assert_eq!(preview_delay_choice(900), 1000);
        assert_eq!(preview_delay_choice(99_999), 1500);
        assert_eq!(preview_extra_delay_ms(500), 0);
        assert_eq!(preview_extra_delay_ms(1000), 500);
        assert_eq!(preview_extra_delay_ms(1500), 1000);
    }

    #[test]
    fn preview_gate_honours_enabled_and_ctrl() {
        assert!(preview_allowed(true, false, false, false));
        assert!(!preview_allowed(false, false, true, true));
        assert!(!preview_allowed(true, true, false, false));
        assert!(preview_allowed(true, true, true, false));
        assert!(preview_allowed(true, true, false, true));
    }

    #[test]
    fn preview_title_names_the_fragment() {
        assert_eq!(preview_title("Atlas", None, None), "Atlas");
        assert_eq!(
            preview_title("Atlas", Some("Research"), None),
            "Atlas › Research"
        );
        assert_eq!(
            preview_title("Atlas", Some("Research"), Some("quote")),
            "Atlas › ^quote"
        );
    }

    #[test]
    fn preview_truncation_only_when_cut() {
        assert_eq!(preview_truncation(PREVIEW_MAX_BLOCKS), None);
        let note = preview_truncation(PREVIEW_MAX_BLOCKS + 30).unwrap_or_default();
        assert!(note.contains("150"), "{note}");
    }

    #[test]
    fn outline_filter_is_case_insensitive_substring() {
        let rows = outline_rows(&sample(), "re", &HashSet::new(), None);
        let texts: Vec<&str> = rows.iter().map(|row| row.heading.text.as_str()).collect();
        assert_eq!(texts, ["Research"]);
        let rows = outline_rows(&sample(), "s", &HashSet::new(), None);
        let texts: Vec<&str> = rows.iter().map(|row| row.heading.text.as_str()).collect();
        assert_eq!(
            texts,
            ["Atlas", "Research", "Sources", "Methods", "Milestones"]
        );
        // Empty/whitespace query shows everything.
        assert_eq!(
            outline_rows(&sample(), "  ", &HashSet::new(), None).len(),
            7
        );
        assert!(outline_rows(&sample(), "zzz", &HashSet::new(), None).is_empty());
    }

    #[test]
    fn outline_fold_hides_deeper_headings_only() {
        let folded: HashSet<usize> = [2].into_iter().collect();
        let rows = outline_rows(&sample(), "", &folded, None);
        let texts: Vec<&str> = rows.iter().map(|row| row.heading.text.as_str()).collect();
        assert_eq!(
            texts,
            ["Atlas", "Research", "Plan", "Milestones", "Appendix"]
        );
        assert!(rows[1].folded && rows[1].has_children);
        assert!(!rows[0].folded && rows[0].has_children);
        // A leaf heading has no chevron to earn.
        let rows = outline_rows(&sample(), "", &HashSet::new(), None);
        assert!(!rows[2].has_children);
        assert!(rows[4].has_children);
    }

    #[test]
    fn outline_filter_wins_over_folding() {
        // Sources is folded away under Research, but a search for it
        // must still find it.
        let folded: HashSet<usize> = [2].into_iter().collect();
        let rows = outline_rows(&sample(), "sources", &folded, None);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].heading.text, "Sources");
    }

    #[test]
    fn current_heading_follows_the_block() {
        let all = sample();
        assert_eq!(current_heading(&all, 0), Some(0));
        assert_eq!(current_heading(&all, 5), Some(4));
        assert_eq!(current_heading(&all, 11), Some(10));
        assert_eq!(current_heading(&all, 999), Some(12));
        let late = headings(&[(3, 1, "Late")]);
        assert_eq!(current_heading(&late, 2), None);
        // The row flag lands on exactly that heading.
        let rows = outline_rows(&sample(), "", &HashSet::new(), Some(8));
        let current: Vec<&str> = rows
            .iter()
            .filter(|row| row.current)
            .map(|row| row.heading.text.as_str())
            .collect();
        assert_eq!(current, ["Plan"]);
    }

    #[test]
    fn linked_contexts_find_every_spelling() {
        let body = "# Log\n\
                    Saw [[Atlas]] today.\n\
                    And [[atlas|the project]] plus [[Atlas#Research]].\n\
                    A block link [[Atlas^quote]] and an embed ![[Atlas]].\n\
                    Path spelling [[projects/Atlas]] counts.\n\
                    But [[Atlas2]] and [[Not Atlas]] do not.\n\
                    Plain Atlas prose is not a link.\n\
                    ```\n\
                    [[Atlas]] in a fence is an example.\n\
                    ```\n";
        let rows = linked_contexts(body, &["Atlas".to_string()]);
        let lines: Vec<usize> = rows.iter().map(|row| row.line).collect();
        assert_eq!(lines, [2, 3, 4, 5]);
        assert_eq!(rows[0].context, "Saw [[Atlas]] today.");
    }

    #[test]
    fn linked_contexts_honour_aliases_and_bound_rows() {
        let long = format!("[[Plan]] {}", "word ".repeat(80));
        let rows = linked_contexts(&long, &["Atlas".into(), "Plan".into()]);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].context.chars().count() <= 161);
        assert!(rows[0].context.ends_with('…'));
        assert!(linked_contexts("[[Atlas]]", &[]).is_empty());
        assert!(linked_contexts("[[Atlas]]", &["  ".into()]).is_empty());
    }

    #[test]
    fn backlinks_header_counts_both_kinds() {
        assert_eq!(backlinks_header(0, 0), "Backlinks");
        assert_eq!(backlinks_header(3, 0), "Backlinks · 3 linked");
        assert_eq!(backlinks_header(0, 2), "Backlinks · 2 unlinked");
        assert_eq!(backlinks_header(3, 2), "Backlinks · 3 linked · 2 unlinked");
    }
}
