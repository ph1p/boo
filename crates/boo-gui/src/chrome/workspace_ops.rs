//! Workspace moves and workspace group changes the workspace bar asks for,
//! and how the app runs them against the core. The order lives in the
//! session, the groups in the settings (`workspaceGroups`, Swift's shape);
//! `boo_app::workspace_order` keeps both in step.

use boo_app::workspace_order as order;
use boo_core::pane::WorkspaceColor;
use boo_core::workspace::{groups, Rgb, WorkspaceGroup, WorkspaceSettings};
use boo_core::Id;

use crate::core::GuiCore;

/// One change to the workspace order or to a workspace group. Indices are
/// bar positions of the frame that asked.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkspaceOp {
    /// Drag reorder: `from` to insertion index `to` of the pre-move list.
    /// The drop position decides group membership.
    Reorder {
        from: usize,
        to: usize,
    },
    /// Drag of a group member out of a dropdown to insertion index `to`: it
    /// leaves its group unless it lands between two fellow members.
    MoveOut {
        from: usize,
        to: usize,
    },
    /// Drop of `from` onto the pill `onto`: join its group, or start one.
    Stack {
        from: usize,
        onto: usize,
    },
    /// Drop of `from` onto a group's header.
    JoinGroup {
        from: usize,
        group: String,
    },
    /// Drag of a group header to insertion index `to`.
    MoveGroup {
        group: String,
        to: usize,
    },
    /// Put a workspace into a group, or into none.
    Assign {
        workspace: Id,
        group: Option<String>,
    },
    /// A new group holding the workspace.
    NewGroup {
        workspace: Id,
        name: String,
    },
    RenameGroup {
        group: String,
        name: String,
    },
    SetGroupColor {
        group: String,
        color: WorkspaceColor,
    },
    /// A group's own colour, over its preset.
    SetGroupCustomColor {
        group: String,
        color: Rgb,
    },
    /// A workspace's preset color; drops a custom one.
    SetColor {
        workspace: Id,
        color: WorkspaceColor,
    },
    /// A workspace's own colour, over its preset.
    SetCustomColor {
        workspace: Id,
        color: Rgb,
    },
    /// Replaces a workspace's settings overrides.
    SetSettings {
        workspace: Id,
        settings: Box<WorkspaceSettings>,
    },
    /// A workspace's base folder; `~` stands for home. Ignored unless it
    /// is a folder.
    SetFolder {
        workspace: Id,
        folder: String,
    },
    /// Collapse or expand a group.
    ToggleGroup(String),
    /// Keep the workspaces, drop the group.
    Ungroup(String),
}

/// Runs `op`; returns whether anything changed.
pub fn apply(core: &GuiCore, op: WorkspaceOp) -> bool {
    if session_group(&op).is_some() {
        // A tmux session's group is the session's, not the settings': it
        // only folds.
        if let WorkspaceOp::ToggleGroup(group) = &op {
            super::tmux_session::toggle(group);
            return true;
        }
        return false;
    }
    core.handler().update(|state, _, _| {
        match op {
            WorkspaceOp::SetSettings { workspace, settings } => {
                return state.set_workspace_settings(workspace, *settings)
            }
            WorkspaceOp::SetFolder { workspace, folder } => return state.set_workspace_folder(workspace, &folder),
            _ => {}
        }
        let mut list = state.settings.workspace_groups();
        let before = list.clone();
        let Some(window) = state.window_mut() else { return false };
        let mut changed = run(window, &mut list, op);
        changed |= order::cluster(window, &list);
        if list != before {
            state.settings.set_workspace_groups(&list);
            changed = true;
        }
        changed
    })
}

/// The tmux session group `op` acts on, if any.
fn session_group(op: &WorkspaceOp) -> Option<&str> {
    let group = match op {
        WorkspaceOp::JoinGroup { group, .. }
        | WorkspaceOp::MoveGroup { group, .. }
        | WorkspaceOp::RenameGroup { group, .. }
        | WorkspaceOp::SetGroupColor { group, .. }
        | WorkspaceOp::SetGroupCustomColor { group, .. }
        | WorkspaceOp::ToggleGroup(group)
        | WorkspaceOp::Ungroup(group) => group.as_str(),
        WorkspaceOp::Assign { group: Some(group), .. } => group.as_str(),
        _ => return None,
    };
    super::tmux_session::is_session(group).then_some(group)
}

fn run(window: &mut boo_app::Window, list: &mut Vec<WorkspaceGroup>, op: WorkspaceOp) -> bool {
    let member = |id: Id| id.to_string();
    match op {
        WorkspaceOp::Reorder { from, to } => order::reorder(window, list, from, to),
        WorkspaceOp::MoveOut { from, to } => order::move_out(window, list, from, to),
        WorkspaceOp::Stack { from, onto } => order::stack(window, list, from, onto),
        WorkspaceOp::JoinGroup { from, group } => order::move_into_group(window, list, from, &group),
        WorkspaceOp::MoveGroup { group, to } => order::move_group(window, list, &group, to),
        WorkspaceOp::Assign { workspace, group } => groups::assign(list, &member(workspace), group.as_deref()),
        WorkspaceOp::NewGroup { workspace, name } => groups::create(list, &name, &[member(workspace)]).is_some(),
        WorkspaceOp::RenameGroup { group, name } => groups::rename(list, &group, &name),
        WorkspaceOp::SetGroupColor { group, color } => groups::set_color(list, &group, color),
        WorkspaceOp::SetGroupCustomColor { group, color } => groups::set_custom_color(list, &group, color),
        WorkspaceOp::ToggleGroup(group) => {
            let collapsed = list.iter().find(|g| g.id == group).is_some_and(|g| g.is_collapsed);
            groups::set_collapsed(list, &group, !collapsed)
        }
        WorkspaceOp::Ungroup(group) => groups::delete(list, &group),
        WorkspaceOp::SetColor { workspace, color } => {
            let Some(ws) = window.workspaces.iter_mut().find(|ws| ws.id == workspace) else { return false };
            let changed = ws.color != color || ws.custom_color.is_some();
            ws.color = color;
            ws.custom_color = None;
            changed
        }
        WorkspaceOp::SetCustomColor { workspace, color } => {
            let Some(ws) = window.workspaces.iter_mut().find(|ws| ws.id == workspace) else { return false };
            let changed = ws.custom_color != Some(color);
            ws.custom_color = Some(color);
            changed
        }
        // Run by `apply`, which has the whole state.
        WorkspaceOp::SetSettings { .. } | WorkspaceOp::SetFolder { .. } => false,
    }
}
