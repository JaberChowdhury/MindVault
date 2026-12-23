//! Obsidian-style breadcrumb segments + per-pane navigation history
//! helpers (MD 2026-12-23: the lone back/forward boxes were useless;
//! Obsidian pairs small arrows with the vault-relative path).
//!
//! Pure logic only — painting lives in `app/paint.rs`, so segment
//! building, overflow collapse and history targets are unit-tested
//! without a window.

use std::path::{Path, PathBuf};

/// One breadcrumb segment: a folder on the way to the current file,
/// or the current file itself (always last).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Segment {
    pub(crate) label: String,
    /// Vault-relative path this segment names (folder or file).
    pub(crate) rel: PathBuf,
    pub(crate) current: bool,
}

/// Segments for a vault-relative file path: every parent folder,
/// then the file. `title` is the display name for the file (note
/// title, usually the stem); folders show their real names.
/// A pathless (unsaved) note is just its title.
pub(crate) fn segments(rel: Option<&Path>, title: &str) -> Vec<Segment> {
    let Some(rel) = rel else {
        return vec![Segment {
            label: title.to_string(),
            rel: PathBuf::new(),
            current: true,
        }];
    };
    let mut out = Vec::new();
    let mut acc = PathBuf::new();
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    for (i, part) in parts.iter().enumerate() {
        acc.push(part);
        let current = i + 1 == parts.len();
        out.push(Segment {
            label: if current {
                title.to_string()
            } else {
                part.clone()
            },
            rel: acc.clone(),
            current,
        });
    }
    if out.is_empty() {
        out.push(Segment {
            label: title.to_string(),
            rel: PathBuf::new(),
            current: true,
        });
    }
    out
}

/// What the bar paints after overflow collapse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Crumb {
    /// Index into the segment list.
    Segment(usize),
    /// Hidden middle segments (indices), behind a `…` menu.
    Ellipsis(Vec<usize>),
}

/// Estimated painted width of a segment at the bar's 12.5px text:
/// ~6.5px per char, capped because long labels ellipsize in paint.
fn est_width(label: &str) -> f32 {
    (label.chars().count() as f32 * 6.5 + 10.0).min(190.0)
}

/// Collapse `segments` to fit `budget` px (the space left for the
/// breadcrumb itself). Obsidian keeps the current note and its
/// parent visible and folds the middle behind `…`; we also keep
/// the first folder when it fits, so the path still reads
/// `Academic / … / final / available codes`.
pub(crate) fn collapse(segments: &[Segment], budget: f32) -> Vec<Crumb> {
    let sep = 14.0; // " / " at bar size
    let total: f32 = segments.iter().map(|s| est_width(&s.label)).sum::<f32>()
        + sep * segments.len().saturating_sub(1) as f32;
    if total <= budget || segments.len() <= 2 {
        return (0..segments.len()).map(Crumb::Segment).collect();
    }
    let last = segments.len() - 1;
    // Always: parent + current. Add the first folder if it fits.
    let mut keep: Vec<usize> = vec![last - 1, last];
    let ellipsis_w = 26.0;
    let width_of = |keep: &[usize]| -> f32 {
        keep.iter()
            .map(|&i| est_width(&segments[i].label))
            .sum::<f32>()
            + ellipsis_w
            + sep * keep.len() as f32
    };
    if width_of(&keep) + est_width(&segments[0].label) + sep <= budget {
        keep.insert(0, 0);
    }
    // Grow back toward the middle while there is room: prefer
    // segments nearest the current note (most context first).
    loop {
        let hidden: Vec<usize> = (0..segments.len()).filter(|i| !keep.contains(i)).collect();
        let Some(&next) = hidden.iter().max() else {
            break;
        };
        let mut trial = keep.clone();
        trial.push(next);
        trial.sort_unstable();
        if width_of(&trial) > budget {
            break;
        }
        keep = trial;
    }
    let hidden: Vec<usize> = (0..segments.len()).filter(|i| !keep.contains(i)).collect();
    if hidden.is_empty() {
        return keep.into_iter().map(Crumb::Segment).collect();
    }
    // Ellipsis sits where the first hidden segment was.
    let mut out = Vec::new();
    let mut placed = false;
    for &i in &keep {
        if !placed && i > hidden[0] {
            out.push(Crumb::Ellipsis(hidden.clone()));
            placed = true;
        }
        out.push(Crumb::Segment(i));
    }
    if !placed {
        out.push(Crumb::Ellipsis(hidden));
    }
    out
}

/// Where back/forward lands: the nearest entry in that direction
/// that still resolves (`alive`), skipping deleted notes. Returns
/// the history index to move `at` to.
pub(crate) fn history_target<T>(
    entries: &[T],
    at: usize,
    back: bool,
    alive: impl Fn(&T) -> bool,
) -> Option<usize> {
    if entries.is_empty() {
        return None;
    }
    if back {
        (0..at.min(entries.len()))
            .rev()
            .find(|&i| alive(&entries[i]))
    } else {
        ((at + 1)..entries.len()).find(|&i| alive(&entries[i]))
    }
}

/// Indices for the back/forward history dropdown: every live entry
/// on that side, nearest first, capped so the menu stays a menu.
pub(crate) fn history_menu<T>(
    entries: &[T],
    at: usize,
    back: bool,
    alive: impl Fn(&T) -> bool,
) -> Vec<usize> {
    const CAP: usize = 15;
    let mut out: Vec<usize> = if back {
        (0..at.min(entries.len())).rev().collect()
    } else {
        ((at + 1)..entries.len()).collect()
    };
    out.retain(|&i| alive(&entries[i]));
    out.truncate(CAP);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deep() -> Vec<Segment> {
        segments(
            Some(Path::new(
                "Academic/7th semister/operating system/final/available codes.md",
            )),
            "available codes",
        )
    }

    #[test]
    fn segments_are_folders_then_current_title() {
        let segs = deep();
        let labels: Vec<&str> = segs.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Academic",
                "7th semister",
                "operating system",
                "final",
                "available codes"
            ]
        );
        assert!(segs.last().unwrap().current);
        assert!(segs[..4].iter().all(|s| !s.current));
        assert_eq!(segs[1].rel, PathBuf::from("Academic/7th semister"));
        assert_eq!(
            segs[4].rel,
            PathBuf::from("Academic/7th semister/operating system/final/available codes.md")
        );
    }

    #[test]
    fn root_and_pathless_notes_are_one_segment() {
        assert_eq!(segments(Some(Path::new("note.md")), "note").len(), 1);
        let unsaved = segments(None, "Untitled");
        assert_eq!(unsaved.len(), 1);
        assert_eq!(unsaved[0].label, "Untitled");
        assert!(unsaved[0].current);
    }

    #[test]
    fn collapse_keeps_parent_and_current_behind_ellipsis() {
        let segs = deep();
        // Roomy: everything paints.
        assert_eq!(collapse(&segs, 2000.0).len(), 5);
        // Narrow: parent + current survive, middle folds.
        let crumbs = collapse(&segs, 260.0);
        assert!(crumbs.contains(&Crumb::Segment(3)), "{crumbs:?}");
        assert!(crumbs.contains(&Crumb::Segment(4)), "{crumbs:?}");
        assert!(
            crumbs
                .iter()
                .any(|c| matches!(c, Crumb::Ellipsis(h) if !h.is_empty())),
            "{crumbs:?}"
        );
        // Every segment is either painted or in the ellipsis menu.
        let mut seen: Vec<usize> = Vec::new();
        for crumb in &crumbs {
            match crumb {
                Crumb::Segment(i) => seen.push(*i),
                Crumb::Ellipsis(h) => seen.extend(h),
            }
        }
        seen.sort_unstable();
        assert_eq!(seen, [0, 1, 2, 3, 4]);
        // Two segments never collapse.
        let two = segments(Some(Path::new("a/b.md")), "b");
        assert_eq!(collapse(&two, 10.0).len(), 2);
    }

    #[test]
    fn history_target_skips_dead_entries() {
        let entries = ["a", "gone", "b", "c"];
        let alive = |e: &&str| *e != "gone";
        assert_eq!(history_target(&entries, 3, true, alive), Some(2));
        assert_eq!(history_target(&entries, 2, true, alive), Some(0));
        assert_eq!(history_target(&entries, 0, true, alive), None);
        assert_eq!(history_target(&entries, 0, false, alive), Some(2));
        assert_eq!(history_target(&entries, 3, false, alive), None);
        assert_eq!(history_target::<&str>(&[], 0, true, |_| true), None);
    }

    #[test]
    fn history_menu_is_nearest_first_and_capped() {
        let entries: Vec<i32> = (0..40).collect();
        let back = history_menu(&entries, 39, true, |_| true);
        assert_eq!(back.len(), 15);
        assert_eq!(back[0], 38);
        let fwd = history_menu(&entries, 0, false, |e| *e % 2 == 0);
        assert_eq!(fwd[0], 2);
    }
}
