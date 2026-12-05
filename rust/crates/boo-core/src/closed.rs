//! Undo Close: the tabs and panes closed last, newest first, and how to
//! bring one back (Swift's `ClosedItemStore` and its fresh reopen).
//!
//! A closed item keeps what the tab showed: a terminal's folder, a file or
//! page tab's content, and its id. Reopening restores the same tab id, so a
//! frontend that kept the tab's terminal alive (the `undoCloseSeconds`
//! window) can hand the running processes back. Past that window the tab
//! gets a fresh session in the same folder.

use crate::content::ContentState;
use crate::pane::{Pane, Tab, TabState};
use crate::workspace::Workspace;
use crate::{Id, Slot};

/// How many closed items Undo Close remembers (Swift: 20).
pub const CAPACITY: usize = 20;

/// What a closed tab showed, enough to open it again.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosedTab {
    /// The tab's id, which a reopened tab keeps.
    pub id: Id,
    pub content: ContentState,
    pub working_directory: String,
    pub title: String,
}

impl ClosedTab {
    pub fn of(tab: &Tab) -> Self {
        Self {
            id: tab.id,
            content: tab.state.content_state.clone(),
            working_directory: tab.working_directory().to_string(),
            title: tab.title().to_string(),
        }
    }

    /// A tab showing the same thing under the same id, with no runtime state.
    fn reopen(&self) -> Tab {
        Tab::with_id(self.id, TabState::new(self.content.clone(), &self.working_directory, &self.title))
    }
}

/// One closed tab or pane.
#[derive(Clone, Debug, PartialEq)]
pub enum ClosedItem {
    /// A tab closed out of a pane that stayed: it goes back to `index` in
    /// `pane`, or into the focused pane when that one is gone too.
    Tab { workspace: Id, pane: Id, index: usize, tab: ClosedTab },
    /// A pane closed with its tabs: it goes back beside its old neighbours.
    Pane { workspace: Id, slot: Slot, tabs: Vec<ClosedTab>, active: usize },
}

impl ClosedItem {
    pub fn workspace(&self) -> Id {
        match self {
            ClosedItem::Tab { workspace, .. } | ClosedItem::Pane { workspace, .. } => *workspace,
        }
    }

    /// The ids of the tabs the item brings back.
    pub fn tab_ids(&self) -> Vec<Id> {
        match self {
            ClosedItem::Tab { tab, .. } => vec![tab.id],
            ClosedItem::Pane { tabs, .. } => tabs.iter().map(|tab| tab.id).collect(),
        }
    }

    /// What closing tab `tab` of `ws` loses: the tab, or its whole pane when
    /// it was the pane's last. None for a tab not in `ws`.
    pub fn closing_tab(ws: &Workspace, tab: Id) -> Option<Self> {
        let (pane_id, pane) = ws.panes().iter().find(|(_, pane)| pane.index_of(tab).is_some())?;
        let index = pane.index_of(tab)?;
        if pane.tabs().len() == 1 {
            if let Some(item) = Self::closing_pane(ws, *pane_id) {
                return Some(item);
            }
        }
        Some(ClosedItem::Tab { workspace: ws.id, pane: *pane_id, index, tab: ClosedTab::of(&pane.tabs()[index]) })
    }

    /// What closing pane `pane` of `ws` loses. None for the only pane (it
    /// never closes) or one not in `ws`.
    pub fn closing_pane(ws: &Workspace, pane: Id) -> Option<Self> {
        let slot = ws.split_tree().slot(pane)?;
        let p = ws.pane(pane)?;
        Some(ClosedItem::Pane {
            workspace: ws.id,
            slot,
            tabs: p.tabs().iter().map(ClosedTab::of).collect(),
            active: p.active_tab_index().unwrap_or(0),
        })
    }

    /// Opens the item again in `ws` and focuses it; returns the tab it
    /// shows. A tab whose pane is gone opens in the focused pane; a pane
    /// whose neighbours are gone splits off the whole layout.
    pub fn reopen(&self, ws: &mut Workspace) -> Option<Id> {
        match self {
            ClosedItem::Tab { pane, index, tab, .. } => {
                let target = if ws.pane(*pane).is_some() { *pane } else { ws.active_pane_id() };
                let p = ws.pane_mut(target)?;
                let tab = tab.reopen();
                let id = tab.id;
                p.insert_tab(tab, *index as isize);
                ws.set_active_pane_id(target);
                Some(id)
            }
            ClosedItem::Pane { slot, tabs, active, .. } => {
                if tabs.is_empty() || ws.tmux_window_id.is_some() {
                    return None;
                }
                let pane = Pane::with_tabs(Id::new(), tabs.iter().map(ClosedTab::reopen).collect(), *active as i64);
                let id = pane.active_tab_id()?;
                ws.restore_pane_at(pane, slot);
                Some(id)
            }
        }
    }
}

/// The closed items, newest last, at most [`CAPACITY`].
#[derive(Clone, Debug, Default)]
pub struct ClosedItems {
    items: Vec<ClosedItem>,
}

impl ClosedItems {
    pub fn push(&mut self, item: ClosedItem) {
        self.items.push(item);
        if self.items.len() > CAPACITY {
            self.items.remove(0);
        }
    }

    /// Takes the newest item.
    pub fn pop(&mut self) -> Option<ClosedItem> {
        self.items.pop()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Forgets the items of a workspace that closed.
    pub fn forget_workspace(&mut self, workspace: Id) {
        self.items.retain(|item| item.workspace() != workspace);
    }

    /// Keeps only the items of workspaces `open` accepts.
    pub fn retain_workspaces(&mut self, open: impl Fn(Id) -> bool) {
        self.items.retain(|item| open(item.workspace()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::ContentType;
    use crate::workspace::SidebarWorkspaceState;
    use crate::SplitDirection;

    fn workspace() -> Workspace {
        Workspace::new("/w", SidebarWorkspaceState::default())
    }

    #[test]
    fn a_closed_tab_reopens_at_its_index_with_its_folder() {
        let mut ws = workspace();
        let pane = ws.active_pane_id();
        ws.pane_mut(pane).unwrap().add_tab("/w/sub", Some("b"));
        ws.pane_mut(pane).unwrap().add_tab("/w/other", Some("c"));
        let closed = ws.pane(pane).unwrap().tabs()[1].id;
        let item = ClosedItem::closing_tab(&ws, closed).unwrap();
        assert!(matches!(item, ClosedItem::Tab { index: 1, .. }));
        ws.pane_mut(pane).unwrap().remove_tab(1);

        let id = item.reopen(&mut ws).unwrap();
        let p = ws.pane(pane).unwrap();
        assert_eq!(id, closed, "the same tab comes back");
        assert_eq!(item.tab_ids(), vec![closed]);
        assert_eq!(p.index_of(id), Some(1));
        assert_eq!(p.active_tab_index(), Some(1));
        assert_eq!(p.tabs()[1].working_directory(), "/w/sub");
    }

    #[test]
    fn a_content_tab_keeps_its_content() {
        let mut ws = workspace();
        let pane = ws.active_pane_id();
        let p = ws.pane_mut(pane).unwrap();
        let index = p.add_tab_of(ContentType::Editor, "/w", Some("main.rs"));
        let tab = p.tabs()[index].id;
        let item = ClosedItem::closing_tab(&ws, tab).unwrap();
        ws.pane_mut(pane).unwrap().remove_tab(index);
        let id = item.reopen(&mut ws).unwrap();
        let p = ws.pane(pane).unwrap();
        let reopened = &p.tabs()[p.index_of(id).unwrap()];
        assert_eq!(reopened.content_type(), ContentType::Editor);
        assert_eq!(reopened.title(), "main.rs");
    }

    #[test]
    fn a_tab_whose_pane_closed_opens_in_the_focused_pane() {
        let mut ws = workspace();
        let first = ws.active_pane_id();
        let second = ws.split_pane(first, SplitDirection::Horizontal, Some("/w/x"), false).unwrap();
        ws.pane_mut(second).unwrap().add_tab("/w/y", None);
        let tab = ws.pane(second).unwrap().tabs()[1].id;
        let item = ClosedItem::closing_tab(&ws, tab).unwrap();
        ws.close_pane(second, true);
        let id = item.reopen(&mut ws).unwrap();
        assert_eq!(ws.active_pane_id(), first);
        assert!(ws.pane(first).unwrap().index_of(id).is_some());
    }

    #[test]
    fn the_last_tab_of_a_pane_closes_the_pane_and_comes_back_in_its_place() {
        let mut ws = workspace();
        let first = ws.active_pane_id();
        let second = ws.split_pane(first, SplitDirection::Vertical, Some("/w/x"), false).unwrap();
        let before = ws.split_tree().clone();
        let tab = ws.pane(second).unwrap().tabs()[0].id;
        let item = ClosedItem::closing_tab(&ws, tab).unwrap();
        assert!(matches!(item, ClosedItem::Pane { .. }));
        ws.close_pane(second, true);

        let id = item.reopen(&mut ws).unwrap();
        let pane = ws.active_pane_id();
        assert_ne!(pane, second);
        assert_eq!(ws.split_tree().leaf_ids(), vec![first, pane]);
        assert!(ws.split_tree().has_same_structure(&before.remapping_leaf_ids(&[(second, pane)].into())));
        let tab = &ws.pane(pane).unwrap().tabs()[0];
        assert_eq!(tab.id, id);
        assert_eq!(tab.working_directory(), "/w/x");
    }

    #[test]
    fn a_closed_pane_keeps_every_tab_and_the_selection() {
        let mut ws = workspace();
        let first = ws.active_pane_id();
        let second = ws.split_pane(first, SplitDirection::Horizontal, Some("/w/a"), false).unwrap();
        ws.pane_mut(second).unwrap().add_tab("/w/b", None);
        ws.pane_mut(second).unwrap().set_active_tab(0);
        let item = ClosedItem::closing_pane(&ws, second).unwrap();
        ws.close_pane(second, true);
        let id = item.reopen(&mut ws).unwrap();
        let pane = ws.pane(ws.active_pane_id()).unwrap();
        assert_eq!(pane.tabs().len(), 2);
        assert_eq!(pane.active_tab_id(), Some(id));
        assert_eq!(pane.tabs()[1].working_directory(), "/w/b");
    }

    #[test]
    fn the_only_pane_records_its_tab_not_the_pane() {
        let ws = workspace();
        assert_eq!(ClosedItem::closing_pane(&ws, ws.active_pane_id()), None);
        let tab = ws.pane(ws.active_pane_id()).unwrap().tabs()[0].id;
        assert!(matches!(ClosedItem::closing_tab(&ws, tab), Some(ClosedItem::Tab { .. })));
        assert_eq!(ClosedItem::closing_tab(&ws, Id::new()), None);
    }

    #[test]
    fn the_store_keeps_the_newest_twenty() {
        let ws = workspace();
        let tab = ws.pane(ws.active_pane_id()).unwrap().tabs()[0].id;
        let item = |index| match ClosedItem::closing_tab(&ws, tab).unwrap() {
            ClosedItem::Tab { workspace, pane, tab, .. } => ClosedItem::Tab { workspace, pane, index, tab },
            other => other,
        };
        let mut items = ClosedItems::default();
        for index in 0..25 {
            items.push(item(index));
        }
        assert_eq!(items.len(), CAPACITY);
        assert_eq!(items.pop(), Some(item(24)));
        items.forget_workspace(ws.id);
        assert!(items.is_empty());
    }

    #[test]
    fn items_of_closed_workspaces_go() {
        let (a, b) = (workspace(), workspace());
        let tab = |ws: &Workspace| ws.pane(ws.active_pane_id()).unwrap().tabs()[0].id;
        let mut items = ClosedItems::default();
        items.push(ClosedItem::closing_tab(&a, tab(&a)).unwrap());
        items.push(ClosedItem::closing_tab(&b, tab(&b)).unwrap());
        items.retain_workspaces(|id| id == b.id);
        assert_eq!(items.len(), 1);
        assert_eq!(items.pop().map(|item| item.workspace()), Some(b.id));
    }
}
