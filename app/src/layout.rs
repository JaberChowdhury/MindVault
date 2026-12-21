//! Split-pane layout and named workspaces: the pure, persisted shape.
//!
//! The app supports two editor panes (Obsidian's split right / split
//! down). Nested splits, drag-a-tab-between-panes (Bezel's
//! `ui::docking`/`ui::drag` could host that later), dockable sidebars,
//! and stacked tabs are not implemented yet; everything here is shaped
//! so a second pane is the only special case, and the live layout is
//! auto-saved into the per-vault state on every change (write-through),
//! exactly like Obsidian's workspace auto-save.
//!
//! Paths in here are vault-relative strings, matching `vault_config`:
//! a layout travels with the vault folder. This module is pure data +
//! arithmetic so serialize/restore can be tested without a window.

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
            },
            second: Some(PaneLayout {
                tabs: vec!["c.md".into()],
                active: Some("c.md".into()),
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
    fn same_note_may_live_in_both_panes() {
        let layout = Layout {
            first: PaneLayout {
                tabs: vec!["a.md".into()],
                active: Some("a.md".into()),
            },
            second: Some(PaneLayout {
                tabs: vec!["a.md".into()],
                active: Some("a.md".into()),
            }),
            ..Layout::default()
        }
        .sanitized();
        assert!(layout.is_split());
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
    fn workspace_list_round_trips_through_json() {
        let workspaces = vec![Workspace {
            name: "Review".into(),
            layout: split_layout(),
        }];
        let json = serde_json::to_string(&workspaces).unwrap();
        let restored: Vec<Workspace> = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, workspaces);
    }
}
