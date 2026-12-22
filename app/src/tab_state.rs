//! Per-pane tab state beyond order/active: pinned tabs, stacked
//! (sliding-panes) mode, and named/coloured tab groups.
//!
//! Bezel's `ui::tabs::Strip` owns order + activation and nothing
//! else (checked: no pin/stack/group in `crates/ui/src/tabs.rs`),
//! so this is the app-layer companion, keyed by the same
//! [`NoteId`]s the strip holds. One [`PaneTabState`] travels with
//! each pane's strip (focused pane on `NotesApp`, the other inside
//! `SplitPane`), swapping on focus exactly like the strips do, so
//! the same note can be pinned in one pane and not the other.
//!
//! Persistence is the path-keyed form in `layout::PaneLayout`
//! (`pinned`, `stacked`, `groups`, `group_assignments`), captured
//! and restored with the rest of the layout — per vault, and in
//! named workspaces too. Pure data + arithmetic here so the rules
//! (close-all respects pinned, collapsed groups keep the active
//! tab visible, …) are testable without a window.

use std::collections::HashMap;

use crate::note_id::NoteId;

/// The group colours on offer. Fixed palette (like Chrome's tab
/// groups) rather than a free picker: a group colour is an
/// identity swatch, and eight distinguishable hues beat a hex
/// field nobody can tell apart at 3px.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum GroupColor {
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
}

impl GroupColor {
    pub(crate) const ALL: [GroupColor; 8] = [
        GroupColor::Red,
        GroupColor::Orange,
        GroupColor::Yellow,
        GroupColor::Green,
        GroupColor::Teal,
        GroupColor::Blue,
        GroupColor::Purple,
        GroupColor::Pink,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            GroupColor::Red => "Red",
            GroupColor::Orange => "Orange",
            GroupColor::Yellow => "Yellow",
            GroupColor::Green => "Green",
            GroupColor::Teal => "Teal",
            GroupColor::Blue => "Blue",
            GroupColor::Purple => "Purple",
            GroupColor::Pink => "Pink",
        }
    }

    /// Swatch hex, legible on both the dark and light themes.
    pub(crate) fn hex(self) -> &'static str {
        match self {
            GroupColor::Red => "#e5484d",
            GroupColor::Orange => "#f76b15",
            GroupColor::Yellow => "#ffb224",
            GroupColor::Green => "#46a758",
            GroupColor::Teal => "#12a594",
            GroupColor::Blue => "#3e8ef7",
            GroupColor::Purple => "#8e4ec6",
            GroupColor::Pink => "#d6409f",
        }
    }

    /// The colour a new group gets when `existing` groups already
    /// exist: cycle the palette so neighbours differ.
    pub(crate) fn for_index(existing: usize) -> GroupColor {
        GroupColor::ALL[existing % GroupColor::ALL.len()]
    }
}

/// One named, coloured tab group in a pane. `id` is stable within
/// the pane (`group-1`, …) and is what assignments and the
/// persisted form key on; the name is display only, so renaming
/// never orphans a member.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TabGroup {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) color: GroupColor,
    #[serde(default)]
    pub(crate) collapsed: bool,
}

/// Longest group name kept, live or restored.
pub(crate) const MAX_GROUP_NAME: usize = 60;
/// Most groups one pane keeps; beyond this the strip is all chips.
pub(crate) const MAX_GROUPS: usize = 32;

/// Pin/stack/group state for one pane's strip.
#[derive(Clone, Debug, Default)]
pub(crate) struct PaneTabState {
    /// Pinned tabs, in pin order. A pinned tab refuses close
    /// (unpin first) and is skipped by close-all/close-others.
    pinned: Vec<NoteId>,
    /// Obsidian's stacked tabs: the pane paints every tab as a
    /// sliding column with a spine instead of one document.
    pub(crate) stacked: bool,
    groups: Vec<TabGroup>,
    /// Tab -> group id. A tab is in at most one group.
    group_of: HashMap<NoteId, String>,
    /// Next group number to mint; never reused within the pane so
    /// a deleted group's id cannot alias a later group.
    next_group: u64,
    /// Synthetic strip ids for group chips. Bezel's reorder bar
    /// wants every painted item keyed in its strip, so a chip
    /// rides the strip as a pseudo-tab with an id no note holds;
    /// minted with the group so it is stable across renders.
    chip_ids: HashMap<String, NoteId>,
}

impl PaneTabState {
    pub(crate) fn is_pinned(&self, id: NoteId) -> bool {
        self.pinned.contains(&id)
    }

    pub(crate) fn pinned(&self) -> &[NoteId] {
        &self.pinned
    }

    /// Pin or unpin; returns the new pinned state.
    pub(crate) fn toggle_pin(&mut self, id: NoteId) -> bool {
        if let Some(at) = self.pinned.iter().position(|pinned| *pinned == id) {
            self.pinned.remove(at);
            false
        } else {
            self.pinned.push(id);
            true
        }
    }

    pub(crate) fn set_pinned(&mut self, id: NoteId, pinned: bool) {
        if pinned && !self.is_pinned(id) {
            self.pinned.push(id);
        } else if !pinned {
            self.pinned.retain(|held| *held != id);
        }
    }

    pub(crate) fn groups(&self) -> &[TabGroup] {
        &self.groups
    }

    pub(crate) fn group(&self, group_id: &str) -> Option<&TabGroup> {
        self.groups.iter().find(|group| group.id == group_id)
    }

    pub(crate) fn group_of(&self, id: NoteId) -> Option<&TabGroup> {
        self.group_of.get(&id).and_then(|gid| self.group(gid))
    }

    /// Create a group (auto-named `Group N`, next palette colour)
    /// and return its id; `None` at [`MAX_GROUPS`].
    pub(crate) fn create_group(&mut self) -> Option<String> {
        if self.groups.len() >= MAX_GROUPS {
            return None;
        }
        self.next_group += 1;
        let id = format!("group-{}", self.next_group);
        // Name from the mint counter, skipping names already taken
        // by a rename so two chips never read the same.
        let mut number = self.next_group;
        while self
            .groups
            .iter()
            .any(|group| group.name == format!("Group {number}"))
        {
            number += 1;
        }
        self.chip_ids.insert(id.clone(), NoteId::next());
        self.groups.push(TabGroup {
            id: id.clone(),
            name: format!("Group {number}"),
            color: GroupColor::for_index(self.groups.len()),
            collapsed: false,
        });
        Some(id)
    }

    /// Restore a persisted group verbatim (capture/apply path).
    /// Keeps the mint counter ahead of any restored `group-N`.
    pub(crate) fn restore_group(&mut self, group: TabGroup) {
        if let Some(number) = group
            .id
            .strip_prefix("group-")
            .and_then(|rest| rest.parse::<u64>().ok())
        {
            self.next_group = self.next_group.max(number);
        }
        if self.group(&group.id).is_none() && self.groups.len() < MAX_GROUPS {
            self.chip_ids
                .entry(group.id.clone())
                .or_insert_with(NoteId::next);
            self.groups.push(group);
        }
    }

    /// Put `id` in `group_id` (or take it out, with `None`).
    /// Unknown groups are refused rather than recorded dangling.
    pub(crate) fn assign(&mut self, id: NoteId, group_id: Option<&str>) -> bool {
        match group_id {
            Some(group_id) if self.group(group_id).is_some() => {
                self.group_of.insert(id, group_id.to_string());
                true
            }
            Some(_) => false,
            None => self.group_of.remove(&id).is_some(),
        }
    }

    pub(crate) fn rename_group(&mut self, group_id: &str, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let name: String = name.chars().take(MAX_GROUP_NAME).collect();
        match self.groups.iter_mut().find(|group| group.id == group_id) {
            Some(group) => {
                group.name = name;
                true
            }
            None => false,
        }
    }

    pub(crate) fn set_group_color(&mut self, group_id: &str, color: GroupColor) -> bool {
        match self.groups.iter_mut().find(|group| group.id == group_id) {
            Some(group) => {
                group.color = color;
                true
            }
            None => false,
        }
    }

    /// Flip a group's collapsed flag; returns the new state, or
    /// `None` for an unknown group.
    pub(crate) fn toggle_collapsed(&mut self, group_id: &str) -> Option<bool> {
        let group = self.groups.iter_mut().find(|group| group.id == group_id)?;
        group.collapsed = !group.collapsed;
        Some(group.collapsed)
    }

    /// Delete a group, ungrouping its members (tabs stay open).
    pub(crate) fn delete_group(&mut self, group_id: &str) -> bool {
        let before = self.groups.len();
        self.groups.retain(|group| group.id != group_id);
        self.group_of.retain(|_, gid| gid != group_id);
        self.chip_ids.remove(group_id);
        self.groups.len() != before
    }

    /// Members of `group_id` in strip order.
    pub(crate) fn members(&self, order: &[NoteId], group_id: &str) -> Vec<NoteId> {
        order
            .iter()
            .copied()
            .filter(|id| self.group_of.get(id).is_some_and(|gid| gid == group_id))
            .collect()
    }

    /// Tabs the strip should paint: collapsed groups hide their
    /// members, except the active tab (the Wave 6 overflow rule —
    /// the tab in front is never the one that disappears) and
    /// pinned tabs (pinning is precisely "keep this reachable").
    /// The group chip itself is painted by the caller from
    /// [`Self::groups`]/[`Self::members`].
    pub(crate) fn visible_tabs(&self, order: &[NoteId], active: Option<NoteId>) -> Vec<NoteId> {
        order
            .iter()
            .copied()
            .filter(|id| {
                Some(*id) == active
                    || self.is_pinned(*id)
                    || !self.group_of(*id).is_some_and(|group| group.collapsed)
            })
            .collect()
    }

    /// Tabs a close-all may close: everything unpinned. Pinned
    /// tabs survive close-all, close-others and close-to-right.
    pub(crate) fn closable<'a>(&'a self, order: &'a [NoteId]) -> impl Iterator<Item = NoteId> + 'a {
        order.iter().copied().filter(|id| !self.is_pinned(*id))
    }

    /// Drop state for tabs no longer in the strip (closed,
    /// deleted, vault switched) and groups left empty by that.
    pub(crate) fn prune(&mut self, order: &[NoteId]) {
        self.pinned.retain(|id| order.contains(id));
        self.group_of.retain(|id, _| order.contains(id));
        let used: Vec<String> = self.group_of.values().cloned().collect();
        self.groups.retain(|group| used.contains(&group.id));
        self.chip_ids.retain(|gid, _| used.contains(gid));
    }

    /// The strip id a group's chip paints under, if it exists.
    pub(crate) fn chip_id(&self, group_id: &str) -> Option<NoteId> {
        self.chip_ids.get(group_id).copied()
    }

    /// Which group a strip id is the chip for, if any.
    pub(crate) fn chip_group(&self, id: NoteId) -> Option<&str> {
        self.chip_ids
            .iter()
            .find(|(_, chip)| **chip == id)
            .map(|(gid, _)| gid.as_str())
    }

    /// Painted strip items in order: each group's chip before its
    /// first visible member, then the visible tabs (collapsed
    /// members hidden except the active). This is the item list
    /// Bezel's reorder bar is fed, chips included.
    pub(crate) fn strip_items(&self, order: &[NoteId], active: Option<NoteId>) -> Vec<NoteId> {
        let visible = self.visible_tabs(order, active);
        let mut items = Vec::new();
        let mut chipped: Vec<String> = Vec::new();
        for id in order {
            // Chip at the group's first member's place, even when
            // that member is collapsed away — a collapsed group
            // with no active member is just its chip, in position,
            // so it can always be expanded again.
            if let Some(group) = self.group_of(*id)
                && !chipped.contains(&group.id)
            {
                if let Some(chip) = self.chip_id(&group.id) {
                    items.push(chip);
                }
                chipped.push(group.id.clone());
            }
            if visible.contains(id) {
                items.push(*id);
            }
        }
        items
    }

    /// Translate a reorder-bar move (indices into [`Self::strip_items`])
    /// into a new tab order. Dragging a tab moves just it (hidden
    /// collapsed members keep their places); dragging a group chip
    /// moves the whole group block. Returns `None` for a no-op or
    /// out-of-range move.
    pub(crate) fn reorder_items(
        &self,
        order: &[NoteId],
        active: Option<NoteId>,
        from: usize,
        to: usize,
    ) -> Option<Vec<NoteId>> {
        let items = self.strip_items(order, active);
        let moved = *items.get(from)?;
        let target = *items.get(to)?;
        if from == to || moved == target {
            return None;
        }
        // The block being moved: one tab, or a group's members.
        let block: Vec<NoteId> = match self.chip_group(moved) {
            Some(group_id) => self.members(order, group_id),
            None => vec![moved],
        };
        if block.is_empty() {
            return None;
        }
        // Anchor tab the block lands beside: the target tab, or
        // the target chip's first member.
        let anchor = match self.chip_group(target) {
            Some(group_id) => self.members(order, group_id).first().copied()?,
            None => target,
        };
        if block.contains(&anchor) {
            return None;
        }
        let mut next: Vec<NoteId> = order
            .iter()
            .copied()
            .filter(|id| !block.contains(id))
            .collect();
        let at = next.iter().position(|id| *id == anchor)?;
        // Moving right lands after the anchor, left before it —
        // the same end state Strip::reorder(from, to) gives.
        let insert = if from < to { at + 1 } else { at };
        for (offset, id) in block.into_iter().enumerate() {
            next.insert(insert + offset, id);
        }
        (next != order).then_some(next)
    }

    /// Move one tab's pin/group state into another pane's state
    /// (drag-a-tab-between-panes): the tab keeps its pin and its
    /// group — same name/colour/collapsed flag, restored into the
    /// destination — instead of arriving stripped. The source
    /// forgets it, dropping the group if it emptied.
    pub(crate) fn transfer_to(&mut self, other: &mut PaneTabState, id: NoteId) {
        if self.is_pinned(id) {
            other.set_pinned(id, true);
        }
        if let Some(group) = self.group_of(id).cloned() {
            let group_id = group.id.clone();
            other.restore_group(group);
            other.assign(id, Some(&group_id));
        }
        self.forget(id);
    }

    /// Forget one tab (it closed): unpin + ungroup, dropping a
    /// group it was the last member of.
    pub(crate) fn forget(&mut self, id: NoteId) {
        self.pinned.retain(|held| *held != id);
        if let Some(group_id) = self.group_of.remove(&id)
            && !self.group_of.values().any(|gid| *gid == group_id)
        {
            self.groups.retain(|group| group.id != group_id);
            self.chip_ids.remove(&group_id);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn ids(count: usize) -> Vec<NoteId> {
        (0..count).map(|_| NoteId::next()).collect()
    }

    #[test]
    fn pin_toggle_and_close_all_respects_pinned() {
        let order = ids(4);
        let mut state = PaneTabState::default();
        assert!(state.toggle_pin(order[1]));
        assert!(state.is_pinned(order[1]));
        assert_eq!(
            state.closable(&order).collect::<Vec<_>>(),
            vec![order[0], order[2], order[3]],
            "close-all must skip the pinned tab"
        );
        assert!(!state.toggle_pin(order[1]));
        assert_eq!(state.closable(&order).count(), 4);
        state.set_pinned(order[0], true);
        state.set_pinned(order[0], true);
        assert_eq!(state.pinned(), &[order[0]], "pinning twice is one pin");
    }

    #[test]
    fn groups_assign_rename_colour_collapse_delete() {
        let order = ids(5);
        let mut state = PaneTabState::default();
        let first = state.create_group().unwrap();
        let second = state.create_group().unwrap();
        assert_ne!(first, second);
        assert_ne!(
            state.group(&first).unwrap().color,
            state.group(&second).unwrap().color,
            "neighbouring groups get different colours"
        );
        assert!(state.assign(order[0], Some(&first)));
        assert!(state.assign(order[2], Some(&first)));
        assert!(state.assign(order[3], Some(&second)));
        assert!(
            !state.assign(order[1], Some("group-999")),
            "no dangling group"
        );
        assert_eq!(state.members(&order, &first), vec![order[0], order[2]]);

        assert!(state.rename_group(&first, "  Research  "));
        assert_eq!(state.group(&first).unwrap().name, "Research");
        assert!(!state.rename_group(&first, "   "), "blank rename refused");
        assert!(state.set_group_color(&first, GroupColor::Purple));
        assert_eq!(state.group(&first).unwrap().color, GroupColor::Purple);

        // Collapse hides members but never the active tab.
        assert_eq!(state.toggle_collapsed(&first), Some(true));
        assert_eq!(
            state.visible_tabs(&order, Some(order[2])),
            vec![order[1], order[2], order[3], order[4]],
            "collapsed member order[0] hides; active member stays"
        );
        assert_eq!(state.toggle_collapsed(&first), Some(false));
        assert_eq!(state.visible_tabs(&order, None), order);

        // Moving a tab between groups, then deleting one ungroups.
        assert!(state.assign(order[0], Some(&second)));
        assert_eq!(state.members(&order, &first), vec![order[2]]);
        assert!(state.delete_group(&second));
        assert!(state.group_of(order[0]).is_none());
        assert!(state.group_of(order[3]).is_none());
        assert!(!state.delete_group(&second));
    }

    #[test]
    fn prune_and_forget_drop_empty_groups_and_stale_pins() {
        let order = ids(3);
        let mut state = PaneTabState::default();
        let group = state.create_group().unwrap();
        state.assign(order[0], Some(&group));
        state.set_pinned(order[1], true);
        // Closing the group's only member drops the group.
        state.forget(order[0]);
        assert!(state.groups().is_empty());
        // Pruning to a strip without the pinned tab drops the pin.
        state.prune(&[order[0], order[2]]);
        assert!(state.pinned().is_empty());
    }

    #[test]
    fn thirty_tabs_pinned_stacked_grouped_stay_consistent() {
        // Wave 6 overflow scale: 30 tabs, some pinned, two groups
        // (one collapsed), stacked on. Visible/closable math must
        // keep the active tab and every pinned tab.
        let order = ids(30);
        let mut state = PaneTabState {
            stacked: true,
            ..PaneTabState::default()
        };
        for id in [order[0], order[5], order[29]] {
            state.set_pinned(id, true);
        }
        let research = state.create_group().unwrap();
        let writing = state.create_group().unwrap();
        for id in &order[2..10] {
            state.assign(*id, Some(&research));
        }
        for id in &order[10..16] {
            state.assign(*id, Some(&writing));
        }
        state.toggle_collapsed(&research);
        let active = order[7];
        let visible = state.visible_tabs(&order, Some(active));
        assert!(visible.contains(&active), "active never collapses away");
        assert_eq!(
            visible.len(),
            30 - 6,
            "6 members hide; active + pinned stay"
        );
        for pinned in state.pinned() {
            assert!(visible.contains(pinned));
        }
        assert_eq!(state.closable(&order).count(), 27);
        assert!(state.stacked);
    }

    #[test]
    fn strip_items_chip_placement_and_reorder_translation() {
        let order = ids(6);
        let mut state = PaneTabState::default();
        let group = state.create_group().unwrap();
        state.assign(order[1], Some(&group));
        state.assign(order[2], Some(&group));
        let chip = state.chip_id(&group).unwrap();
        assert_eq!(
            state.strip_items(&order, Some(order[0])),
            vec![
                order[0], chip, order[1], order[2], order[3], order[4], order[5]
            ]
        );
        // Collapsed with no active member: chip alone, in place.
        state.toggle_collapsed(&group);
        assert_eq!(
            state.strip_items(&order, Some(order[0])),
            vec![order[0], chip, order[3], order[4], order[5]]
        );
        // Active member stays beside its chip.
        assert_eq!(
            state.strip_items(&order, Some(order[2])),
            vec![order[0], chip, order[2], order[3], order[4], order[5]]
        );
        state.toggle_collapsed(&group);
        // Dragging a plain tab right past the group.
        let moved = state.reorder_items(&order, Some(order[0]), 0, 3).unwrap();
        assert_eq!(
            moved,
            vec![order[1], order[2], order[0], order[3], order[4], order[5]]
        );
        // Dragging the chip moves the whole block.
        let moved = state.reorder_items(&order, Some(order[0]), 1, 5).unwrap();
        assert_eq!(
            moved,
            vec![order[0], order[3], order[4], order[1], order[2], order[5]]
        );
        assert!(state.reorder_items(&order, None, 2, 2).is_none());
        assert!(state.reorder_items(&order, None, 0, 99).is_none());
    }

    #[test]
    fn group_round_trips_through_json() {
        let group = TabGroup {
            id: "group-3".into(),
            name: "Research".into(),
            color: GroupColor::Teal,
            collapsed: true,
        };
        let json = serde_json::to_string(&group).unwrap();
        assert!(json.contains("\"teal\""));
        let restored: TabGroup = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, group);
        // A restored group keeps the mint counter ahead of it.
        let mut state = PaneTabState::default();
        state.restore_group(group);
        let minted = state.create_group().unwrap();
        assert_ne!(minted, "group-3");
    }

    #[test]
    fn transfer_to_moves_pin_and_group_between_panes() {
        let order = ids(3);
        let mut source = PaneTabState::default();
        source.set_pinned(order[1], true);
        let group_id = source.create_group().unwrap();
        source.rename_group(&group_id, "Research");
        source.assign(order[1], Some(&group_id));
        source.assign(order[2], Some(&group_id));

        let mut dest = PaneTabState::default();
        source.transfer_to(&mut dest, order[1]);
        assert!(dest.is_pinned(order[1]), "pin travels with the tab");
        assert_eq!(
            dest.group_of(order[1]).map(|group| group.name.as_str()),
            Some("Research"),
            "group travels with the tab"
        );
        assert!(!source.is_pinned(order[1]));
        assert!(source.group_of(order[1]).is_none());
        // The group survives in the source while a member remains,
        // and drops when its last member transfers out.
        assert!(source.group(&group_id).is_some());
        source.transfer_to(&mut dest, order[2]);
        assert!(source.group(&group_id).is_none());
        assert_eq!(dest.members(&order, &group_id), vec![order[1], order[2]]);
        // Transferring an unpinned, ungrouped tab is a no-op state-wise.
        let mut plain = PaneTabState::default();
        plain.transfer_to(&mut dest, order[0]);
        assert!(!dest.is_pinned(order[0]) && dest.group_of(order[0]).is_none());
    }
}
