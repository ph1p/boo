//! List operations `AppSettings` runs on the saved groups. Each returns
//! whether it changed something; a group left without members is dropped,
//! as saving does, and so is one a change leaves with a single member: that
//! one goes back to the top level.

use super::WorkspaceGroup;
use std::collections::HashMap;

/// The group a workspace belongs to, if any.
pub fn group_for_member<'a>(groups: &'a [WorkspaceGroup], member: &str) -> Option<&'a WorkspaceGroup> {
    groups.iter().find(|group| group.members.iter().any(|m| m == member))
}

/// Workspace id to group id; the first group wins.
pub fn group_id_by_member(groups: &[WorkspaceGroup]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for group in groups {
        for member in &group.members {
            map.entry(member.clone()).or_insert_with(|| group.id.clone());
        }
    }
    map
}

fn update(groups: &mut Vec<WorkspaceGroup>, body: impl FnOnce(&mut Vec<WorkspaceGroup>)) -> bool {
    let before = groups.clone();
    body(groups);
    // A group of one that was one already (just made, say) stays.
    let shrunk = |group: &WorkspaceGroup| {
        group.members.len() == 1 && before.iter().any(|old| old.id == group.id && old.members.len() > 1)
    };
    groups.retain(|group| !group.members.is_empty() && !shrunk(group));
    *groups != before
}

fn position(groups: &[WorkspaceGroup], id: &str) -> Option<usize> {
    groups.iter().position(|group| group.id == id)
}

/// Puts a workspace into the group `id`, or into no group when None.
pub fn assign(groups: &mut Vec<WorkspaceGroup>, member: &str, to: Option<&str>) -> bool {
    update(groups, |groups| {
        for group in groups.iter_mut() {
            group.members.retain(|m| m != member);
        }
        if let Some(i) = to.and_then(|id| position(groups, id)) {
            groups[i].members.push(member.to_string());
        }
    })
}

/// Drops closed workspaces from their groups.
pub fn remove_members(groups: &mut Vec<WorkspaceGroup>, members: &[String]) -> bool {
    update(groups, |groups| {
        for group in groups.iter_mut() {
            group.members.retain(|m| !members.contains(m));
        }
    })
}

/// Creates a group holding `members` (moved out of their old groups) and
/// returns its id; None for a blank name or no members.
pub fn create(groups: &mut Vec<WorkspaceGroup>, name: &str, members: &[String]) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || members.is_empty() {
        return None;
    }
    let group = WorkspaceGroup::new(trimmed, members.to_vec());
    let id = group.id.clone();
    update(groups, |groups| {
        for existing in groups.iter_mut() {
            existing.members.retain(|m| !members.contains(m));
        }
        groups.push(group);
    });
    Some(id)
}

/// "Group", "Group 2", …: the first default name no group uses.
pub fn next_name(groups: &[WorkspaceGroup]) -> String {
    let name = |n: usize| if n == 1 { "Group".to_string() } else { format!("Group {n}") };
    let mut n = 1;
    while groups.iter().any(|group| group.name == name(n)) {
        n += 1;
    }
    name(n)
}

pub fn rename(groups: &mut Vec<WorkspaceGroup>, id: &str, name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    update(groups, |groups| {
        if let Some(i) = position(groups, id) {
            groups[i].name = trimmed.to_string();
        }
    })
}

pub fn set_collapsed(groups: &mut Vec<WorkspaceGroup>, id: &str, collapsed: bool) -> bool {
    update(groups, |groups| {
        if let Some(i) = position(groups, id) {
            groups[i].is_collapsed = collapsed;
        }
    })
}

/// Picking a preset clears any custom color.
pub fn set_color(groups: &mut Vec<WorkspaceGroup>, id: &str, color: super::WorkspaceColor) -> bool {
    update(groups, |groups| {
        if let Some(i) = position(groups, id) {
            groups[i].color = color;
            groups[i].custom_color_hex = None;
        }
    })
}

pub fn set_custom_color(groups: &mut Vec<WorkspaceGroup>, id: &str, color: super::Rgb) -> bool {
    update(groups, |groups| {
        if let Some(i) = position(groups, id) {
            groups[i].custom_color_hex = Some(color.hex_string());
        }
    })
}

/// Removes the group; its workspaces stay open, ungrouped.
pub fn delete(groups: &mut Vec<WorkspaceGroup>, id: &str) -> bool {
    update(groups, |groups| groups.retain(|group| group.id != id))
}

/// Where a dragged group lands: `raw` snapped to a group boundary, None
/// for a no-op drop. `moving` is the dragged group's member range,
/// `ranges` every group's, `first_unpinned` the first index past the
/// pinned workspaces.
pub fn drop_index(
    raw: usize,
    moving: std::ops::Range<usize>,
    ranges: &[std::ops::Range<usize>],
    first_unpinned: usize,
) -> Option<usize> {
    let mut index = raw.max(first_unpinned);
    // Never split another group: move to its nearer edge.
    if let Some(other) = ranges.iter().find(|r| **r != moving && r.start < index && index < r.end) {
        index = if index - other.start <= other.end - index { other.start } else { other.end };
    }
    if index >= moving.start && index <= moving.end {
        return None;
    }
    Some(index)
}
