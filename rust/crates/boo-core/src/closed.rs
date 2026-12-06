//! Recently closed: the tabs, panes and workspaces closed last, newest
//! first, and how to bring one back (Swift's `ClosedItemStore` and its
//! fresh reopen).
//!
//! A closed item keeps what the tab showed: a terminal's folder, a file or
//! page tab's content, and its id. Reopening restores the same tab id, so a
//! frontend that kept the tab's terminal alive (the `undoCloseSeconds`
//! window) can hand the running processes back. Past that window the tab
//! gets a fresh session in the same folder.
//!
//! A closed workspace keeps its whole layout as a session entry, and opens
//! again with fresh shells in the same folders.
//!
//! Every item carries the time it closed. Items older than the
//! `keepClosedMinutes` setting expire; the store is saved with the session,
//! unless items live only until quit.

use crate::content::{ContentState, ContentType};
use crate::pane::{Pane, Tab, TabState};
use crate::session::{SessionWindow, SessionWorkspace};
use crate::session_convert::{self, RestoreOptions, TabExtras};
use crate::workspace::{SidebarWorkspaceState, Workspace};
use crate::{path, Id, Slot, SplitDirection};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

/// How many closed items the store remembers (Swift: 20).
pub const CAPACITY: usize = 20;

/// The current time in seconds since the Unix epoch, as items record it.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs())
}

/// How long ago `closed_at` was, for a menu: "just now", "4 min ago",
/// "2 h ago", "3 d ago".
pub fn age_label(closed_at: u64, now: u64) -> String {
    let seconds = now.saturating_sub(closed_at);
    match seconds {
        0..=59 => "just now".to_string(),
        60..=3_599 => format!("{} min ago", seconds / 60),
        3_600..=86_399 => format!("{} h ago", seconds / 3_600),
        _ => format!("{} d ago", seconds / 86_400),
    }
}

/// What a closed tab showed, enough to open it again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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

    /// The tab's title, or its folder's name when it has none.
    fn name(&self) -> String {
        if self.title.trim().is_empty() {
            path::last_path_component(&self.working_directory).to_string()
        } else {
            self.title.clone()
        }
    }
}

/// What a recently closed item is, for its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosedKind {
    /// A tab of this content type.
    Tab(ContentType),
    /// A pane, with the content type of its selected tab.
    Pane(ContentType),
    Workspace,
}

/// One closed tab, pane or workspace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ClosedItem {
    /// A tab closed out of a pane that stayed: it goes back to `index` in
    /// `pane`, or into the focused pane when that one is gone too.
    Tab { workspace: Id, pane: Id, index: usize, tab: ClosedTab },
    /// A pane closed with its tabs: it goes back beside its old neighbours.
    Pane {
        workspace: Id,
        #[serde(with = "slot_serde")]
        slot: Slot,
        tabs: Vec<ClosedTab>,
        active: usize,
    },
    /// A workspace closed with its layout: it goes back to `index` in the
    /// window `window`, and into its workspace group `group` if that still
    /// exists.
    Workspace { window: Id, index: usize, workspace: Box<SessionWorkspace>, group: Option<String> },
}

impl ClosedItem {
    /// The workspace the item belongs to, or the closed workspace itself.
    pub fn workspace(&self) -> Id {
        match self {
            ClosedItem::Tab { workspace, .. } | ClosedItem::Pane { workspace, .. } => *workspace,
            ClosedItem::Workspace { workspace, .. } => workspace.id,
        }
    }

    /// The ids of the tabs the item brings back under their old ids. A
    /// workspace opens with fresh tabs, so it has none.
    pub fn tab_ids(&self) -> Vec<Id> {
        match self {
            ClosedItem::Tab { tab, .. } => vec![tab.id],
            ClosedItem::Pane { tabs, .. } => tabs.iter().map(|tab| tab.id).collect(),
            ClosedItem::Workspace { .. } => Vec::new(),
        }
    }

    /// A short name for menus and toasts: the tab's title, the pane's
    /// selected tab, or the workspace's name.
    pub fn name(&self) -> String {
        match self {
            ClosedItem::Tab { tab, .. } => tab.name(),
            ClosedItem::Pane { tabs, active, .. } => {
                let first = tabs.get(*active).or(tabs.first()).map(ClosedTab::name).unwrap_or_default();
                match tabs.len() {
                    0 | 1 => first,
                    n => format!("{first} +{}", n - 1),
                }
            }
            ClosedItem::Workspace { workspace, .. } => workspace
                .custom_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| path::last_path_component(&workspace.folder_path).to_string()),
        }
    }

    pub fn kind(&self) -> ClosedKind {
        match self {
            ClosedItem::Tab { tab, .. } => ClosedKind::Tab(tab.content.content_type()),
            ClosedItem::Pane { tabs, active, .. } => ClosedKind::Pane(
                tabs.get(*active).or(tabs.first()).map_or(ContentType::Terminal, |tab| tab.content.content_type()),
            ),
            ClosedItem::Workspace { .. } => ClosedKind::Workspace,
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

    /// What closing `ws`, at `index` in window `window`, loses: its whole
    /// layout. None for a tmux workspace, which the session never saves.
    pub fn closing_workspace(ws: &Workspace, window: Id, index: usize, group: Option<String>) -> Option<Self> {
        let mut copy = [ws.clone()];
        let saved = session_convert::build_window(&mut copy, Some(0), &TabExtras::default());
        let workspace = saved.workspaces.into_iter().next()?;
        Some(ClosedItem::Workspace { window, index, workspace: Box::new(workspace), group })
    }

    /// The closed workspace, rebuilt with fresh tabs. None for another kind
    /// of item, or a workspace whose folder `exists` no longer accepts.
    pub fn reopen_workspace(&self, exists: &dyn Fn(&str) -> bool) -> Option<Workspace> {
        let ClosedItem::Workspace { workspace, .. } = self else {
            return None;
        };
        let window = SessionWindow::new(0, vec![(**workspace).clone()]);
        let options = RestoreOptions { exists, default_sidebar: SidebarWorkspaceState::default() };
        session_convert::workspaces_from_window(&window, &options).workspaces.into_iter().next()
    }

    /// Opens a tab or pane again in `ws` and focuses it; returns the tab it
    /// shows. A tab whose pane is gone opens in the focused pane; a pane
    /// whose neighbours are gone splits off the whole layout. A workspace
    /// opens through [`ClosedItem::reopen_workspace`] instead, so this
    /// returns None for one.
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
            ClosedItem::Workspace { .. } => None,
        }
    }
}

/// A closed item and when it closed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosedEntry {
    /// Seconds since the Unix epoch.
    pub closed_at: u64,
    #[serde(flatten)]
    pub item: ClosedItem,
}

/// The closed items, newest last, at most [`CAPACITY`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClosedItems {
    entries: Vec<ClosedEntry>,
}

impl ClosedItems {
    /// Records an item closed now.
    pub fn push(&mut self, item: ClosedItem) {
        self.push_at(item, now());
    }

    /// Records an item closed at `closed_at`.
    pub fn push_at(&mut self, item: ClosedItem, closed_at: u64) {
        self.entries.push(ClosedEntry { closed_at, item });
        if self.entries.len() > CAPACITY {
            self.entries.remove(0);
        }
    }

    /// Takes the newest item.
    pub fn pop(&mut self) -> Option<ClosedItem> {
        self.entries.pop().map(|entry| entry.item)
    }

    /// Takes the item at `place` in newest-first order, as
    /// [`ClosedItems::newest_first`] lists them.
    pub fn take(&mut self, place: usize) -> Option<ClosedItem> {
        let index = self.entries.len().checked_sub(place + 1)?;
        Some(self.entries.remove(index).item)
    }

    /// The items, newest first.
    pub fn newest_first(&self) -> impl Iterator<Item = &ClosedEntry> {
        self.entries.iter().rev()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Drops the items closed `lifetime` seconds or more before `now`.
    /// `None` keeps every item (they live until quit).
    pub fn expire(&mut self, now: u64, lifetime: Option<u64>) {
        if let Some(lifetime) = lifetime {
            self.entries.retain(|entry| now.saturating_sub(entry.closed_at) < lifetime);
        }
    }

    /// The items as saved with the session, oldest first.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(&self.entries).unwrap_or_default()
    }

    /// The items saved in `value`, without those expired at `now`. Items
    /// that live until quit (`lifetime` None) never come back. An entry
    /// that does not parse is skipped.
    pub fn from_value(value: &Value, now: u64, lifetime: Option<u64>) -> Self {
        if lifetime.is_none() {
            return Self::default();
        }
        let entries: Vec<ClosedEntry> = value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| serde_json::from_value(entry.clone()).ok())
            .collect();
        let skip = entries.len().saturating_sub(CAPACITY);
        let mut items = Self { entries: entries.into_iter().skip(skip).collect() };
        items.expire(now, lifetime);
        items
    }
}

/// A [`Slot`] as saved: the split it sat in, by its sibling leaves.
mod slot_serde {
    use super::*;

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SavedSlot {
        siblings: Vec<Id>,
        /// Side by side, else top and bottom.
        horizontal: bool,
        ratio: f64,
        first: bool,
    }

    pub fn serialize<S: Serializer>(slot: &Slot, serializer: S) -> Result<S::Ok, S::Error> {
        SavedSlot {
            siblings: slot.sibling_leaves.clone(),
            horizontal: slot.direction == SplitDirection::Horizontal,
            ratio: slot.ratio,
            first: slot.is_first,
        }
        .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Slot, D::Error> {
        let saved = SavedSlot::deserialize(deserializer)?;
        let ratio = if saved.ratio.is_finite() { saved.ratio.clamp(0.1, 0.9) } else { 0.5 };
        Ok(Slot {
            sibling_leaves: saved.siblings,
            direction: if saved.horizontal { SplitDirection::Horizontal } else { SplitDirection::Vertical },
            ratio,
            is_first: saved.first,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> Workspace {
        Workspace::new("/w", SidebarWorkspaceState::default())
    }

    fn first_tab(ws: &Workspace) -> Id {
        ws.pane(ws.active_pane_id()).unwrap().tabs()[0].id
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
        assert_eq!(item.kind(), ClosedKind::Tab(ContentType::Editor));
        assert_eq!(item.name(), "main.rs");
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
    fn a_tab_of_a_closed_workspace_opens_in_another() {
        let a = workspace();
        let mut b = workspace();
        let item = ClosedItem::closing_tab(&a, first_tab(&a)).unwrap();
        let id = item.reopen(&mut b).unwrap();
        assert!(b.pane(b.active_pane_id()).unwrap().index_of(id).is_some());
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
        assert_eq!(item.name(), "a +1");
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
        assert!(matches!(ClosedItem::closing_tab(&ws, first_tab(&ws)), Some(ClosedItem::Tab { .. })));
        assert_eq!(ClosedItem::closing_tab(&ws, Id::new()), None);
    }

    #[test]
    fn a_closed_workspace_comes_back_with_its_layout_and_fresh_tabs() {
        let mut ws = workspace();
        ws.custom_name = Some("api".into());
        let first = ws.active_pane_id();
        let second = ws.split_pane(first, SplitDirection::Vertical, Some("/w/x"), false).unwrap();
        ws.pane_mut(second).unwrap().add_tab("/w/y", Some("logs"));
        let old_tabs: Vec<Id> = ws.pane(second).unwrap().tabs().iter().map(|tab| tab.id).collect();
        let window = Id::new();
        let item = ClosedItem::closing_workspace(&ws, window, 2, Some("G1".into())).unwrap();
        assert!(matches!(&item, ClosedItem::Workspace { index: 2, group: Some(g), .. } if g == "G1"));
        assert_eq!(item.workspace(), ws.id);
        assert_eq!(item.name(), "api");
        assert_eq!(item.kind(), ClosedKind::Workspace);
        assert!(item.tab_ids().is_empty());

        let back = item.reopen_workspace(&|_| true).unwrap();
        assert_eq!(back.id, ws.id);
        assert_eq!(back.custom_name.as_deref(), Some("api"));
        assert!(back.split_tree().has_same_structure(ws.split_tree()));
        assert_eq!(back.split_tree().leaf_ids(), vec![first, second]);
        let pane = back.pane(second).unwrap();
        assert_eq!(pane.tabs().len(), 2);
        assert_eq!(pane.tabs()[1].working_directory(), "/w/y");
        assert!(pane.tabs().iter().all(|tab| !old_tabs.contains(&tab.id)), "fresh shells");

        assert!(item.reopen_workspace(&|_| false).is_none(), "its folder is gone");
        assert_eq!(item.clone().reopen(&mut workspace()), None);
    }

    #[test]
    fn the_store_keeps_the_newest_twenty() {
        let ws = workspace();
        let item = |index| match ClosedItem::closing_tab(&ws, first_tab(&ws)).unwrap() {
            ClosedItem::Tab { workspace, pane, tab, .. } => ClosedItem::Tab { workspace, pane, index, tab },
            other => other,
        };
        let mut items = ClosedItems::default();
        for index in 0..25 {
            items.push(item(index));
        }
        assert_eq!(items.len(), CAPACITY);
        assert_eq!(items.pop(), Some(item(24)));
        assert_eq!(items.newest_first().next().map(|entry| entry.item.clone()), Some(item(23)));
    }

    #[test]
    fn items_come_back_newest_first_and_one_can_be_taken_out() {
        let (a, b, c) = (workspace(), workspace(), workspace());
        let mut items = ClosedItems::default();
        for (at, ws) in [&a, &b, &c].into_iter().enumerate() {
            items.push_at(ClosedItem::closing_tab(ws, first_tab(ws)).unwrap(), at as u64);
        }
        let order: Vec<Id> = items.newest_first().map(|entry| entry.item.workspace()).collect();
        assert_eq!(order, vec![c.id, b.id, a.id]);
        assert_eq!(items.take(1).map(|item| item.workspace()), Some(b.id));
        assert_eq!(items.take(5), None);
        assert_eq!(items.pop().map(|item| item.workspace()), Some(c.id));
        assert_eq!(items.pop().map(|item| item.workspace()), Some(a.id));
        assert!(items.is_empty());
    }

    #[test]
    fn items_expire_after_their_lifetime() {
        let ws = workspace();
        let item = ClosedItem::closing_tab(&ws, first_tab(&ws)).unwrap();
        let mut items = ClosedItems::default();
        items.push_at(item.clone(), 1_000);
        items.push_at(item.clone(), 1_500);
        items.push_at(item, 1_590);

        let mut forever = items.clone();
        forever.expire(1_000_000, None);
        assert_eq!(forever.len(), 3, "until quit keeps everything");

        items.expire(1_600, Some(600));
        assert_eq!(items.len(), 2, "the item closed 600 s ago goes");
        items.expire(2_100, Some(600));
        assert_eq!(items.len(), 1);
        assert_eq!(items.newest_first().next().unwrap().closed_at, 1_590);
    }

    #[test]
    fn the_store_round_trips_through_the_session() {
        let mut ws = workspace();
        let first = ws.active_pane_id();
        let second = ws.split_pane(first, SplitDirection::Horizontal, Some("/w/a"), false).unwrap();
        ws.pane_mut(first).unwrap().add_tab_of(ContentType::Editor, "/w", Some("main.rs"));
        let mut items = ClosedItems::default();
        items.push_at(ClosedItem::closing_tab(&ws, first_tab(&ws)).unwrap(), 100);
        items.push_at(ClosedItem::closing_pane(&ws, second).unwrap(), 200);
        items.push_at(ClosedItem::closing_workspace(&ws, Id::new(), 0, None).unwrap(), 300);

        let value = items.to_value();
        assert_eq!(value[0]["kind"], "tab");
        assert_eq!(value[1]["kind"], "pane");
        assert_eq!(value[2]["kind"], "workspace");
        assert_eq!(value[2]["closedAt"], 300);
        let text = serde_json::to_string(&value).unwrap();
        let back = ClosedItems::from_value(&serde_json::from_str(&text).unwrap(), 300, Some(600));
        assert_eq!(back.len(), 3);
        assert_eq!(back.to_value(), value, "a terminal tab saves its folder, not its live title");

        assert_eq!(ClosedItems::from_value(&value, 850, Some(600)).len(), 1, "expired items drop on load");
        assert!(ClosedItems::from_value(&value, 300, None).is_empty(), "until quit never loads");
    }

    #[test]
    fn a_broken_entry_is_skipped_on_load() {
        let ws = workspace();
        let mut items = ClosedItems::default();
        items.push_at(ClosedItem::closing_tab(&ws, first_tab(&ws)).unwrap(), 10);
        let mut value = items.to_value();
        value.as_array_mut().unwrap().insert(0, serde_json::json!({"kind": "nonsense", "closedAt": 10}));
        assert_eq!(ClosedItems::from_value(&value, 10, Some(60)).to_value(), items.to_value());
        assert!(ClosedItems::from_value(&serde_json::json!("x"), 10, Some(60)).is_empty());
    }

    #[test]
    fn ages_read_as_minutes_hours_and_days() {
        assert_eq!(age_label(100, 130), "just now");
        assert_eq!(age_label(100, 100 + 4 * 60 + 5), "4 min ago");
        assert_eq!(age_label(0, 2 * 3_600), "2 h ago");
        assert_eq!(age_label(0, 3 * 86_400), "3 d ago");
        assert_eq!(age_label(500, 100), "just now", "a clock that went back");
    }
}
