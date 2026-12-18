//! Workspace order and group membership in one window: drag reorder, stacking one pill onto another, joining a group from
//! its header, moving a whole group, and keeping each group contiguous.
//! Loose workspaces and groups share one top-level order (see
//! `boo_core::workspace::top_level`): any mix of the two is valid.
//!
//! Groups live in the settings (`workspaceGroups`), the order in the session;
//! every function takes both and changes them together.

use boo_core::workspace::{groups, top_level, WorkspaceGroup};

use crate::Window;

/// The settings form of a workspace id: a group's member string.
fn member(window: &Window, index: usize) -> String {
    window.workspaces[index].id.to_string()
}

/// Whether workspace `index` can be in a group: pinned ones never are.
pub fn joins_groups(window: &Window, index: usize) -> bool {
    window.workspaces.get(index).is_some_and(|ws| !ws.is_pinned)
}

/// The group id of each workspace in bar order; pinned ones count as ungrouped.
pub fn group_ids(window: &Window, list: &[WorkspaceGroup]) -> Vec<Option<String>> {
    let by_member = groups::group_id_by_member(list);
    window
        .workspaces
        .iter()
        .map(|ws| if ws.is_pinned { None } else { by_member.get(&ws.id.to_string()).cloned() })
        .collect()
}

/// Moves workspace `from` to insertion index `to` of the pre-move list;
/// the shown workspace stays shown.
/// Pinned workspaces never move. Returns whether the order changed.
pub fn move_workspace(window: &mut Window, from: usize, to: usize) -> bool {
    let count = window.workspaces.len();
    if from == to || from >= count || to > count || window.workspaces[from].is_pinned {
        return false;
    }
    let dest = if to > from { to - 1 } else { to };
    if dest == from {
        return false;
    }
    let ws = window.workspaces.remove(from);
    window.workspaces.insert(dest, ws);
    if let Some(active) = window.active_workspace {
        window.active_workspace = Some(if active == from {
            dest
        } else if from < active && dest >= active {
            active - 1
        } else if from > active && dest <= active {
            active + 1
        } else {
            active
        });
    }
    true
}

/// A drag reorder: moves, then lets the drop position decide membership.
/// Returns whether anything changed.
pub fn reorder(window: &mut Window, list: &mut Vec<WorkspaceGroup>, from: usize, to: usize) -> bool {
    if !move_workspace(window, from, to) {
        return false;
    }
    let dest = if to > from { to - 1 } else { to };
    sync_after_move(window, list, dest);
    cluster(window, list);
    true
}

/// A drag out of a group's dropdown: moves `from` to insertion index `to`
/// and takes it out of its group, unless it lands between two fellow members
/// (of a group the bar shows open). A drop right beside its old place still
/// takes it out. Returns whether anything changed.
pub fn move_out(window: &mut Window, list: &mut Vec<WorkspaceGroup>, from: usize, to: usize) -> bool {
    if !joins_groups(window, from) {
        return false;
    }
    let moved = move_workspace(window, from, to);
    let index = if moved && to > from {
        to - 1
    } else if moved {
        to
    } else {
        from
    };
    let ids = group_ids(window, list);
    let own = ids[index].as_deref();
    let beside = |i: Option<usize>| i.and_then(|i| ids.get(i)).is_some_and(|gid| gid.as_deref() == own);
    let inside = own.is_some() && beside(index.checked_sub(1)) && beside(Some(index + 1));
    let mut changed = moved;
    if !inside {
        changed |= groups::assign(list, &member(window, index), None);
    }
    changed |= sync_after_move(window, list, index);
    cluster(window, list);
    changed
}

/// After a drag reorder of the workspace now at `index`: dropping between two
/// members of a group joins it, dragging a member away from all of its group
/// leaves it (unless its other members live only in another window).
pub fn sync_after_move(window: &Window, list: &mut Vec<WorkspaceGroup>, index: usize) -> bool {
    if index >= window.workspaces.len() {
        return false;
    }
    let ids = group_ids(window, list);
    let group_of = |i: Option<usize>| i.and_then(|i| ids.get(i).cloned().flatten());
    let own = group_of(Some(index));
    let above = group_of(index.checked_sub(1));
    let below = group_of(Some(index + 1));
    let member = member(window, index);
    if above.is_some() && above == below && above != own {
        return groups::assign(list, &member, above.as_deref());
    }
    let Some(own) = own else { return false };
    if above.as_deref() == Some(own.as_str()) || below.as_deref() == Some(own.as_str()) {
        return false;
    }
    let others_here = ids.iter().enumerate().any(|(i, gid)| i != index && gid.as_deref() == Some(own.as_str()));
    let others_anywhere = list.iter().find(|g| g.id == own).is_some_and(|g| g.members.iter().any(|m| *m != member));
    if others_here || !others_anywhere {
        return groups::assign(list, &member, None);
    }
    false
}

/// Keeps the top-level rules (see [`top_level`]): each group's members are
/// gathered at its first member's place; pinned workspaces stay put. Runs
/// after every change and on restore, which migrates older sessions whose
/// groups were split. Returns whether anything moved.
pub fn cluster(window: &mut Window, list: &[WorkspaceGroup]) -> bool {
    let ids = group_ids(window, list);
    let slots = slots(window, &ids);
    let order = top_level::normalized(&slots);
    apply_order(window, &order)
}

/// Each workspace's part in the top level, from [`group_ids`].
pub fn slots<'a>(window: &Window, ids: &'a [Option<String>]) -> Vec<top_level::Slot<'a>> {
    window
        .workspaces
        .iter()
        .zip(ids)
        .map(|(ws, gid)| top_level::Slot { pinned: ws.is_pinned, group: gid.as_deref() })
        .collect()
}

/// Puts the workspaces in `order` (old indexes, a permutation); the shown
/// workspace stays shown. Returns whether the order changed.
pub fn apply_order(window: &mut Window, order: &[usize]) -> bool {
    let count = window.workspaces.len();
    let mut seen = vec![false; count];
    if order.len() != count || order.iter().any(|&i| i >= count || std::mem::replace(&mut seen[i], true)) {
        return false;
    }
    if order.iter().enumerate().all(|(new, &old)| new == old) {
        return false;
    }
    let mut old: Vec<Option<boo_core::workspace::Workspace>> = window.workspaces.drain(..).map(Some).collect();
    window.workspaces = order.iter().filter_map(|&i| old[i].take()).collect();
    window.active_workspace = window.active_workspace.and_then(|active| order.iter().position(|&i| i == active));
    true
}

/// Moves workspace `moved` right after `anchor`.
fn place_after(window: &mut Window, moved: usize, anchor: usize) {
    move_workspace(window, moved, anchor + 1);
}

/// Drop of workspace `from` onto the pill `onto`: join the target's group, or
/// start a new group ("Group", "Group 2", …) holding both. The dragged pill
/// lands right after the target.
pub fn stack(window: &mut Window, list: &mut Vec<WorkspaceGroup>, from: usize, onto: usize) -> bool {
    if from == onto || !joins_groups(window, from) || !joins_groups(window, onto) {
        return false;
    }
    let moved = member(window, from);
    let anchor = member(window, onto);
    match groups::group_for_member(list, &anchor).map(|g| g.id.clone()) {
        Some(gid) => {
            groups::assign(list, &moved, Some(&gid));
        }
        None => {
            let name = groups::next_name(list);
            groups::create(list, &name, &[anchor, moved]);
        }
    }
    place_after(window, from, onto);
    cluster(window, list);
    true
}

/// Drop of workspace `from` onto a group's header: join it at its end.
pub fn move_into_group(window: &mut Window, list: &mut Vec<WorkspaceGroup>, from: usize, group: &str) -> bool {
    if !joins_groups(window, from) {
        return false;
    }
    let Some(members) = list.iter().find(|g| g.id == group).map(|g| g.members.clone()) else { return false };
    let moved = member(window, from);
    let last = window
        .workspaces
        .iter()
        .enumerate()
        .rev()
        .find(|(i, ws)| *i != from && !ws.is_pinned && members.contains(&ws.id.to_string()))
        .map(|(i, _)| i);
    groups::assign(list, &moved, Some(group));
    if let Some(last) = last {
        place_after(window, from, last);
    }
    cluster(window, list);
    true
}

/// Drag of a group header: moves every member, in order, to insertion index
/// `to` of the current list. A drop inside the group does nothing.
pub fn move_group(window: &mut Window, list: &[WorkspaceGroup], group: &str, to: usize) -> bool {
    let ids = group_ids(window, list);
    let members: Vec<boo_core::Id> = (0..window.workspaces.len())
        .filter(|i| ids[*i].as_deref() == Some(group))
        .map(|i| window.workspaces[i].id)
        .collect();
    if members.is_empty() || to > window.workspaces.len() {
        return false;
    }
    let anchor = window.workspaces.get(to).map(|ws| ws.id);
    if anchor.is_some_and(|a| members.contains(&a)) {
        return false;
    }
    let mut changed = false;
    for id in members {
        let Some(from) = window.workspaces.iter().position(|ws| ws.id == id) else { continue };
        let to =
            anchor.and_then(|a| window.workspaces.iter().position(|ws| ws.id == a)).unwrap_or(window.workspaces.len());
        changed |= move_workspace(window, from, to);
    }
    changed
}

/// Index ranges of each group's run in bar order, for [`groups::drop_index`].
pub fn group_ranges(window: &Window, list: &[WorkspaceGroup]) -> Vec<(String, std::ops::Range<usize>)> {
    let ids = group_ids(window, list);
    let mut ranges: Vec<(String, std::ops::Range<usize>)> = Vec::new();
    for (i, gid) in ids.iter().enumerate() {
        let Some(gid) = gid else { continue };
        match ranges.last_mut() {
            Some((last, range)) if last == gid && range.end == i => range.end = i + 1,
            _ => ranges.push((gid.clone(), i..i + 1)),
        }
    }
    ranges
}

#[cfg(test)]
#[path = "workspace_order/tests.rs"]
mod tests;
