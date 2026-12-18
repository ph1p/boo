//! Tab moves and tab group changes the tab bars ask for, and how the app
//! runs them against the core. Moves keep a tab's id, so its terminal
//! session goes with it.

use boo_core::pane::{Pane, WorkspaceColor};
use boo_core::tab_drop::Departure;
use boo_core::{Id, PaneDirection};

use crate::core::GuiCore;

/// One change to a pane's tabs or groups.
#[derive(Clone, Debug, PartialEq)]
pub enum TabOp {
    /// Move a tab into `to_pane` (any workspace) before `index`; `None`
    /// appends. Within one pane this reorders.
    MoveTab {
        tab: Id,
        to_pane: Id,
        index: Option<usize>,
    },
    /// Move a tab into a new pane split off `pane` toward `direction`;
    /// `whole_workspace`: the new pane spans that side of the workspace.
    SplitWithTab {
        tab: Id,
        pane: Id,
        direction: PaneDirection,
        whole_workspace: bool,
    },
    /// Swap two panes' places.
    SwapPanes(Id, Id),
    /// Move a tab to the end of another workspace's focused pane.
    MoveToWorkspace {
        tab: Id,
        workspace: usize,
    },
    /// Group tab `source` with tab `target` of the same pane.
    GroupTabs {
        pane: Id,
        source: usize,
        target: usize,
    },
    /// Start a group holding tab `index`.
    NewGroup {
        pane: Id,
        index: usize,
    },
    AddToGroup {
        pane: Id,
        index: usize,
        group: Id,
    },
    RemoveFromGroup {
        pane: Id,
        index: usize,
    },
    /// Collapse or expand a group.
    ToggleGroup {
        pane: Id,
        group: Id,
    },
    RenameGroup {
        pane: Id,
        group: Id,
        name: String,
    },
    SetGroupColor {
        pane: Id,
        group: Id,
        color: WorkspaceColor,
    },
    /// Keep the tabs, drop the group.
    Ungroup {
        pane: Id,
        group: Id,
    },
    /// Close every tab of the group.
    CloseGroup {
        pane: Id,
        group: Id,
    },
    /// Keep the compose editor's unsent script with its tab.
    SetComposeDraft {
        tab: Id,
        draft: String,
    },
    /// Set panel cards' shares of their pane's height; `None` goes back
    /// to an even share.
    SetCardWeights(Vec<(Id, Option<f64>)>),
    /// List tabs vertically (`tabOverflowMode` Vertical) or along the top.
    SetVerticalTabs(bool),
    /// Put the vertical tab column on the right (`verticalTabSide`) or left.
    SetVerticalTabsRight(bool),
}

/// The name of the workspace a drop of its last tab into another workspace
/// would close; Swift asks before such a drop. `None` for every other op,
/// "Move to Workspace" included (Swift moves that one without asking).
pub fn closes_workspace(core: &GuiCore, op: &TabOp) -> Option<String> {
    let (tab, to_pane) = match op {
        TabOp::MoveTab { tab, to_pane, .. } => (*tab, *to_pane),
        TabOp::SplitWithTab { tab, pane, .. } => (*tab, *pane),
        _ => return None,
    };
    core.handler().with_state(|state| {
        let from = state.locate_tab(tab)?;
        if state.locate_pane(to_pane)? == (from.window, from.workspace) {
            return None;
        }
        let ws = &state.windows[from.window].workspaces[from.workspace];
        (state.departure(tab)? == Departure::WorkspaceCloses).then(|| ws.display_name())
    })
}

/// Runs `op`. Returns the tabs to close (through the app's close, which
/// asks about unsaved editors), for [`TabOp::CloseGroup`].
pub fn apply(core: &GuiCore, op: TabOp) -> Vec<Id> {
    if let TabOp::SetVerticalTabs(vertical) = op {
        use boo_core::settings::TabOverflowMode;
        let mode = if vertical { TabOverflowMode::Vertical } else { TabOverflowMode::Scroll };
        core.write_settings(|settings| settings.set_tab_overflow_mode(mode));
        return Vec::new();
    }
    if let TabOp::SetVerticalTabsRight(right) = op {
        use boo_core::settings::VerticalTabSide;
        let side = if right { VerticalTabSide::Right } else { VerticalTabSide::Left };
        core.write_settings(|settings| settings.set_vertical_tab_side(side));
        return Vec::new();
    }
    core.handler().update(|state, _, events| {
        let shown = state.active_workspace().map(|ws| ws.id);
        let closing = run(state, events, op);
        // A move that emptied and closed the shown workspace shows another.
        let now = state.active_workspace().map(|ws| ws.id);
        if let Some(now) = now.filter(|now| Some(*now) != shown) {
            events.workspace_switched(now);
        }
        closing
    })
}

fn run(state: &mut boo_app::AppState, events: &boo_app::Events, op: TabOp) -> Vec<Id> {
    match op {
        TabOp::MoveTab { tab, to_pane, index } => {
            if state.move_tab_to_pane(tab, to_pane, index) {
                events.focus_changed(to_pane);
            }
            Vec::new()
        }
        TabOp::SplitWithTab { tab, pane, direction, whole_workspace } => {
            if let Some(new_pane) = state.split_with_tab(tab, pane, direction, whole_workspace) {
                events.focus_changed(new_pane);
            }
            Vec::new()
        }
        TabOp::SwapPanes(a, b) => {
            if let Some(ws) = state.active_workspace_mut() {
                ws.swap_panes(a, b);
            }
            Vec::new()
        }
        TabOp::MoveToWorkspace { tab, workspace } => {
            state.move_tab_to_workspace(tab, workspace);
            Vec::new()
        }
        TabOp::SetComposeDraft { tab, draft } => {
            state.with_tab(tab, |pane, index| {
                if let Some(tab) = pane.tab_mut(index) {
                    tab.state.compose_draft = draft;
                }
            });
            Vec::new()
        }
        TabOp::SetCardWeights(weights) => {
            for (tab, weight) in weights {
                state.with_tab(tab, |pane, index| {
                    if let Some(tab) = pane.tab_mut(index) {
                        tab.state.card_weight = weight;
                    }
                });
            }
            Vec::new()
        }
        TabOp::CloseGroup { pane, group } => {
            let Some(ws) = state.active_workspace_mut() else { return Vec::new() };
            let Some(p) = ws.pane(pane) else { return Vec::new() };
            p.tab_indices_in_group(group).into_iter().map(|index| p.tabs()[index].id).collect()
        }
        op => {
            let pane = op_pane(&op);
            if let Some(p) = pane.and_then(|pane| state.active_workspace_mut()?.pane_mut(pane)) {
                change_group(p, op);
            }
            Vec::new()
        }
    }
}

/// The pane a group change applies to.
fn op_pane(op: &TabOp) -> Option<Id> {
    match op {
        TabOp::GroupTabs { pane, .. }
        | TabOp::NewGroup { pane, .. }
        | TabOp::AddToGroup { pane, .. }
        | TabOp::RemoveFromGroup { pane, .. }
        | TabOp::ToggleGroup { pane, .. }
        | TabOp::RenameGroup { pane, .. }
        | TabOp::SetGroupColor { pane, .. }
        | TabOp::Ungroup { pane, .. }
        | TabOp::CloseGroup { pane, .. } => Some(*pane),
        TabOp::MoveTab { .. }
        | TabOp::SplitWithTab { .. }
        | TabOp::SwapPanes(..)
        | TabOp::MoveToWorkspace { .. }
        | TabOp::SetComposeDraft { .. }
        | TabOp::SetCardWeights(..)
        | TabOp::SetVerticalTabs(_)
        | TabOp::SetVerticalTabsRight(_) => None,
    }
}

/// Applies a group change to one pane, as the Swift pane view does.
pub fn change_group(pane: &mut Pane, op: TabOp) {
    match op {
        TabOp::GroupTabs { source, target, .. } => {
            pane.group_tab(source, target);
        }
        TabOp::NewGroup { index, .. } => {
            pane.create_group(&[index]);
        }
        TabOp::AddToGroup { index, group, .. } => pane.add_tab_to_group(index, group),
        TabOp::RemoveFromGroup { index, .. } => pane.remove_tab_from_group(index),
        TabOp::ToggleGroup { group, .. } => toggle_group(pane, group),
        TabOp::RenameGroup { group, name, .. } => {
            let name = name.trim().to_string();
            if !name.is_empty() {
                pane.update_group(group, |g| g.name = name);
            }
        }
        TabOp::SetGroupColor { group, color, .. } => pane.update_group(group, |g| g.color = color),
        TabOp::Ungroup { group, .. } => pane.ungroup(group),
        _ => {}
    }
}

/// Collapses or expands a group. Collapsing the group of the active tab
/// first activates a tab outside it; with none, nothing happens.
pub fn toggle_group(pane: &mut Pane, group: Id) {
    let Some(collapsed) = pane.group(Some(group)).map(|g| g.is_collapsed) else { return };
    if !collapsed && pane.active_tab().is_some_and(|tab| tab.group_id == Some(group)) {
        let Some(outside) = pane.outside_tab_index(group) else { return };
        pane.set_active_tab(outside);
    }
    pane.update_group(group, |g| g.is_collapsed = !collapsed);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(n: usize) -> Pane {
        let mut pane = Pane::default();
        for i in 0..n {
            pane.add_tab(&format!("/tmp/t{i}"), None);
        }
        pane.set_active_tab(0);
        pane
    }

    #[test]
    fn grouping_two_tabs_and_ungrouping() {
        let mut p = pane(3);
        let id = p.id;
        change_group(&mut p, TabOp::GroupTabs { pane: id, source: 2, target: 0 });
        let group = p.tabs()[0].group_id.expect("grouped");
        assert_eq!(p.tab_indices_in_group(group), [0, 1]);
        change_group(&mut p, TabOp::Ungroup { pane: id, group });
        assert!(p.tabs().iter().all(|tab| tab.group_id.is_none()));
        assert!(p.groups().is_empty());
    }

    #[test]
    fn new_add_remove_rename_and_color() {
        let mut p = pane(3);
        let id = p.id;
        change_group(&mut p, TabOp::NewGroup { pane: id, index: 1 });
        let group = p.tabs()[1].group_id.expect("grouped");
        change_group(&mut p, TabOp::AddToGroup { pane: id, index: 2, group });
        assert_eq!(p.tab_indices_in_group(group).len(), 2);
        change_group(&mut p, TabOp::RenameGroup { pane: id, group, name: "  api ".into() });
        change_group(&mut p, TabOp::SetGroupColor { pane: id, group, color: WorkspaceColor::Pink });
        let g = p.group(Some(group)).unwrap();
        assert_eq!((g.name.as_str(), g.color), ("api", WorkspaceColor::Pink));
        // A blank name keeps the old one.
        change_group(&mut p, TabOp::RenameGroup { pane: id, group, name: " ".into() });
        assert_eq!(p.group(Some(group)).unwrap().name, "api");
        let member = p.tab_indices_in_group(group)[0];
        change_group(&mut p, TabOp::RemoveFromGroup { pane: id, index: member });
        assert_eq!(p.tab_indices_in_group(group).len(), 1);
    }

    #[test]
    fn collapsing_the_active_group_activates_a_tab_outside() {
        let mut p = pane(3);
        let id = p.id;
        let group = p.create_group(&[0, 1]).unwrap();
        p.set_active_tab(0);
        toggle_group(&mut p, group);
        assert!(p.group(Some(group)).unwrap().is_collapsed);
        assert_eq!(p.active_tab_index(), Some(2));
        assert!(p.is_tab_hidden(0) && p.is_tab_hidden(1));
        change_group(&mut p, TabOp::ToggleGroup { pane: id, group });
        assert!(!p.group(Some(group)).unwrap().is_collapsed);
    }

    #[test]
    fn a_group_holding_every_tab_does_not_collapse_while_active() {
        let mut p = pane(2);
        let group = p.create_group(&[0, 1]).unwrap();
        toggle_group(&mut p, group);
        assert!(!p.group(Some(group)).unwrap().is_collapsed);
    }
}
