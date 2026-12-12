//! Tab moves that may cross workspaces: a tab dragged onto a pane of
//! another workspace (after hovering its pill), or sent there from a menu.
//! Within one workspace these defer to [`Workspace`]'s own operations.
//!
//! As in Swift (`handleCrossWorkspaceTabDrop`, `moveTabs`), the last tab of
//! a pane or a workspace may leave: an emptied pane closes, and so does an
//! emptied workspace. Only a window's only workspace keeps its last tab.

use crate::state::{AppState, TabLocation, Window};
use boo_core::pane::Tab;
use boo_core::tab_drop::Departure;
use boo_core::workspace::{SidebarWorkspaceState, Workspace};
use boo_core::{Id, PaneDirection};

impl AppState {
    fn workspace_at_mut(&mut self, (window, workspace): (usize, usize)) -> Option<&mut Workspace> {
        self.windows.get_mut(window)?.workspaces.get_mut(workspace)
    }

    /// What `tab` leaving its workspace for another one leaves behind, or
    /// `None` when it can't leave: the only tab of its window's only
    /// workspace stays.
    pub fn departure(&self, tab: Id) -> Option<Departure> {
        let from = self.locate_tab(tab)?;
        let window = &self.windows[from.window];
        let departure = window.workspaces[from.workspace].departure(tab)?;
        departure.allowed(window.workspaces.len()).then_some(departure)
    }

    /// Moves `tab` into `to_pane` at `index` (`None` appends), in any
    /// workspace. The tab keeps its id, so its terminal session survives,
    /// and its nested helpers go with it.
    pub fn move_tab_to_pane(&mut self, tab: Id, to_pane: Id, index: Option<usize>) -> bool {
        let Some(from) = self.locate_tab(tab) else { return false };
        let Some(to) = self.locate_pane(to_pane) else { return false };
        if (from.window, from.workspace) == to {
            return self.workspace_at_mut(to).is_some_and(|ws| ws.move_tab_to_pane(tab, to_pane, index));
        }
        self.move_across(tab, from, to, |target, moved| {
            target.place_crew(moved, to_pane, index);
            Some(to_pane)
        })
        .is_some()
    }

    /// Moves `tab` into a new pane split off `pane` toward `edge`, in any
    /// workspace, with its nested helpers. Returns the new pane.
    pub fn split_with_tab(&mut self, tab: Id, pane: Id, edge: PaneDirection, whole_workspace: bool) -> Option<Id> {
        let from = self.locate_tab(tab)?;
        let to = self.locate_pane(pane)?;
        if (from.window, from.workspace) == to {
            return self.workspace_at_mut(to)?.split_with_tab(tab, pane, edge, whole_workspace);
        }
        self.departure(tab)?;
        let cwd = self.windows[from.window].workspaces[from.workspace]
            .pane(from.pane)?
            .tabs()
            .get(from.tab_index)?
            .working_directory()
            .to_string();
        let new_pane = self.workspace_at_mut(to)?.split_pane_toward(pane, edge, whole_workspace, Some(&cwd), false)?;
        self.move_across(tab, from, to, |target, moved| {
            let fresh = target.pane_mut(new_pane)?;
            while !fresh.tabs().is_empty() {
                fresh.remove_tab(0);
            }
            target.place_crew(moved, new_pane, None);
            Some(new_pane)
        })
    }

    /// Takes `tab` and its helpers out of their workspace and hands them to
    /// `place` in workspace `to`, which returns the pane they landed in; that
    /// pane gets focus. A source pane left empty closes, and a source
    /// workspace left empty too.
    fn move_across(
        &mut self,
        tab: Id,
        from: TabLocation,
        to: (usize, usize),
        place: impl FnOnce(&mut Workspace, Vec<Tab>) -> Option<Id>,
    ) -> Option<Id> {
        self.departure(tab)?;
        let moved = self.workspace_at_mut((from.window, from.workspace))?.take_crew(tab)?;
        let target = self.workspace_at_mut(to)?;
        let landed = place(target, moved)?;
        target.set_active_pane_id(landed);
        self.close_emptied((from.window, from.workspace), to);
        Some(landed)
    }

    /// Removes workspace `index` of `window` once a move emptied it. When it
    /// was shown, the window shows `to`, where the tab went, if that is in
    /// the same window; else a neighbour.
    fn close_emptied(&mut self, (window, index): (usize, usize), to: (usize, usize)) {
        let Some(w) = self.windows.get_mut(window) else { return };
        let emptied = w.workspaces.get(index).is_some_and(|ws| ws.total_tab_count() == 0);
        if !emptied || w.workspaces.len() < 2 {
            return;
        }
        w.workspaces.remove(index);
        let shift = |i: usize| if i > index { i - 1 } else { i };
        let last = w.workspaces.len() - 1;
        w.active_workspace = w.active_workspace.map(|active| {
            if active == index && to.0 == window {
                shift(to.1)
            } else {
                shift(active).min(last)
            }
        });
    }

    /// Moves `tab` to the end of the focused pane of workspace `workspace`
    /// in the tab's window ("Move to Workspace").
    pub fn move_tab_to_workspace(&mut self, tab: Id, workspace: usize) -> bool {
        let Some(from) = self.locate_tab(tab) else { return false };
        let Some(pane) = self.windows[from.window].workspaces.get(workspace).map(Workspace::active_pane_id) else {
            return false;
        };
        workspace != from.workspace && self.move_tab_to_pane(tab, pane, None)
    }

    /// Whether `tab` may tear off into a new window: any tab but the last
    /// one of the last window.
    pub fn can_tear_off(&self, tab: Id) -> bool {
        self.tear_off(tab).is_some()
    }

    /// Whether tearing `tab` off empties its window, or `None` when it may
    /// not tear off.
    fn tear_off(&self, tab: Id) -> Option<bool> {
        let from = self.locate_tab(tab)?;
        let window = &self.windows[from.window];
        let empties = !window.workspaces[from.workspace].departure(tab)?.allowed(window.workspaces.len());
        (!empties || self.windows.len() > 1).then_some(empties)
    }

    /// Tears `tab` (with its helper crew) off into a new window, opening at
    /// `frame` (`[x, y, width, height]` in Cocoa screen coordinates) when
    /// given. The tab keeps its id, so its terminal lives on, in a new
    /// workspace on its old workspace's folder. An emptied pane closes, then
    /// an emptied workspace, then a window left without workspaces; only the
    /// last tab of the last window stays. Returns the new window's id.
    pub fn move_tab_to_new_window(&mut self, tab: Id, frame: Option<[f64; 4]>) -> Option<Id> {
        let from = self.locate_tab(tab)?;
        let empties_window = self.tear_off(tab)?;
        let window = &self.windows[from.window];
        let (source_window, folder) = (window.id, window.workspaces[from.workspace].folder_path.clone());
        let moved = self.workspace_at_mut((from.window, from.workspace))?.take_crew(tab)?;
        let mut workspace = Workspace::new(folder, SidebarWorkspaceState::default());
        let pane = workspace.active_pane_id();
        workspace.place_crew(moved, pane, None);
        if let Some(pane) = workspace.pane_mut(pane) {
            // The tab a new workspace opens with: the crew replaces it.
            pane.remove_tab(0);
            if let Some(index) = pane.index_of(tab) {
                pane.set_active_tab(index);
            }
        }
        let mut new_window = Window::new(vec![workspace], Some(0));
        new_window.frame = frame;
        let id = new_window.id;
        self.close_emptied((from.window, from.workspace), (usize::MAX, 0));
        self.windows.push(new_window);
        self.active_window = self.windows.len() - 1;
        if empties_window {
            self.close_window(source_window);
        }
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::BooPaths;
    use crate::state::Window;
    use boo_core::workspace::SidebarWorkspaceState;

    fn workspace(folder: &str, tabs: usize) -> Workspace {
        let mut ws = Workspace::new(folder, SidebarWorkspaceState::default());
        let pane = ws.active_pane_id();
        for _ in 1..tabs {
            ws.pane_mut(pane).unwrap().add_tab(folder, None);
        }
        ws
    }

    fn state(workspaces: Vec<Workspace>) -> AppState {
        let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
        state.windows.push(Window::new(workspaces, Some(0)));
        state
    }

    fn ws(state: &AppState, index: usize) -> &Workspace {
        &state.windows[0].workspaces[index]
    }

    fn first_tab(ws: &Workspace) -> Id {
        ws.pane(ws.active_pane_id()).unwrap().tabs()[0].id
    }

    #[test]
    fn moves_a_tab_into_another_workspace() {
        let mut state = state(vec![workspace("/tmp/a", 2), workspace("/tmp/b", 1)]);
        let tab = first_tab(ws(&state, 0));
        let to = ws(&state, 1).active_pane_id();
        assert!(state.move_tab_to_pane(tab, to, Some(0)));
        assert_eq!(ws(&state, 0).total_tab_count(), 1);
        assert_eq!(ws(&state, 1).total_tab_count(), 2);
        let location = state.locate_tab(tab).unwrap();
        assert_eq!((location.workspace, location.pane, location.tab_index), (1, to, 0));
    }

    #[test]
    fn the_last_tab_of_a_workspace_moves_and_closes_it() {
        let mut state = state(vec![workspace("/tmp/a", 1), workspace("/tmp/b", 1), workspace("/tmp/c", 1)]);
        state.windows[0].active_workspace = Some(2);
        let tab = first_tab(ws(&state, 0));
        let (b, c) = (ws(&state, 1).id, ws(&state, 2).id);
        let to = ws(&state, 2).active_pane_id();
        assert_eq!(state.departure(tab), Some(Departure::WorkspaceCloses));
        assert!(state.move_tab_to_pane(tab, to, None));
        let ids: Vec<_> = state.windows[0].workspaces.iter().map(|ws| ws.id).collect();
        assert_eq!(ids, [b, c]);
        // The shown workspace stays shown, at its shifted index.
        assert_eq!(state.windows[0].active_workspace, Some(1));
        let location = state.locate_tab(tab).unwrap();
        assert_eq!((location.workspace, location.pane, location.tab_index), (1, to, 1));
        assert_eq!(ws(&state, 1).active_pane_id(), to);
    }

    #[test]
    fn the_last_tab_of_a_workspace_splits_another() {
        let mut state = state(vec![workspace("/tmp/a", 2), workspace("/tmp/b", 1)]);
        state.windows[0].active_workspace = Some(1);
        let tab = first_tab(ws(&state, 1));
        let target = ws(&state, 0).active_pane_id();
        let new = state.split_with_tab(tab, target, PaneDirection::Right, false).unwrap();
        assert_eq!(state.windows[0].workspaces.len(), 1);
        assert_eq!(state.windows[0].active_workspace, Some(0));
        assert_eq!(ws(&state, 0).split_tree().leaf_ids(), [target, new]);
        assert_eq!(ws(&state, 0).pane(new).unwrap().tabs().iter().map(|t| t.id).collect::<Vec<_>>(), [tab]);
        assert_eq!(ws(&state, 0).active_pane_id(), new);
    }

    #[test]
    fn moving_the_shown_workspace_s_last_tab_shows_where_it_went() {
        let mut state = state(vec![workspace("/tmp/a", 2), workspace("/tmp/b", 1)]);
        state.windows[0].active_workspace = Some(1);
        let tab = first_tab(ws(&state, 1));
        let a = ws(&state, 0).id;
        assert!(state.move_tab_to_workspace(tab, 0));
        assert_eq!(state.windows[0].workspaces.len(), 1);
        assert_eq!(state.active_workspace().map(|ws| ws.id), Some(a));
        assert_eq!(state.locate_tab(tab).unwrap().tab_index, 2);
    }

    #[test]
    fn a_window_s_only_workspace_keeps_its_last_tab() {
        let mut state = state(vec![workspace("/tmp/a", 1)]);
        state.windows.push(Window::new(vec![workspace("/tmp/b", 1)], Some(0)));
        let tab = first_tab(ws(&state, 0));
        let to = state.windows[1].workspaces[0].active_pane_id();
        assert_eq!(state.departure(tab), None);
        assert!(!state.move_tab_to_pane(tab, to, None));
        assert_eq!(state.split_with_tab(tab, to, PaneDirection::Right, false), None);
        assert_eq!(state.locate_tab(tab).unwrap().window, 0);
        assert_eq!(state.windows[1].workspaces[0].panes().len(), 1);
        // Within its own workspace, onto itself, nothing changes.
        let own = ws(&state, 0).active_pane_id();
        assert_eq!(state.split_with_tab(tab, own, PaneDirection::Right, false), None);
        assert_eq!(state.split_with_tab(tab, own, PaneDirection::Right, true), None);
        assert!(state.move_tab_to_pane(tab, own, None));
        assert_eq!(ws(&state, 0).panes().len(), 1);
        assert_eq!(first_tab(ws(&state, 0)), tab);
    }

    #[test]
    fn across_windows_the_last_tab_closes_its_workspace() {
        let mut state = state(vec![workspace("/tmp/a", 1), workspace("/tmp/b", 1)]);
        state.windows.push(Window::new(vec![workspace("/tmp/c", 1)], Some(0)));
        let tab = first_tab(ws(&state, 0));
        let to = state.windows[1].workspaces[0].active_pane_id();
        assert!(state.move_tab_to_pane(tab, to, None));
        assert_eq!(state.windows[0].workspaces.len(), 1);
        assert_eq!(state.windows[0].active_workspace, Some(0));
        assert_eq!(state.locate_tab(tab).unwrap().window, 1);
    }

    #[test]
    fn same_workspace_moves_defer_to_the_workspace() {
        let mut state = state(vec![workspace("/tmp/a", 3)]);
        let pane = ws(&state, 0).active_pane_id();
        let tab = first_tab(ws(&state, 0));
        assert!(state.move_tab_to_pane(tab, pane, None));
        assert_eq!(state.locate_tab(tab).unwrap().tab_index, 2);
    }

    #[test]
    fn splits_another_workspace_with_the_tab() {
        let mut state = state(vec![workspace("/tmp/a", 2), workspace("/tmp/b", 1)]);
        let tab = first_tab(ws(&state, 0));
        let target = ws(&state, 1).active_pane_id();
        let new = state.split_with_tab(tab, target, PaneDirection::Down, false).unwrap();
        assert_eq!(ws(&state, 1).split_tree().leaf_ids(), [target, new]);
        assert_eq!(ws(&state, 1).pane(new).unwrap().tabs()[0].id, tab);
        assert_eq!(ws(&state, 1).pane(new).unwrap().tabs().len(), 1);
        assert_eq!(ws(&state, 1).active_pane_id(), new);
        assert_eq!(ws(&state, 0).total_tab_count(), 1);
    }

    #[test]
    fn an_emptied_source_pane_closes() {
        let mut a = workspace("/tmp/a", 1);
        let first = a.active_pane_id();
        a.split_pane(first, boo_core::SplitDirection::Horizontal, None, false).unwrap();
        let tab = a.pane(first).unwrap().tabs()[0].id;
        let mut state = state(vec![a, workspace("/tmp/b", 1)]);
        let to = ws(&state, 1).active_pane_id();
        assert!(state.move_tab_to_pane(tab, to, None));
        assert!(ws(&state, 0).pane(first).is_none());
        assert_eq!(ws(&state, 0).panes().len(), 1);
    }

    #[test]
    fn move_to_workspace_appends_to_its_focused_pane() {
        let mut state = state(vec![workspace("/tmp/a", 2), workspace("/tmp/b", 2)]);
        let tab = first_tab(ws(&state, 0));
        assert!(state.move_tab_to_workspace(tab, 1));
        assert_eq!(state.locate_tab(tab).unwrap().tab_index, 2);
        assert!(!state.move_tab_to_workspace(tab, 1));
        assert!(!state.move_tab_to_workspace(tab, 9));
    }

    #[test]
    fn helpers_follow_their_parent_to_another_workspace() {
        let mut state = state(vec![workspace("/tmp/a", 3), workspace("/tmp/b", 1)]);
        let source = ws(&state, 0).active_pane_id();
        let pane = state.windows[0].workspaces[0].pane_mut(source).unwrap();
        let ids: Vec<Id> = pane.tabs().iter().map(|tab| tab.id).collect();
        pane.nest_helper(ids[2], ids[1]);
        assert!(state.move_tab_to_workspace(ids[1], 1));
        let to = ws(&state, 1).pane(ws(&state, 1).active_pane_id()).unwrap();
        let moved: Vec<Id> = to.tabs().iter().map(|tab| tab.id).collect();
        assert_eq!(moved[1..], [ids[1], ids[2]]);
        assert_eq!(to.helpers_of(1), [2]);
        assert_eq!(to.active_tab_id(), Some(ids[1]));
        assert_eq!(ws(&state, 0).total_tab_count(), 1);
    }

    #[test]
    fn helpers_follow_their_parent_into_a_split() {
        let mut state = state(vec![workspace("/tmp/a", 3)]);
        let source = ws(&state, 0).active_pane_id();
        let pane = state.windows[0].workspaces[0].pane_mut(source).unwrap();
        let ids: Vec<Id> = pane.tabs().iter().map(|tab| tab.id).collect();
        pane.nest_helper(ids[2], ids[1]);
        let split = state.split_with_tab(ids[1], source, PaneDirection::Right, false).unwrap();
        let to = ws(&state, 0).pane(split).unwrap();
        assert_eq!(to.tabs().iter().map(|tab| tab.id).collect::<Vec<_>>(), [ids[1], ids[2]]);
        assert_eq!(to.helpers_of(0), [1]);
        assert_eq!(ws(&state, 0).pane(source).unwrap().tabs().len(), 1);
    }

    #[test]
    fn a_tab_tears_off_into_a_new_window_with_its_helpers() {
        let mut state = state(vec![workspace("/tmp/a", 3)]);
        let source = ws(&state, 0).active_pane_id();
        let pane = state.windows[0].workspaces[0].pane_mut(source).unwrap();
        let ids: Vec<Id> = pane.tabs().iter().map(|tab| tab.id).collect();
        pane.nest_helper(ids[2], ids[1]);
        let frame = [100.0, 200.0, 800.0, 600.0];
        let id = state.move_tab_to_new_window(ids[1], Some(frame)).unwrap();
        assert_eq!(state.windows.len(), 2);
        assert_eq!(state.active_window, 1);
        let window = &state.windows[1];
        assert_eq!((window.id, window.frame, window.active_workspace), (id, Some(frame), Some(0)));
        let torn = &window.workspaces[0];
        assert_eq!(torn.folder_path, "/tmp/a");
        let pane = torn.pane(torn.active_pane_id()).unwrap();
        // Moved, not copied: the same ids, without the new workspace's own tab.
        assert_eq!(pane.tabs().iter().map(|tab| tab.id).collect::<Vec<_>>(), [ids[1], ids[2]]);
        assert_eq!(pane.helpers_of(0), [1]);
        assert_eq!(pane.active_tab_id(), Some(ids[1]));
        assert_eq!(ws(&state, 0).total_tab_count(), 1);
        assert_eq!(state.locate_tab(ids[1]).unwrap().window, 1);
    }

    #[test]
    fn tearing_off_closes_an_emptied_pane_and_workspace() {
        let mut a = workspace("/tmp/a", 1);
        let first = a.active_pane_id();
        a.split_pane(first, boo_core::SplitDirection::Horizontal, None, false).unwrap();
        let tab = a.pane(first).unwrap().tabs()[0].id;
        let mut state = state(vec![a, workspace("/tmp/b", 1)]);
        state.move_tab_to_new_window(tab, None).unwrap();
        assert!(ws(&state, 0).pane(first).is_none());
        let lone = first_tab(ws(&state, 1));
        state.windows[0].active_workspace = Some(1);
        state.move_tab_to_new_window(lone, None).unwrap();
        assert_eq!(state.windows[0].workspaces.len(), 1);
        assert_eq!(state.windows[0].active_workspace, Some(0));
        assert_eq!(state.windows.len(), 3);
    }

    #[test]
    fn the_last_tab_of_the_last_window_stays() {
        let mut state = state(vec![workspace("/tmp/a", 1)]);
        let tab = first_tab(ws(&state, 0));
        assert!(!state.can_tear_off(tab));
        assert_eq!(state.move_tab_to_new_window(tab, None), None);
        assert_eq!(state.windows.len(), 1);
        assert_eq!(state.locate_tab(tab).unwrap().window, 0);
    }

    #[test]
    fn a_window_s_last_tab_tears_off_and_its_window_closes() {
        let mut state = state(vec![workspace("/tmp/a", 1)]);
        state.windows.push(Window::new(vec![workspace("/tmp/b", 1)], Some(0)));
        let tab = first_tab(&state.windows[1].workspaces[0]);
        let id = state.move_tab_to_new_window(tab, None).unwrap();
        assert_eq!(state.windows.len(), 2);
        assert_eq!(state.windows[state.active_window].id, id);
        assert_eq!(state.locate_tab(tab).unwrap().window, state.active_window);
    }
}
