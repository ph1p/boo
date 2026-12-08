//! Tab groups and crews within a pane.

use super::{Pane, Tab, TabGroup, WorkspaceColor};
use crate::{path, Id};
use std::collections::{BTreeSet, HashSet};

impl Pane {
    pub fn group(&self, id: Option<Id>) -> Option<&TabGroup> {
        let id = id?;
        self.groups.iter().find(|group| group.id == id)
    }

    /// Tab hidden inside a collapsed group.
    pub fn is_tab_hidden(&self, index: usize) -> bool {
        self.group(self.gid_at(index as isize)).is_some_and(|group| group.is_collapsed)
    }

    /// First tab of its group: where the group's chip is drawn.
    pub fn is_first_tab_of_group(&self, index: usize) -> bool {
        match self.gid_at(index as isize) {
            Some(gid) => self.gid_at(index as isize - 1) != Some(gid),
            None => false,
        }
    }

    pub fn tab_indices_in_group(&self, id: Id) -> Vec<usize> {
        (0..self.tabs.len()).filter(|&index| self.tabs[index].group_id == Some(id)).collect()
    }

    /// Drops `source` onto `target`: joins the target's group, or makes a
    /// new group of both. The source moves next to the group.
    pub fn group_tab(&mut self, source: usize, target: usize) -> Option<Id> {
        if source == target || source >= self.tabs.len() || target >= self.tabs.len() {
            return None;
        }
        if self.group(self.tabs[target].group_id).is_some_and(TabGroup::is_crew) {
            return None;
        }
        let gid = match self.tabs[target].group_id {
            Some(gid) => gid,
            None => self.create_group(&[target])?,
        };
        self.add_tab_to_group(source, gid);
        Some(gid)
    }

    /// Puts `helper` in its parent's crew, after the parent and the helpers
    /// before it; the first helper makes the crew. A parent already in a
    /// plain group keeps it, and the helper joins that group.
    pub fn join_crew(&mut self, helper: Id, parent: Id) -> Option<Id> {
        let p = self.index_of(parent)?;
        let h = self.index_of(helper)?;
        if p == h {
            return None;
        }
        if let Some(gid) = self.tabs[p].group_id {
            self.move_into_group(h, gid);
            return Some(gid);
        }
        let gid = self.create_group(&[p, h])?;
        self.update_group(gid, |group| group.crew_parent = Some(parent));
        Some(gid)
    }

    /// Where a tab moved to `index` lands: past the end of a crew it would
    /// otherwise land inside, since only the crew's helpers belong there.
    pub(super) fn index_outside_foreign_crew(&self, index: usize, own: Option<Id>) -> usize {
        let Some(left) = self.gid_at(index as isize - 1) else { return index };
        if Some(left) != self.gid_at(index as isize) || Some(left) == own {
            return index;
        }
        if !self.group(Some(left)).is_some_and(TabGroup::is_crew) {
            return index;
        }
        match self.tabs.iter().rposition(|tab| tab.group_id == Some(left)) {
            Some(last) => last + 1,
            None => index,
        }
    }

    /// Makes a new group of the tabs at `indices`, gathered in tab order where
    /// the first of them sits. Named after the first tab's folder.
    pub fn create_group(&mut self, indices: &[usize]) -> Option<Id> {
        let picked: BTreeSet<usize> = indices.iter().copied().filter(|&index| index < self.tabs.len()).collect();
        let first = *picked.first()?;
        let gid = Id::new();
        let name = path::last_path_component(self.tabs[first].working_directory()).to_string();
        let color = self.next_group_color();
        self.groups.push(TabGroup::new(gid, if name.is_empty() { "Group".to_string() } else { name }, color));
        let active = self.active_tab_id();
        let tabs = std::mem::take(&mut self.tabs);
        let (mut before, mut members, mut after) = (Vec::new(), Vec::new(), Vec::new());
        for (index, mut tab) in tabs.into_iter().enumerate() {
            if picked.contains(&index) {
                tab.group_id = Some(gid);
                members.push(tab);
            } else if index < first {
                before.push(tab);
            } else {
                after.push(tab);
            }
        }
        before.append(&mut members);
        before.append(&mut after);
        self.tabs = before;
        self.restore_active(active);
        self.prune_groups();
        Some(gid)
    }

    /// Moves the tab to the end of group `id` and makes it a member. A crew
    /// takes only its agent's helpers, through `join_crew`.
    pub fn add_tab_to_group(&mut self, index: usize, id: Id) {
        if self.group(Some(id)).is_none_or(TabGroup::is_crew) {
            return;
        }
        self.move_into_group(index, id);
    }

    fn move_into_group(&mut self, index: usize, id: Id) {
        if index >= self.tabs.len() || self.group(Some(id)).is_none() || self.tabs[index].group_id == Some(id) {
            return;
        }
        let active = self.active_tab_id();
        let mut tab = self.tabs.remove(index);
        tab.group_id = Some(id);
        let end = match self.tabs.iter().rposition(|tab| tab.group_id == Some(id)) {
            Some(last) => last as isize + 1,
            None => index as isize,
        };
        let at = end.clamp(0, self.tabs.len() as isize) as usize;
        self.tabs.insert(at, tab);
        self.restore_active(active);
        self.prune_groups();
    }

    /// Moves a whole group so it starts at insertion index `index`. A spot
    /// inside another group snaps to that group's nearer edge, so groups
    /// never interleave.
    pub fn move_group(&mut self, id: Id, index: usize) {
        let members = self.tab_indices_in_group(id);
        let (Some(&first), Some(&last)) = (members.first(), members.last()) else { return };
        if index >= first && index <= last + 1 {
            return;
        }
        let active = self.active_tab_id();
        let mut rest = std::mem::take(&mut self.tabs);
        let block: Vec<Tab> = rest.drain(first..=last).collect();
        let wanted = if index > last { index - block.len() } else { index };
        let mut dest = wanted.min(rest.len());
        if dest > 0 && dest < rest.len() {
            if let Some(other) = rest[dest].group_id {
                if rest[dest - 1].group_id == Some(other) {
                    let start = rest.iter().position(|tab| tab.group_id == Some(other)).unwrap_or(dest);
                    let end = rest.iter().rposition(|tab| tab.group_id == Some(other)).unwrap_or(dest) + 1;
                    dest = if dest - start <= end - dest { start } else { end };
                }
            }
        }
        rest.splice(dest..dest, block);
        self.tabs = rest;
        self.restore_active(active);
    }

    /// Removes a group and its tabs, for moving them to another pane with
    /// `insert_group`.
    pub fn extract_group(&mut self, id: Id) -> Option<(TabGroup, Vec<Tab>)> {
        let group = self.group(Some(id))?.clone();
        let mut moved = Vec::new();
        while let Some(index) = self.tabs.iter().rposition(|tab| tab.group_id == Some(id)) {
            match self.extract_tab(index) {
                Some(tab) => moved.insert(0, tab),
                None => break,
            }
        }
        Some((group, moved))
    }

    /// Inserts tabs taken out by `extract_group` as one group at `index`
    /// (snapped out of any group there). The first of them becomes active.
    pub fn insert_group(&mut self, mut group: TabGroup, moved: Vec<Tab>, index: usize) {
        if moved.is_empty() {
            return;
        }
        let mut dest = index.min(self.tabs.len());
        if dest > 0 && dest < self.tabs.len() {
            if let Some(other) = self.tabs[dest].group_id {
                if self.tabs[dest - 1].group_id == Some(other) {
                    dest = self.tabs.iter().rposition(|tab| tab.group_id == Some(other)).map_or(dest, |last| last + 1);
                }
            }
        }
        group.is_collapsed = false;
        let gid = group.id;
        self.groups.retain(|existing| existing.id != gid);
        self.groups.push(group);
        let moved = moved.into_iter().map(|mut tab| {
            tab.group_id = Some(gid);
            tab
        });
        self.tabs.splice(dest..dest, moved);
        self.active = Some(dest);
        self.prune_groups();
    }

    /// Takes the tab out of its group, moving it past the group's end.
    pub fn remove_tab_from_group(&mut self, index: usize) {
        let Some(gid) = self.gid_at(index as isize) else { return };
        let active = self.active_tab_id();
        let mut tab = self.tabs.remove(index);
        let end = match self.tabs.iter().rposition(|tab| tab.group_id == Some(gid)) {
            Some(last) => last + 1,
            None => index,
        };
        tab.group_id = None;
        let at = end.min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.restore_active(active);
        self.prune_groups();
    }

    pub fn ungroup(&mut self, id: Id) {
        for tab in self.tabs.iter_mut().filter(|tab| tab.group_id == Some(id)) {
            tab.group_id = None;
        }
        self.prune_groups();
    }

    pub fn update_group(&mut self, id: Id, change: impl FnOnce(&mut TabGroup)) {
        if let Some(group) = self.groups.iter_mut().find(|group| group.id == id) {
            change(group);
        }
    }

    /// The tab to switch to before collapsing `id`, since a collapsed group
    /// cannot hold the active tab. None when every tab is in the group.
    pub fn outside_tab_index(&self, id: Id) -> Option<usize> {
        let members = self.tab_indices_in_group(id);
        let (&first, &last) = (members.first()?, members.last()?);
        if last + 1 < self.tabs.len() && !self.is_tab_hidden(last + 1) {
            return Some(last + 1);
        }
        (0..first)
            .rev()
            .find(|&index| !self.is_tab_hidden(index))
            .or_else(|| (last + 1..self.tabs.len()).find(|&index| !self.is_tab_hidden(index)))
    }

    /// Restores groups saved with the session; `memberships` is per tab.
    pub fn restore_groups(&mut self, saved: Vec<TabGroup>, memberships: &[Option<Id>]) {
        let known: HashSet<Id> = saved.iter().map(|group| group.id).collect();
        self.groups = saved;
        for (tab, gid) in self.tabs.iter_mut().zip(memberships) {
            tab.group_id = gid.filter(|gid| known.contains(gid));
        }
        self.prune_groups();
    }

    fn next_group_color(&self) -> WorkspaceColor {
        let used: HashSet<WorkspaceColor> = self.groups.iter().map(|group| group.color).collect();
        WorkspaceColor::PALETTE
            .into_iter()
            .find(|color| !used.contains(color))
            .unwrap_or(WorkspaceColor::PALETTE[self.groups.len() % WorkspaceColor::PALETTE.len()])
    }

    /// Where a moved tab belongs: inside a group when dropped between two of
    /// its tabs, out of its own group once it no longer touches it.
    pub fn group_after_move(own: Option<Id>, left: Option<Id>, right: Option<Id>, alone: bool) -> Option<Id> {
        if left.is_some() && left == right {
            return left;
        }
        let own = own?;
        if alone || Some(own) == left || Some(own) == right {
            Some(own)
        } else {
            None
        }
    }

    /// Drops groups that lost their tabs and splits a group whose tabs are no
    /// longer one run, keeping the first run. A crew without its parent or
    /// without a helper dissolves.
    pub(super) fn prune_groups(&mut self) {
        let mut ended: HashSet<Id> = HashSet::new();
        let mut previous: Option<Id> = None;
        for tab in &mut self.tabs {
            if let Some(gid) = tab.group_id {
                if Some(gid) != previous && ended.contains(&gid) {
                    tab.group_id = None;
                }
            }
            if let Some(prev) = previous {
                if Some(prev) != tab.group_id {
                    ended.insert(prev);
                }
            }
            previous = tab.group_id;
        }
        for crew in self.groups.iter().filter(|group| group.is_crew()) {
            let members: Vec<usize> =
                (0..self.tabs.len()).filter(|&index| self.tabs[index].group_id == Some(crew.id)).collect();
            let has_parent = members.iter().any(|&index| Some(self.tabs[index].id) == crew.crew_parent);
            if members.len() >= 2 && has_parent {
                continue;
            }
            for index in members {
                self.tabs[index].group_id = None;
            }
        }
        let live: HashSet<Id> = self.tabs.iter().filter_map(|tab| tab.group_id).collect();
        self.groups.retain(|group| live.contains(&group.id));
    }
}
