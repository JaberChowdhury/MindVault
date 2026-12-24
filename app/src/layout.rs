//! Split-pane layout and named workspaces: the pure, persisted shape.
//!
//! The app supports two editor panes (Obsidian's split right / split
//! down), each with pinned tabs, stacked (sliding) mode and named
//! tab groups (see `tab_state.rs` for the live form). Tabs drag
//! between panes on Bezel's `ui::docking` (centre joins, edge
//! splits/re-axes; two panes is the model, so no nesting), and
//! [`effective_sidebars`] is the responsive rule that shrinks then
//! auto-hides the sidebars before the editor is squeezed. The live
//! layout is auto-saved into the per-vault state on every change
//! (write-through), exactly like Obsidian's workspace auto-save.
//!
//! Paths in here are vault-relative strings, matching `vault_config`:
//! a layout travels with the vault folder. This module is pure data +
//! arithmetic so serialize/restore can be tested without a window.

/// Persisted tab identity for the vault-statistics center tab.
/// It rides `PaneLayout::tabs` beside vault-relative note paths;
/// the scheme makes collision with a real relative path
/// impossible, and restore resolves it before path lookup.
pub(crate) const STATS_TAB_PATH: &str = "mindvault://statistics";

/// Which way the second pane sits from the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SplitAxis {
    /// Second pane to the right ("Split right").
    Right,
    /// Second pane below ("Split down").
    Down,
}

impl SplitAxis {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            SplitAxis::Right => "right",
            SplitAxis::Down => "down",
        }
    }
}

/// One pane's tabs: vault-relative note paths in strip order, plus the
/// path in front. The same path may appear in both panes (a split
/// duplicates the active note, as Obsidian does) but never twice in
/// one pane — [`PaneLayout::sanitized`] enforces that on restore.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PaneLayout {
    #[serde(default)]
    pub(crate) tabs: Vec<String>,
    #[serde(default)]
    pub(crate) active: Option<String>,
    /// Pinned tab paths (subset of `tabs`): refuse close, survive
    /// close-all. Absent in state files from before pinned tabs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pinned: Vec<String>,
    /// Stacked tabs (Obsidian's sliding panes) for this pane.
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) stacked: bool,
    /// Named/coloured tab groups in this pane.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) groups: Vec<crate::tab_state::TabGroup>,
    /// Tab path -> group id.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) group_assignments: std::collections::BTreeMap<String, String>,
    /// Tab path -> view mode (`blocks` / `live` / `source` /
    /// `reading`), stored for every tab so an explicit block
    /// editor tab survives a live-preview/source default. Per-tab
    /// mode memory, Obsidian-style: a tab left in reading view
    /// reopens in reading view. Absent in state files from before
    /// Wave 10; a legacy `live-preview` value (the pre-split name
    /// of the block editor) is normalized to `blocks` by
    /// [`PaneLayout::sanitized`].
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) modes: std::collections::BTreeMap<String, String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl PaneLayout {
    pub(crate) fn sanitized(mut self) -> Self {
        let mut seen: Vec<String> = Vec::new();
        self.tabs.retain(|tab| {
            if tab.is_empty() || seen.contains(tab) {
                false
            } else {
                seen.push(tab.clone());
                true
            }
        });
        if self
            .active
            .as_ref()
            .is_none_or(|active| !self.tabs.contains(active))
        {
            self.active = self.tabs.first().cloned();
        }
        // Pins only for tabs that survived, deduped.
        let mut pinned_seen: Vec<String> = Vec::new();
        self.pinned.retain(|pin| {
            if !self.tabs.contains(pin) || pinned_seen.contains(pin) {
                false
            } else {
                pinned_seen.push(pin.clone());
                true
            }
        });
        // Groups: unique ids, bounded count/name; assignments only
        // for surviving tabs into surviving groups; a group nobody
        // is assigned to (its notes were deleted or never had
        // paths) does not persist as an empty chip.
        let mut group_seen: Vec<String> = Vec::new();
        self.groups.retain_mut(|group| {
            group.name = group
                .name
                .trim()
                .chars()
                .take(crate::tab_state::MAX_GROUP_NAME)
                .collect();
            if group.id.is_empty()
                || group.name.is_empty()
                || group_seen.contains(&group.id)
                || group_seen.len() >= crate::tab_state::MAX_GROUPS
            {
                false
            } else {
                group_seen.push(group.id.clone());
                true
            }
        });
        self.group_assignments
            .retain(|tab, group_id| self.tabs.contains(tab) && group_seen.contains(group_id));
        let used: Vec<String> = self.group_assignments.values().cloned().collect();
        self.groups.retain(|group| used.contains(&group.id));
        // View modes only for surviving tabs, and only spellings
        // that name a face. The legacy `live-preview` (the
        // block editor's pre-split name) normalizes to `blocks`
        // so the next write is unambiguous; true live preview
        // stores as `live`.
        let tabs = &self.tabs;
        self.modes.retain(|tab, mode| {
            if mode == "live-preview" {
                *mode = "blocks".to_string();
            }
            tabs.contains(tab) && matches!(mode.as_str(), "blocks" | "live" | "source" | "reading")
        });
        self
    }
}

/// A whole window layout: panes plus sidebars. This is both the
/// auto-saved live layout and the body of a named workspace.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Layout {
    #[serde(default)]
    pub(crate) first: PaneLayout,
    /// `None` (or an empty pane) means a single pane.
    #[serde(default)]
    pub(crate) second: Option<PaneLayout>,
    #[serde(default = "default_axis")]
    pub(crate) axis: SplitAxis,
    /// Share of the split given to the first pane, 0.15..=0.85.
    #[serde(default = "default_ratio")]
    pub(crate) ratio: f32,
    /// Whether the second pane held the keyboard.
    #[serde(default)]
    pub(crate) focused_second: bool,
    #[serde(default = "default_true")]
    pub(crate) left_open: bool,
    #[serde(default = "default_left_width")]
    pub(crate) left_width: f32,
    #[serde(default)]
    pub(crate) left_view: Option<String>,
    #[serde(default = "default_true")]
    pub(crate) right_open: bool,
    #[serde(default = "default_right_width")]
    pub(crate) right_width: f32,
    #[serde(default)]
    pub(crate) right_tab: Option<String>,
}

fn default_axis() -> SplitAxis {
    SplitAxis::Right
}
fn default_ratio() -> f32 {
    0.5
}
fn default_true() -> bool {
    true
}
fn default_left_width() -> f32 {
    342.0
}
fn default_right_width() -> f32 {
    250.0
}

/// The narrowest the editor column may be squeezed to before the
/// sidebars give way instead. Below this a note wraps a word (or a
/// character) per line — the Wave 6 scenario audit's 760px window,
/// where fixed 342+250px sidebars left the editor ~120px.
pub(crate) const EDITOR_MIN_WIDTH: f32 = 360.0;
/// One split pane's minimum (the `ui::split` divider enforces it);
/// a side-by-side split needs two of these plus the handle.
pub(crate) const PANE_MIN_WIDTH: f32 = 220.0;
/// The narrowest a sidebar paints at when the window squeezes it.
/// Below this its header controls clip, so it auto-hides instead
/// (right first, then left) until the window widens again.
pub(crate) const SIDEBAR_EFFECTIVE_MIN: f32 = 168.0;

/// Compact-window breakpoints (low-res / old-aspect laptops:
/// 800x600, 1024x768, 1280x800, 1366x768). Pure arithmetic on the
/// window width the paint already has — no per-frame cost, and
/// stored widths/open flags are never touched, so widening past
/// a breakpoint restores the user's layout exactly. At and above
/// 1280 nothing here changes the layout at all.
pub(crate) const COMPACT_WIDTH: f32 = 1280.0;

/// Sidebar caps at compact widths: (left cap, right cap when both
/// are open). `None` right cap = the inspector auto-hides while
/// both are open (it still paints, capped, when it is the only
/// sidebar open — the user asked for it explicitly). Without
/// this, 800px painted ribbon+228+168 of chrome and squeezed the
/// editor to its 360 floor; capped, the editor keeps ~550px.
fn compact_sidebar_caps(window_width: f32) -> (f32, Option<f32>) {
    if window_width < 900.0 {
        (200.0, None)
    } else if window_width < 1150.0 {
        (240.0, None)
    } else if window_width < COMPACT_WIDTH {
        (280.0, Some(200.0))
    } else {
        (460.0, Some(460.0))
    }
}

/// Rows a palette/switcher card may show at this window height:
/// the full 12 on normal windows, fewer on short ones so the
/// card (header + rows + footer) never runs off the bottom
/// (12 rows overflowed a 600px window, footer unreachable).
pub(crate) fn palette_visible_rows(window_height: f32) -> usize {
    if !window_height.is_finite() || window_height >= 760.0 {
        12
    } else if window_height >= 640.0 {
        10
    } else {
        8
    }
}


/// The sidebar widths to actually paint at `window_width`, given the
/// stored (user-chosen) widths of the open sidebars. Purely a paint
/// decision: stored widths and open flags are untouched, so widening
/// the window restores exactly what the user had — nothing here is
/// persisted. `editor_min` is [`EDITOR_MIN_WIDTH`], or two panes'
/// worth when split side by side.
///
/// Rules, in order: both sidebars at their stored width while the
/// editor keeps its minimum; then both shrink proportionally (never
/// below [`SIDEBAR_EFFECTIVE_MIN`]); then the right sidebar
/// auto-hides, then the left.
pub(crate) fn effective_sidebars(
    window_width: f32,
    ribbon_width: f32,
    left: Option<f32>,
    right: Option<f32>,
    editor_min: f32,
) -> (Option<f32>, Option<f32>) {
    let sane = |width: Option<f32>| {
        width
            .filter(|w| w.is_finite() && *w > 0.0)
            .map(|w| w.min(460.0))
    };
    let (left, right) = (sane(left), sane(right));
    if !window_width.is_finite() {
        return (left, right);
    }
    // Compact caps first (see `compact_sidebar_caps`): shrink the
    // explorer, auto-hide the inspector while both are open, so
    // the editor — the point of the app — keeps a usable measure
    // on small screens instead of its bare minimum.
    let (left_cap, right_cap) = compact_sidebar_caps(window_width);
    let left = left.map(|width| width.min(left_cap));
    let right = match (left, right, right_cap) {
        (Some(_), Some(_), None) => None,
        (_, Some(width), Some(cap)) => Some(width.min(cap)),
        (_, Some(width), None) => Some(width.min(left_cap)),
        (_, None, _) => None,
    };
    let budget = window_width - ribbon_width - editor_min;
    if budget < SIDEBAR_EFFECTIVE_MIN {
        return (None, None);
    }
    match (left, right) {
        (None, None) => (None, None),
        (Some(width), None) => (Some(width.min(budget)), None),
        (None, Some(width)) => (None, Some(width.min(budget))),
        (Some(left), Some(right)) => {
            if left + right <= budget {
                return (Some(left), Some(right));
            }
            if budget < 2.0 * SIDEBAR_EFFECTIVE_MIN {
                // No room for both at their floor: the inspector
                // (right) gives way first, as Obsidian's does.
                return (Some(left.min(budget)), None);
            }
            // Proportional shrink, then lift whichever fell below
            // the floor and take the difference off the other.
            let scale = budget / (left + right);
            let mut shrunk_left = left * scale;
            let mut shrunk_right = right * scale;
            if shrunk_left < SIDEBAR_EFFECTIVE_MIN {
                shrunk_left = SIDEBAR_EFFECTIVE_MIN;
                shrunk_right = budget - shrunk_left;
            } else if shrunk_right < SIDEBAR_EFFECTIVE_MIN {
                shrunk_right = SIDEBAR_EFFECTIVE_MIN;
                shrunk_left = budget - shrunk_right;
            }
            (Some(shrunk_left), Some(shrunk_right))
        }
    }
}

/// Clamp a split ratio to something both panes can live with; a NaN or
/// infinite ratio from a hand-edited state file becomes an even split.
pub(crate) fn clamp_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(0.15, 0.85)
    } else {
        0.5
    }
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            first: PaneLayout::default(),
            second: None,
            axis: SplitAxis::Right,
            ratio: 0.5,
            focused_second: false,
            left_open: true,
            left_width: default_left_width(),
            left_view: None,
            right_open: true,
            right_width: default_right_width(),
            right_tab: None,
        }
    }
}

impl Layout {
    /// Make a restored layout safe to apply: dedupe tabs, drop an
    /// empty second pane (and its focus), clamp the ratio.
    pub(crate) fn sanitized(mut self) -> Self {
        self.first = self.first.sanitized();
        self.second = self
            .second
            .map(PaneLayout::sanitized)
            .filter(|pane| !pane.tabs.is_empty());
        if self.second.is_none() {
            self.focused_second = false;
        }
        self.ratio = clamp_ratio(self.ratio);
        self
    }

    pub(crate) fn is_split(&self) -> bool {
        self.second
            .as_ref()
            .is_some_and(|pane| !pane.tabs.is_empty())
    }
}

/// One named workspace (Obsidian's Workspaces plugin): a layout the
/// user saved under a name, per vault.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Workspace {
    pub(crate) name: String,
    pub(crate) layout: Layout,
}

/// Save `layout` under `name`, replacing a same-named workspace
/// (case-insensitive, like Obsidian's overwrite prompt resolves to).
/// Returns the stored name; `None` for a blank name.
pub(crate) fn upsert_workspace(
    workspaces: &mut Vec<Workspace>,
    name: &str,
    layout: Layout,
) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(existing) = workspaces
        .iter_mut()
        .find(|workspace| workspace.name.eq_ignore_ascii_case(name))
    {
        existing.layout = layout;
        return Some(existing.name.clone());
    }
    workspaces.push(Workspace {
        name: name.to_string(),
        layout,
    });
    Some(name.to_string())
}

/// Remove the workspace called `name` (case-insensitive).
pub(crate) fn remove_workspace(workspaces: &mut Vec<Workspace>, name: &str) -> bool {
    let before = workspaces.len();
    workspaces.retain(|workspace| !workspace.name.eq_ignore_ascii_case(name.trim()));
    workspaces.len() != before
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn split_layout() -> Layout {
        Layout {
            first: PaneLayout {
                tabs: vec!["a.md".into(), "sub/b.md".into()],
                active: Some("sub/b.md".into()),
                ..PaneLayout::default()
            },
            second: Some(PaneLayout {
                tabs: vec!["c.md".into()],
                active: Some("c.md".into()),
                ..PaneLayout::default()
            }),
            axis: SplitAxis::Down,
            ratio: 0.35,
            focused_second: true,
            left_open: false,
            left_width: 300.0,
            left_view: Some("tags".into()),
            right_open: true,
            right_width: 280.0,
            right_tab: Some("links".into()),
        }
    }

    #[test]
    fn layout_serializes_and_restores_exactly() {
        let layout = split_layout();
        let json = serde_json::to_string(&layout).unwrap();
        let restored: Layout = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, layout);
        assert!(restored.is_split());
        assert_eq!(restored.axis.as_str(), "down");
    }

    #[test]
    fn legacy_empty_object_restores_as_single_pane_defaults() {
        let restored: Layout = serde_json::from_str("{}").unwrap();
        assert_eq!(restored, Layout::default());
        assert!(!restored.is_split());
    }

    #[test]
    fn sanitize_dedupes_clamps_and_drops_empty_second_pane() {
        let layout = Layout {
            first: PaneLayout {
                tabs: vec!["a.md".into(), "a.md".into(), "".into()],
                active: Some("gone.md".into()),
                ..PaneLayout::default()
            },
            second: Some(PaneLayout::default()),
            ratio: f32::NAN,
            focused_second: true,
            ..Layout::default()
        }
        .sanitized();
        assert_eq!(layout.first.tabs, vec!["a.md".to_string()]);
        assert_eq!(layout.first.active.as_deref(), Some("a.md"));
        assert!(layout.second.is_none());
        assert!(!layout.focused_second);
        assert_eq!(layout.ratio, 0.5);
        assert_eq!(clamp_ratio(0.01), 0.15);
        assert_eq!(clamp_ratio(0.99), 0.85);
        assert_eq!(clamp_ratio(f32::INFINITY), 0.5);
    }

    #[test]
    fn tab_view_modes_round_trip_and_sanitize() {
        // All four faces persist, including the default block
        // editor: an explicit blocks tab must survive a
        // live-preview/source default editing mode. The legacy
        // `live-preview` spelling normalizes to `blocks` (it was
        // the block editor's pre-split name), true live preview
        // stores as `live`, and unknown spellings / modes for
        // gone tabs drop out.
        let pane = PaneLayout {
            tabs: vec![
                "a.md".into(),
                "b.md".into(),
                "c.md".into(),
                "d.md".into(),
                "e.md".into(),
                "f.md".into(),
            ],
            active: Some("a.md".into()),
            modes: [
                ("a.md".to_string(), "blocks".to_string()),
                ("b.md".to_string(), "live".to_string()),
                ("c.md".to_string(), "source".to_string()),
                ("d.md".to_string(), "reading".to_string()),
                ("e.md".to_string(), "live-preview".to_string()),
                ("f.md".to_string(), "bogus".to_string()),
                ("gone.md".to_string(), "reading".to_string()),
            ]
            .into_iter()
            .collect(),
            ..PaneLayout::default()
        }
        .sanitized();
        assert_eq!(pane.modes.len(), 5);
        assert_eq!(pane.modes.get("a.md").map(String::as_str), Some("blocks"));
        assert_eq!(pane.modes.get("b.md").map(String::as_str), Some("live"));
        assert_eq!(pane.modes.get("c.md").map(String::as_str), Some("source"));
        assert_eq!(pane.modes.get("d.md").map(String::as_str), Some("reading"));
        assert_eq!(pane.modes.get("e.md").map(String::as_str), Some("blocks"));
        assert!(!pane.modes.contains_key("f.md"));
        // Every stored spelling parses back to its face.
        for (path, face) in [
            ("a.md", crate::reading::ViewMode::Blocks),
            ("b.md", crate::reading::ViewMode::LivePreview),
            ("c.md", crate::reading::ViewMode::Source),
            ("d.md", crate::reading::ViewMode::Reading),
            ("e.md", crate::reading::ViewMode::Blocks),
        ] {
            assert_eq!(
                crate::reading::ViewMode::parse(&pane.modes[path]),
                face,
                "{path}"
            );
        }
        let json = serde_json::to_string(&pane).unwrap();
        assert!(!json.contains("live-preview"), "{json}");
        let restored: PaneLayout = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, pane);
        // Legacy pane JSON (no modes field) still loads; tabs
        // take the default editing face on restore.
        let legacy: PaneLayout =
            serde_json::from_str(r#"{"tabs":["a.md"],"active":"a.md"}"#).unwrap();
        assert!(legacy.modes.is_empty());
        // A pane with no modes writes no modes key.
        let plain = serde_json::to_string(&PaneLayout {
            tabs: vec!["a.md".into()],
            ..PaneLayout::default()
        })
        .unwrap();
        assert!(!plain.contains("modes"), "{plain}");
    }
    #[test]
    fn same_note_may_live_in_both_panes() {
        let layout = Layout {
            first: PaneLayout {
                tabs: vec!["a.md".into()],
                active: Some("a.md".into()),
                ..PaneLayout::default()
            },
            second: Some(PaneLayout {
                tabs: vec!["a.md".into()],
                active: Some("a.md".into()),
                ..PaneLayout::default()
            }),
            ..Layout::default()
        }
        .sanitized();
        assert!(layout.is_split());
    }

    #[test]
    fn statistics_tab_sentinel_round_trips_in_a_pane() {
        // The center statistics tab persists beside note paths,
        // pinned/grouped like any tab, and survives sanitizing.
        let pane = PaneLayout {
            tabs: vec!["a.md".into(), STATS_TAB_PATH.into()],
            active: Some(STATS_TAB_PATH.into()),
            pinned: vec![STATS_TAB_PATH.into()],
            ..PaneLayout::default()
        }
        .sanitized();
        assert_eq!(pane.tabs.len(), 2);
        assert_eq!(pane.active.as_deref(), Some(STATS_TAB_PATH));
        assert_eq!(pane.pinned, vec![STATS_TAB_PATH.to_string()]);
        let json = serde_json::to_string(&pane).unwrap();
        let restored: PaneLayout = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, pane);
    }

    #[test]
    fn workspace_upsert_overwrites_case_insensitively_and_removes() {
        let mut workspaces: Vec<Workspace> = Vec::new();
        assert_eq!(
            upsert_workspace(&mut workspaces, "  Writing ", split_layout()).as_deref(),
            Some("Writing")
        );
        let mut changed = split_layout();
        changed.ratio = 0.7;
        assert_eq!(
            upsert_workspace(&mut workspaces, "writing", changed).as_deref(),
            Some("Writing")
        );
        assert_eq!(workspaces.len(), 1);
        assert_eq!(workspaces[0].layout.ratio, 0.7);
        assert!(upsert_workspace(&mut workspaces, "   ", split_layout()).is_none());
        assert!(remove_workspace(&mut workspaces, "WRITING"));
        assert!(workspaces.is_empty());
        assert!(!remove_workspace(&mut workspaces, "Writing"));
    }

    #[test]
    fn pinned_stacked_groups_round_trip_and_sanitize() {
        use crate::tab_state::{GroupColor, TabGroup};
        let pane = PaneLayout {
            tabs: vec!["a.md".into(), "b.md".into(), "c.md".into()],
            active: Some("b.md".into()),
            pinned: vec!["a.md".into(), "a.md".into(), "gone.md".into()],
            stacked: true,
            groups: vec![
                TabGroup {
                    id: "group-1".into(),
                    name: " Research ".into(),
                    color: GroupColor::Teal,
                    collapsed: true,
                },
                TabGroup {
                    id: "group-2".into(),
                    name: "Empty".into(),
                    color: GroupColor::Red,
                    collapsed: false,
                },
            ],
            group_assignments: [
                ("b.md".to_string(), "group-1".to_string()),
                ("c.md".to_string(), "group-1".to_string()),
                ("gone.md".to_string(), "group-1".to_string()),
                ("a.md".to_string(), "group-999".to_string()),
            ]
            .into_iter()
            .collect(),
            modes: Default::default(),
        }
        .sanitized();
        assert_eq!(pane.pinned, vec!["a.md".to_string()]);
        assert!(pane.stacked);
        assert_eq!(pane.groups.len(), 1, "empty group drops");
        assert_eq!(pane.groups[0].name, "Research");
        assert!(pane.groups[0].collapsed);
        assert_eq!(pane.group_assignments.len(), 2);
        let json = serde_json::to_string(&pane).unwrap();
        let restored: PaneLayout = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, pane);
        // Legacy pane JSON (no pin/stack/group fields) still loads.
        let legacy: PaneLayout =
            serde_json::from_str(r#"{"tabs":["a.md"],"active":"a.md"}"#).unwrap();
        assert!(legacy.pinned.is_empty() && !legacy.stacked && legacy.groups.is_empty());
    }

    #[test]
    fn workspace_list_round_trips_through_json() {
        let workspaces = vec![Workspace {
            name: "Review".into(),
            layout: split_layout(),
        }];
        let json = serde_json::to_string(&workspaces).unwrap();
        let restored: Vec<Workspace> = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, workspaces);
    }

    #[test]
    fn effective_sidebars_keep_stored_widths_when_the_editor_fits() {
        // 1920 wide, ribbon 46, defaults 342+250: editor keeps ~1282.
        let (left, right) =
            effective_sidebars(1920.0, 46.0, Some(342.0), Some(250.0), EDITOR_MIN_WIDTH);
        assert_eq!((left, right), (Some(342.0), Some(250.0)));
        // Closed sidebars stay closed at every width.
        let (left, right) = effective_sidebars(760.0, 46.0, None, None, EDITOR_MIN_WIDTH);
        assert_eq!((left, right), (None, None));
    }

    #[test]
    fn effective_sidebars_compact_caps_keep_editor_usable() {
        // The low-res matrix, both sidebars open at defaults
        // (342+250, ribbon 46): the inspector auto-hides and the
        // explorer caps, so the editor keeps a real measure.
        for (window, want_left, want_right) in [
            (800.0, Some(200.0), None),         // editor 554
            (1024.0, Some(240.0), None),        // editor 738
            (1200.0, Some(280.0), Some(200.0)), // editor 674
            (1280.0, Some(342.0), Some(250.0)), // unchanged >=1280
            (1366.0, Some(342.0), Some(250.0)),
            (1920.0, Some(342.0), Some(250.0)),
        ] {
            let got = effective_sidebars(window, 46.0, Some(342.0), Some(250.0), EDITOR_MIN_WIDTH);
            assert_eq!(got, (want_left, want_right), "window {window}");
        }
        // Inspector alone (explorer closed) still paints, capped.
        let (left, right) = effective_sidebars(800.0, 46.0, None, Some(250.0), EDITOR_MIN_WIDTH);
        assert_eq!((left, right), (None, Some(200.0)));
        // A user-narrowed sidebar is never widened by the caps.
        let (left, _) = effective_sidebars(800.0, 46.0, Some(180.0), None, EDITOR_MIN_WIDTH);
        assert_eq!(left, Some(180.0));
    }

    #[test]
    fn effective_sidebars_hide_right_then_left() {
        // 640: explorer caps at 200, editor keeps 394.
        let (left, right) =
            effective_sidebars(640.0, 46.0, Some(342.0), Some(250.0), EDITOR_MIN_WIDTH);
        assert_eq!((left, right), (Some(200.0), None));
        // 520: neither fits beside a 360 editor.
        let (left, right) =
            effective_sidebars(520.0, 46.0, Some(342.0), Some(250.0), EDITOR_MIN_WIDTH);
        assert_eq!((left, right), (None, None));
        // One sidebar alone caps, then hides.
        let (left, _) = effective_sidebars(700.0, 46.0, Some(342.0), None, EDITOR_MIN_WIDTH);
        assert_eq!(left, Some(200.0));
        let (left, _) = effective_sidebars(520.0, 46.0, Some(342.0), None, EDITOR_MIN_WIDTH);
        assert_eq!(left, None);
    }

    #[test]
    fn effective_sidebars_reserve_two_panes_when_split() {
        // Side-by-side split at 900: inspector hidden, explorer
        // capped, both panes keep well over their 220 minimum.
        let editor_min = 2.0 * PANE_MIN_WIDTH + 12.0;
        let (left, right) = effective_sidebars(900.0, 46.0, Some(342.0), Some(250.0), editor_min);
        assert_eq!((left, right), (Some(240.0), None));
        // Split at 760: same, explorer caps at 200.
        let (left, right) = effective_sidebars(760.0, 46.0, Some(342.0), Some(250.0), editor_min);
        assert_eq!((left, right), (Some(200.0), None));
    }

    #[test]
    fn palette_rows_fit_short_windows() {
        assert_eq!(palette_visible_rows(600.0), 8);
        assert_eq!(palette_visible_rows(768.0), 12);
        assert_eq!(palette_visible_rows(1120.0), 12);
        assert_eq!(palette_visible_rows(f32::NAN), 12);
    }

    #[test]
    fn effective_sidebars_survive_garbage_widths() {
        let (left, right) =
            effective_sidebars(1920.0, 46.0, Some(f32::NAN), Some(-5.0), EDITOR_MIN_WIDTH);
        assert_eq!((left, right), (None, None));
        let (left, right) =
            effective_sidebars(f32::NAN, 46.0, Some(342.0), Some(250.0), EDITOR_MIN_WIDTH);
        assert_eq!((left, right), (Some(342.0), Some(250.0)));
    }
}
