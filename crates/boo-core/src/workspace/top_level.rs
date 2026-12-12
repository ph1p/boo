//! The bar's top level: one ordered list in which loose workspaces and
//! groups interleave freely (workspace, group, group, workspace, …).
//!
//! The order lives in a window's workspace list; a group is a contiguous run
//! of its members in it. Pinned workspaces never join a group; they usually
//! lead the list, and nothing moves past that lead. [`normalized`] gathers a
//! split group, as an older session can hold, without changing anything
//! else.

use std::ops::Range;

/// One workspace's part in the order: whether it is pinned, and its group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot<'a> {
    pub pinned: bool,
    pub group: Option<&'a str>,
}

impl<'a> Slot<'a> {
    pub fn loose() -> Self {
        Self { pinned: false, group: None }
    }

    pub fn pinned() -> Self {
        Self { pinned: true, group: None }
    }

    pub fn member(group: &'a str) -> Self {
        Self { pinned: false, group: Some(group) }
    }

    /// The group that counts: a pinned workspace never sits in one.
    fn group(&self) -> Option<&'a str> {
        if self.pinned {
            None
        } else {
            self.group
        }
    }
}

/// One entry of the top level, by workspace index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TopItem {
    /// A pinned or ungrouped workspace.
    Workspace(usize),
    /// A group and the run of its members.
    Group { id: String, members: Range<usize> },
}

impl TopItem {
    /// The workspace indexes this entry covers.
    pub fn range(&self) -> Range<usize> {
        match self {
            TopItem::Workspace(index) => *index..*index + 1,
            TopItem::Group { members, .. } => members.clone(),
        }
    }
}

/// The top-level entries of `slots` in order. Each run of one group is an
/// entry; a list that splits a group yields one entry per run.
pub fn items(slots: &[Slot]) -> Vec<TopItem> {
    let mut items: Vec<TopItem> = Vec::new();
    for (index, slot) in slots.iter().enumerate() {
        let Some(group) = slot.group() else {
            items.push(TopItem::Workspace(index));
            continue;
        };
        match items.last_mut() {
            Some(TopItem::Group { id, members }) if id == group && members.end == index => members.end = index + 1,
            _ => items.push(TopItem::Group { id: group.to_string(), members: index..index + 1 }),
        }
    }
    items
}

/// The order that keeps the top-level rules, as old indexes: everything in
/// its order, with each group's members gathered at its first member's
/// place. Pinned workspaces stay where they are. A valid list maps to
/// itself.
pub fn normalized(slots: &[Slot]) -> Vec<usize> {
    let mut order = Vec::with_capacity(slots.len());
    let mut placed = vec![false; slots.len()];
    for index in 0..slots.len() {
        if placed[index] {
            continue;
        }
        match slots[index].group() {
            None => {
                placed[index] = true;
                order.push(index);
            }
            Some(group) => {
                for member in index..slots.len() {
                    if !placed[member] && slots[member].group() == Some(group) {
                        placed[member] = true;
                        order.push(member);
                    }
                }
            }
        }
    }
    order
}

/// Whether `slots` already keeps the top-level rules.
pub fn is_normalized(slots: &[Slot]) -> bool {
    normalized(slots).iter().enumerate().all(|(new, &old)| new == old)
}

/// The order after moving top-level entry `from` before entry `to` (`to` may
/// equal the entry count, for the end), as old indexes. None for a pinned
/// entry, an index out of range, or a move that changes nothing. A move into
/// the pinned lead lands right after it.
pub fn move_item(slots: &[Slot], from: usize, to: usize) -> Option<Vec<usize>> {
    let items = items(slots);
    let moving = items.get(from)?;
    if to > items.len() || matches!(moving, TopItem::Workspace(i) if slots[*i].pinned) {
        return None;
    }
    let lead = items.iter().take_while(|item| matches!(item, TopItem::Workspace(i) if slots[*i].pinned)).count();
    let to = to.max(lead);
    if to == from || to == from + 1 {
        return None;
    }
    let mut order: Vec<TopItem> = items.clone();
    let item = order.remove(from);
    order.insert(if to > from { to - 1 } else { to }, item);
    Some(order.iter().flat_map(TopItem::range).collect())
}

#[cfg(test)]
#[path = "top_level_tests.rs"]
mod tests;
