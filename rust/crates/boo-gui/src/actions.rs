//! Tab and split operations on `boo_core`'s workspace model. The GUI keeps one
//! session per tab id and follows whatever tabs the workspace holds.

use boo_core::pane::{Pane, Tab};
use boo_core::workspace::{SidebarWorkspaceState, Workspace};
use boo_core::{Id, PaneDirection, SplitDirection};

/// A workspace with one pane and one terminal tab in `folder`.
pub fn new_workspace(folder: &str) -> Workspace {
    Workspace::new(folder, SidebarWorkspaceState::default())
}

/// Every tab id, in layout order, then those of floating and minimised panes.
pub fn tab_ids(ws: &Workspace) -> Vec<Id> {
    ws.split_tree()
        .leaf_ids()
        .into_iter()
        .chain(ws.out_of_layout_ids())
        .filter_map(|pane| ws.pane(pane))
        .flat_map(|pane| pane.tabs().iter().map(|tab| tab.id))
        .collect()
}

/// The pane holding `tab` and the tab's index in it.
pub fn find_tab(ws: &Workspace, tab: Id) -> Option<(Id, usize)> {
    ws.panes().values().find_map(|pane| pane.index_of(tab).map(|index| (pane.id, index)))
}

/// The active tab of a pane.
pub fn active_tab_of(pane: &Pane) -> Option<Id> {
    pane.active_tab().map(|tab| tab.id)
}

/// The tab that receives keyboard input: the focused pane's active tab.
pub fn focused_tab(ws: &Workspace) -> Option<Id> {
    ws.pane(ws.active_pane_id()).and_then(active_tab_of)
}

/// Opens a terminal tab in the focused pane; returns its id.
pub fn new_tab(ws: &mut Workspace, cwd: &str) -> Option<Id> {
    let pane_id = ws.tab_pane_id();
    ws.set_active_pane_id(pane_id);
    let pane = ws.pane_mut(pane_id)?;
    let index = pane.add_tab(cwd, None);
    pane.tabs().get(index).map(|tab| tab.id)
}

/// Splits the focused pane (`Horizontal` puts the new pane to the right,
/// `Vertical` below) and focuses the new pane; returns its id.
pub fn split(ws: &mut Workspace, direction: SplitDirection, cwd: &str) -> Option<Id> {
    let source = ws.active_pane_id();
    let new = ws.split_pane(source, direction, Some(cwd), false)?;
    ws.set_active_pane_id(new);
    Some(new)
}

/// What closing a tab left behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// The tab is gone; its pane still has tabs.
    Tab,
    /// The tab was its pane's last, so the pane closed too.
    Pane,
    /// It was the last tab of the last pane: the window should close.
    Last,
    NotFound,
}

pub fn close_tab(ws: &mut Workspace, tab: Id) -> Closed {
    let Some((pane_id, index)) = find_tab(ws, tab) else {
        return Closed::NotFound;
    };
    let Some(pane) = ws.pane_mut(pane_id) else {
        return Closed::NotFound;
    };
    pane.remove_tab(index);
    if !pane.tabs().is_empty() {
        return Closed::Tab;
    }
    match ws.close_pane(pane_id, true) {
        Some(_) => Closed::Pane,
        None => Closed::Last,
    }
}

/// Focuses `pane` and makes its tab at `index` active.
pub fn select_tab(ws: &mut Workspace, pane: Id, index: usize) {
    if let Some(p) = ws.pane_mut(pane) {
        p.set_active_tab(index);
        ws.set_active_pane_id(pane);
    }
}

/// Moves the focused pane's active tab by `delta`, wrapping around.
pub fn cycle_tab(ws: &mut Workspace, delta: isize) {
    let Some(pane) = ws.pane_mut(ws.active_pane_id()) else {
        return;
    };
    // Helpers show through their parent's tab, so cycling steps over them.
    let roots = pane.crew_roots();
    if roots.is_empty() {
        return;
    }
    let shown = pane.crew_root(pane.active_tab_index().unwrap_or(0));
    let current = roots.iter().position(|&index| index == shown).unwrap_or(0) as isize;
    pane.set_active_tab(roots[(current + delta).rem_euclid(roots.len() as isize) as usize]);
}

/// Focuses the pane next to the focused one in `direction`; false at an edge.
pub fn focus_neighbor(ws: &mut Workspace, direction: PaneDirection) -> bool {
    match ws.split_tree().neighbor(ws.active_pane_id(), direction) {
        Some(pane) => {
            ws.set_active_pane_id(pane);
            true
        }
        None => false,
    }
}

/// Sets a tab's title; true when it changed (transient titles like `cd …` are skipped).
pub fn set_title(ws: &mut Workspace, tab: Id, title: &str) -> bool {
    let Some((pane_id, index)) = find_tab(ws, tab) else {
        return false;
    };
    let Some(pane) = ws.pane_mut(pane_id) else {
        return false;
    };
    if pane.tabs().get(index).is_some_and(|t| t.title() == title) {
        return false;
    }
    pane.update_title(index, title);
    pane.tabs().get(index).is_some_and(|t| t.title() == title)
}

/// Puts a tab back on its default title, its folder name (the program reset its
/// title); true when it changed.
pub fn reset_title(ws: &mut Workspace, tab: Id) -> bool {
    let Some((pane_id, index)) = find_tab(ws, tab) else {
        return false;
    };
    let Some(tab) = ws.pane_mut(pane_id).and_then(|pane| pane.tab_mut(index)) else {
        return false;
    };
    let title = boo_core::path::last_path_component(tab.working_directory()).to_string();
    if tab.title() == title {
        return false;
    }
    tab.set_title(title);
    true
}

/// Records the working directory a tab reported (OSC 7); true when it changed.
pub fn set_cwd(ws: &mut Workspace, tab: Id, cwd: &str) -> bool {
    let Some((pane_id, index)) = find_tab(ws, tab) else {
        return false;
    };
    ws.pane_mut(pane_id).is_some_and(|pane| pane.update_working_directory(index, cwd))
}

/// The working directory model of a tab.
pub fn tab_cwd(ws: &Workspace, tab: Id) -> Option<String> {
    let (pane_id, index) = find_tab(ws, tab)?;
    ws.pane(pane_id)?.tabs().get(index).map(|t| t.working_directory().to_string())
}

/// What a tab shows: its title, or its folder name until the shell sets one
/// (split panes start with an empty title, as in the Swift app).
pub fn tab_label(tab: &Tab) -> String {
    let title = tab.title().trim();
    if title.is_empty() {
        boo_core::path::last_path_component(tab.working_directory()).to_string()
    } else {
        title.to_string()
    }
}

/// Window title: the focused tab's label, else "Boo".
pub fn window_title(ws: &Workspace) -> String {
    ws.pane(ws.terminal_pane_id())
        .and_then(Pane::active_tab)
        .map(tab_label)
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Boo".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_with_one_focused_tab() {
        let ws = new_workspace("/home/u/proj");
        let tabs = tab_ids(&ws);
        assert_eq!(tabs.len(), 1);
        assert_eq!(focused_tab(&ws), Some(tabs[0]));
        assert_eq!(window_title(&ws), "proj");
    }

    #[test]
    fn new_tab_opens_in_focused_pane_and_becomes_active() {
        let mut ws = new_workspace("/tmp");
        let first = focused_tab(&ws).unwrap();
        let second = new_tab(&mut ws, "/var/log").unwrap();
        assert_eq!(focused_tab(&ws), Some(second));
        assert_eq!(tab_ids(&ws), vec![first, second]);
        assert_eq!(find_tab(&ws, second), Some((ws.active_pane_id(), 1)));
        assert_eq!(window_title(&ws), "log");
    }

    #[test]
    fn split_focuses_new_pane_with_one_tab() {
        let mut ws = new_workspace("/tmp");
        let first_pane = ws.active_pane_id();
        let new_pane = split(&mut ws, SplitDirection::Horizontal, "/srv").unwrap();
        assert_eq!(ws.active_pane_id(), new_pane);
        assert_eq!(ws.split_tree().leaf_ids(), vec![first_pane, new_pane]);
        assert_eq!(tab_ids(&ws).len(), 2);
        assert_eq!(ws.pane(new_pane).unwrap().active_tab().unwrap().working_directory(), "/srv");
        assert!(focus_neighbor(&mut ws, PaneDirection::Left));
        assert_eq!(ws.active_pane_id(), first_pane);
        assert!(!focus_neighbor(&mut ws, PaneDirection::Left));
        assert!(!focus_neighbor(&mut ws, PaneDirection::Up));
    }

    #[test]
    fn closing_tabs_then_panes_then_last() {
        let mut ws = new_workspace("/tmp");
        let first = focused_tab(&ws).unwrap();
        let second = new_tab(&mut ws, "/tmp").unwrap();
        split(&mut ws, SplitDirection::Vertical, "/tmp");
        let third = focused_tab(&ws).unwrap();

        assert_eq!(close_tab(&mut ws, second), Closed::Tab);
        assert_eq!(close_tab(&mut ws, second), Closed::NotFound);
        assert_eq!(close_tab(&mut ws, third), Closed::Pane);
        assert_eq!(ws.split_tree().leaf_count(), 1);
        assert_eq!(focused_tab(&ws), Some(first));
        assert_eq!(close_tab(&mut ws, first), Closed::Last);
        assert!(tab_ids(&ws).is_empty());
    }

    #[test]
    fn cycling_wraps_and_select_focuses_pane() {
        let mut ws = new_workspace("/tmp");
        let pane = ws.active_pane_id();
        let a = focused_tab(&ws).unwrap();
        let b = new_tab(&mut ws, "/tmp").unwrap();
        let c = new_tab(&mut ws, "/tmp").unwrap();
        cycle_tab(&mut ws, 1);
        assert_eq!(focused_tab(&ws), Some(a));
        cycle_tab(&mut ws, -1);
        assert_eq!(focused_tab(&ws), Some(c));
        split(&mut ws, SplitDirection::Horizontal, "/tmp");
        select_tab(&mut ws, pane, 1);
        assert_eq!(ws.active_pane_id(), pane);
        assert_eq!(focused_tab(&ws), Some(b));
    }

    #[test]
    fn cwd_reports_change_once() {
        let mut ws = new_workspace("/tmp");
        let tab = focused_tab(&ws).unwrap();
        assert_eq!(tab_cwd(&ws, tab).as_deref(), Some("/tmp"));
        assert!(set_cwd(&mut ws, tab, "/etc"));
        assert!(!set_cwd(&mut ws, tab, "/etc"));
        assert_eq!(tab_cwd(&ws, tab).as_deref(), Some("/etc"));
    }

    #[test]
    fn titles_update_and_report_changes() {
        let mut ws = new_workspace("/tmp");
        let tab = focused_tab(&ws).unwrap();
        assert!(set_title(&mut ws, tab, "vim notes.md"));
        assert!(!set_title(&mut ws, tab, "vim notes.md"));
        assert_eq!(window_title(&ws), "vim notes.md");
        // Transient titles are skipped like in the Swift app.
        assert!(!set_title(&mut ws, tab, "cd /etc"));
        assert_eq!(window_title(&ws), "vim notes.md");
        // A reset title falls back to the folder, which follows the reported cwd.
        set_cwd(&mut ws, tab, "/srv/www");
        assert!(reset_title(&mut ws, tab));
        assert!(!reset_title(&mut ws, tab));
        assert_eq!(window_title(&ws), "www");
    }

    #[test]
    fn untitled_tabs_show_their_folder() {
        let mut ws = new_workspace("/tmp");
        let pane = split(&mut ws, SplitDirection::Horizontal, "/srv/api").unwrap();
        let tab = &ws.pane(pane).unwrap().tabs()[0];
        assert_eq!(tab.title(), "");
        assert_eq!(tab_label(tab), "api");
        assert_eq!(window_title(&ws), "api");
    }
}
