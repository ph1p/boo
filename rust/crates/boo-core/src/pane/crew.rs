//! Crews: an agent's tab and the helper agents it started, nested in it.
//!
//! A helper is a real tab of the pane (its terminal, handle and close work
//! as for any tab), but it never shows in the tab bar: its parent's tab
//! stands for the whole crew and offers its helpers in a menu. Helpers sit
//! right after their parent, in its group, and leave the crew (showing as
//! plain tabs) once the parent is no longer in the pane.

use super::{Pane, Tab};
use crate::Id;
use std::collections::HashSet;

impl Pane {
    /// Nests `helper` in `parent`'s tab, after the helpers already there. A
    /// helper's own helpers nest in the same root tab, so a crew is one
    /// level deep. Keeps the active tab. False when either is missing.
    pub fn nest_helper(&mut self, helper: Id, parent: Id) -> bool {
        let (Some(p), Some(h)) = (self.index_of(parent), self.index_of(helper)) else { return false };
        let root = self.crew_root(p);
        if root == h {
            return false;
        }
        let root_id = self.tabs[root].id;
        // A helper's helpers move to the root with it; tidying puts them
        // all after the root.
        for tab in &mut self.tabs {
            if tab.id == helper || tab.crew_parent == Some(helper) {
                tab.crew_parent = Some(root_id);
            }
        }
        self.tidy();
        true
    }

    /// Adds a terminal tab in `working_directory`, nested in `parent`'s
    /// tab; the tab in view stays. `None` when `parent` is not in the pane.
    pub fn add_helper(&mut self, working_directory: &str, parent: Id) -> Option<Id> {
        self.index_of(parent)?;
        let shown = self.active_tab_id();
        let index = self.add_tab(working_directory, None);
        let id = self.tabs[index].id;
        self.nest_helper(id, parent);
        self.restore_active(shown);
        Some(id)
    }

    /// Takes out the tab at `index` with its helpers, which stay nested in
    /// it, for `insert_crew` in another pane. `None` when `index` is out of
    /// range.
    pub fn extract_crew(&mut self, index: usize) -> Option<Vec<Tab>> {
        let id = self.tabs.get(index)?.id;
        // Helpers go first, last to first, so the indices ahead stay valid
        // and none is left behind without its parent.
        let mut helpers: Vec<Tab> =
            self.helpers_of(index).into_iter().rev().filter_map(|at| self.extract_tab(at)).collect();
        let tab = self.extract_tab(self.index_of(id)?)?;
        helpers.reverse();
        Some(std::iter::once(tab).chain(helpers).collect())
    }

    /// Inserts a crew from `extract_crew` at `index`, clamped, as
    /// `insert_tab` does, and makes its first tab active.
    pub fn insert_crew(&mut self, crew: Vec<Tab>, index: isize) {
        let mut crew = crew.into_iter();
        let Some(tab) = crew.next() else { return };
        let id = tab.id;
        self.insert_tab(tab, index);
        let Some(at) = self.index_of(id) else { return };
        self.tabs.splice(at + 1..at + 1, crew);
        self.tidy();
    }

    /// How many tabs a move of the tab at `index` takes: the tab and its
    /// helpers.
    pub fn crew_len(&self, index: usize) -> usize {
        if index >= self.tabs.len() {
            return 0;
        }
        1 + self.helpers_of(index).len()
    }

    /// The tabs the tab bar shows, in order: every tab but the helpers.
    pub fn crew_roots(&self) -> Vec<usize> {
        (0..self.tabs.len()).filter(|&index| !self.is_helper(index)).collect()
    }

    /// Whether the tab at `index` is a helper nested in another tab.
    pub fn is_helper(&self, index: usize) -> bool {
        self.tabs.get(index).is_some_and(|tab| tab.crew_parent.is_some())
    }

    /// The tab that shows in the tab bar for the tab at `index`: its parent
    /// when it is a helper, else itself.
    pub fn crew_root(&self, index: usize) -> usize {
        self.tabs.get(index).and_then(|tab| tab.crew_parent).and_then(|parent| self.index_of(parent)).unwrap_or(index)
    }

    /// The helpers nested in the tab at `index`, in tab order.
    pub fn helpers_of(&self, index: usize) -> Vec<usize> {
        let Some(id) = self.tabs.get(index).map(|tab| tab.id) else { return Vec::new() };
        (0..self.tabs.len()).filter(|&i| self.tabs[i].crew_parent == Some(id)).collect()
    }

    /// The tab at `index` and its helpers: the crew its tab-bar tab stands for.
    pub fn crew_members(&self, index: usize) -> Vec<usize> {
        let root = self.crew_root(index);
        let mut members = vec![root];
        members.extend(self.helpers_of(root));
        members
    }

    /// Whether the active tab is the tab at `index` or one of its helpers.
    pub fn crew_shows(&self, index: usize) -> bool {
        self.active.is_some_and(|active| self.crew_root(active) == index)
    }

    /// The crew member the tab at `index` shows: the active tab when it is
    /// in the crew, else the tab itself.
    pub fn crew_shown(&self, index: usize) -> usize {
        self.active.filter(|_| self.crew_shows(index)).unwrap_or(index)
    }

    /// How many tabs the tab bar shows: every tab but the helpers.
    pub fn root_count(&self) -> usize {
        self.tabs.iter().filter(|tab| tab.crew_parent.is_none()).count()
    }

    /// The place of the tab at `index` among the tabs the bar shows; `None`
    /// for a helper.
    pub fn root_position(&self, index: usize) -> Option<usize> {
        (!self.is_helper(index)).then(|| (0..index).filter(|&i| !self.is_helper(i)).count())
    }

    /// Restores the crew rules after a change: a helper whose parent left
    /// the pane becomes a plain tab, and every helper sits right after its
    /// parent, in the parent's group. Keeps the active tab.
    fn tidy_crews(&mut self) {
        if self.tabs.iter().all(|tab| tab.crew_parent.is_none()) {
            return;
        }
        let roots: HashSet<Id> = self.tabs.iter().filter(|tab| tab.crew_parent.is_none()).map(|tab| tab.id).collect();
        for tab in &mut self.tabs {
            if tab.crew_parent.is_some_and(|parent| !roots.contains(&parent)) {
                tab.crew_parent = None;
            }
        }
        let active = self.active_tab_id();
        let tabs = std::mem::take(&mut self.tabs);
        let count = tabs.len();
        let (helpers, roots): (Vec<Tab>, Vec<Tab>) = tabs.into_iter().partition(|tab| tab.crew_parent.is_some());
        let mut helpers: Vec<Option<Tab>> = helpers.into_iter().map(Some).collect();
        let mut ordered = Vec::with_capacity(count);
        for root in roots {
            let (id, group) = (root.id, root.group_id);
            ordered.push(root);
            for slot in &mut helpers {
                if let Some(mut helper) = slot.take_if(|helper| helper.crew_parent == Some(id)) {
                    helper.group_id = group;
                    ordered.push(helper);
                }
            }
        }
        self.tabs = ordered;
        self.restore_active(active);
    }

    /// Restores the tab rules after a change: crews first, so a helper
    /// follows its parent into or out of a group, then groups.
    pub(super) fn tidy(&mut self) {
        self.tidy_crews();
        self.prune_groups();
    }
}
