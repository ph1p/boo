use super::*;
use boo_core::workspace::{SidebarWorkspaceState, Workspace};

/// A window with workspaces named by `names`; `*` marks a pinned one.
fn window(names: &[&str]) -> Window {
    let workspaces = names
        .iter()
        .map(|name| {
            let mut ws =
                Workspace::new(format!("/tmp/{}", name.trim_end_matches('*')), SidebarWorkspaceState::default());
            ws.is_pinned = name.ends_with('*');
            ws
        })
        .collect();
    Window::new(workspaces, Some(0))
}

fn names(window: &Window) -> Vec<String> {
    window.workspaces.iter().map(|ws| ws.folder_path.trim_start_matches("/tmp/").to_string()).collect()
}

fn id(window: &Window, name: &str) -> String {
    let index = names(window).iter().position(|n| n == name).expect("workspace");
    window.workspaces[index].id.to_string()
}

fn group(window: &Window, name: &str, members: &[&str]) -> WorkspaceGroup {
    WorkspaceGroup::new(name, members.iter().map(|m| id(window, m)).collect())
}

fn group_of(window: &Window, list: &[WorkspaceGroup], name: &str) -> Option<String> {
    groups::group_for_member(list, &id(window, name)).map(|g| g.name.clone())
}

#[test]
fn move_follows_swift_insertion_index_and_keeps_the_active_workspace() {
    let mut w = window(&["a", "b", "c", "d"]);
    w.active_workspace = Some(1);
    assert!(move_workspace(&mut w, 0, 3));
    assert_eq!(names(&w), ["b", "c", "a", "d"]);
    assert_eq!(w.active_workspace, Some(0));
    assert!(move_workspace(&mut w, 3, 0));
    assert_eq!(names(&w), ["d", "b", "c", "a"]);
    assert_eq!(w.active_workspace, Some(1));
    // Own spot and the spot after it are no moves.
    assert!(!move_workspace(&mut w, 1, 1));
    assert!(!move_workspace(&mut w, 1, 2));
    assert!(!move_workspace(&mut w, 9, 0));
}

#[test]
fn pinned_workspaces_never_move() {
    let mut w = window(&["p*", "a", "b"]);
    assert!(!move_workspace(&mut w, 0, 3));
    assert_eq!(names(&w), ["p", "a", "b"]);
}

#[test]
fn dropping_between_two_members_joins_their_group() {
    let mut w = window(&["a", "b", "c", "x"]);
    let mut list = vec![group(&w, "G", &["b", "c"])];
    assert!(reorder(&mut w, &mut list, 3, 2));
    assert_eq!(names(&w), ["a", "b", "x", "c"]);
    assert_eq!(group_of(&w, &list, "x").as_deref(), Some("G"));
}

#[test]
fn dragging_a_member_away_leaves_its_group() {
    let mut w = window(&["a", "b", "c", "d"]);
    let mut list = vec![group(&w, "G", &["a", "b", "c"])];
    assert!(reorder(&mut w, &mut list, 0, 4));
    assert_eq!(names(&w), ["b", "c", "d", "a"]);
    assert_eq!(group_of(&w, &list, "a"), None);
    assert_eq!(group_of(&w, &list, "b").as_deref(), Some("G"));
}

#[test]
fn moving_within_a_group_keeps_membership() {
    let mut w = window(&["a", "b", "c", "d"]);
    let mut list = vec![group(&w, "G", &["a", "b", "c"])];
    assert!(reorder(&mut w, &mut list, 0, 2));
    assert_eq!(names(&w), ["b", "a", "c", "d"]);
    assert_eq!(group_of(&w, &list, "a").as_deref(), Some("G"));
}

#[test]
fn a_last_member_moved_away_drops_the_group() {
    let mut w = window(&["a", "b", "c"]);
    let mut list = vec![group(&w, "G", &["a"])];
    assert!(reorder(&mut w, &mut list, 0, 3));
    assert!(list.is_empty());
}

#[test]
fn a_member_whose_group_lives_elsewhere_stays() {
    let mut w = window(&["a", "b"]);
    let mut list = vec![group(&w, "G", &["a"])];
    list[0].members.push("OTHER-WINDOW".into());
    assert!(reorder(&mut w, &mut list, 0, 2));
    assert_eq!(group_of(&w, &list, "a").as_deref(), Some("G"));
}

#[test]
fn cluster_pulls_members_behind_the_first_run() {
    let mut w = window(&["a", "x", "b", "y", "c"]);
    w.active_workspace = Some(4);
    let list = vec![group(&w, "G", &["a", "b", "c"])];
    assert!(cluster(&mut w, &list));
    assert_eq!(names(&w), ["a", "b", "c", "x", "y"]);
    assert_eq!(w.active_workspace, Some(2));
    assert!(!cluster(&mut w, &list));
}

#[test]
fn cluster_ignores_pinned_members() {
    let mut w = window(&["a*", "x", "b"]);
    let list = vec![group(&w, "G", &["a", "b"])];
    assert!(!cluster(&mut w, &list));
    assert_eq!(group_ids(&w, &list)[0], None);
}

#[test]
fn stacking_two_ungrouped_pills_makes_a_group() {
    let mut w = window(&["a", "b", "c"]);
    let mut list = Vec::new();
    assert!(stack(&mut w, &mut list, 2, 0));
    assert_eq!(names(&w), ["a", "c", "b"]);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Group");
    assert_eq!(list[0].members, vec![id(&w, "a"), id(&w, "c")]);
    // Onto itself: nothing.
    assert!(!stack(&mut w, &mut list, 2, 2));
}

#[test]
fn stacking_onto_a_member_joins_its_group_after_it() {
    let mut w = window(&["a", "b", "c", "x"]);
    let mut list = vec![group(&w, "G", &["a", "b", "c"])];
    assert!(stack(&mut w, &mut list, 3, 0));
    assert_eq!(names(&w), ["a", "x", "b", "c"]);
    assert_eq!(group_of(&w, &list, "x").as_deref(), Some("G"));
}

#[test]
fn stacking_refuses_pinned_workspaces() {
    let mut w = window(&["p*", "a"]);
    let mut list = Vec::new();
    assert!(!stack(&mut w, &mut list, 1, 0));
    assert!(list.is_empty());
}

#[test]
fn dropping_on_a_header_joins_at_the_end() {
    let mut w = window(&["x", "a", "b", "c"]);
    let mut list = vec![group(&w, "G", &["a", "b"])];
    let gid = list[0].id.clone();
    assert!(move_into_group(&mut w, &mut list, 0, &gid));
    assert_eq!(names(&w), ["a", "b", "x", "c"]);
    assert_eq!(group_of(&w, &list, "x").as_deref(), Some("G"));
}

#[test]
fn a_group_moves_as_one() {
    let mut w = window(&["a", "b", "c", "d"]);
    w.active_workspace = Some(1);
    let list = vec![group(&w, "G", &["a", "b"])];
    let gid = list[0].id.clone();
    assert!(move_group(&mut w, &list, &gid, 4));
    assert_eq!(names(&w), ["c", "d", "a", "b"]);
    assert_eq!(w.active_workspace, Some(3));
    assert!(move_group(&mut w, &list, &gid, 1));
    assert_eq!(names(&w), ["c", "a", "b", "d"]);
    // Onto its own member: no move.
    assert!(!move_group(&mut w, &list, &gid, 2));
}

#[test]
fn ranges_cover_each_run() {
    let w = window(&["a", "b", "x", "c"]);
    let list = vec![group(&w, "G", &["a", "b"]), group(&w, "H", &["c"])];
    let ranges = group_ranges(&w, &list);
    assert_eq!(ranges.len(), 2);
    assert_eq!(ranges[0].1, 0..2);
    assert_eq!(ranges[1].1, 3..4);
}

#[test]
fn a_loose_workspace_lands_between_two_groups_and_stays_loose() {
    // a1 a2 b1 b2 x: drop x between the groups (index 2 is group A's end).
    let mut w = window(&["a1", "a2", "b1", "b2", "x"]);
    let mut list = vec![group(&w, "A", &["a1", "a2"]), group(&w, "B", &["b1", "b2"])];
    assert!(reorder(&mut w, &mut list, 4, 2));
    assert_eq!(names(&w), ["a1", "a2", "x", "b1", "b2"]);
    assert_eq!(group_of(&w, &list, "x"), None);
    assert!(!cluster(&mut w, &list), "the interleaved order is already valid");
}

#[test]
fn a_member_dragged_between_two_groups_leaves_its_own() {
    let mut w = window(&["a1", "a2", "b1", "b2", "c1", "c2"]);
    let mut list = vec![group(&w, "A", &["a1", "a2"]), group(&w, "B", &["b1", "b2"]), group(&w, "C", &["c1", "c2"])];
    // c2 between A and B.
    assert!(reorder(&mut w, &mut list, 5, 2));
    assert_eq!(names(&w), ["a1", "a2", "c2", "b1", "b2", "c1"]);
    assert_eq!(group_of(&w, &list, "c2"), None);
}

#[test]
fn a_group_moves_between_two_loose_workspaces() {
    let mut w = window(&["p*", "x", "y", "g1", "g2"]);
    w.active_workspace = Some(3);
    let list = vec![group(&w, "G", &["g1", "g2"])];
    assert!(move_group(&mut w, &list, &list[0].id, 2));
    assert_eq!(names(&w), ["p", "x", "g1", "g2", "y"]);
    assert_eq!(w.active_workspace, Some(2));
    assert!(!cluster(&mut w, &list));
}

#[test]
fn cluster_gathers_a_split_group_and_leaves_pinned_alone() {
    let mut w = window(&["g1", "x", "p*", "g2"]);
    w.active_workspace = Some(1);
    let list = vec![group(&w, "G", &["g1", "g2"])];
    assert!(cluster(&mut w, &list));
    assert_eq!(names(&w), ["g1", "g2", "x", "p"]);
    assert_eq!(w.active_workspace, Some(2), "the shown workspace stays shown");
    assert!(!cluster(&mut w, &list));
}

#[test]
fn apply_order_refuses_anything_but_a_permutation() {
    let mut w = window(&["a", "b", "c"]);
    assert!(!apply_order(&mut w, &[0, 1]));
    assert!(!apply_order(&mut w, &[0, 0, 1]));
    assert!(!apply_order(&mut w, &[0, 1, 2]));
    assert!(apply_order(&mut w, &[2, 0, 1]));
    assert_eq!(names(&w), ["c", "a", "b"]);
}

#[test]
fn dragging_out_of_a_dropdown_leaves_the_group_even_right_beside_it() {
    // The bar shows the group as one head: a drop beside it is outside it.
    let mut w = window(&["f", "a", "b", "c"]);
    let mut list = vec![group(&w, "G", &["a", "b", "c"])];
    assert!(move_out(&mut w, &mut list, 1, 4));
    assert_eq!(names(&w), ["f", "b", "c", "a"]);
    assert_eq!(group_of(&w, &list, "a"), None);
    assert!(move_out(&mut w, &mut list, 2, 3));
    assert_eq!(names(&w), ["f", "b", "c", "a"]);
    assert_eq!(group_of(&w, &list, "c"), None);
    // Down to one member, the group goes and the last one is loose.
    assert!(list.is_empty());
}

#[test]
fn dragging_out_between_fellow_members_stays_in_the_group() {
    let mut w = window(&["a", "b", "c", "d"]);
    let mut list = vec![group(&w, "G", &["a", "b", "c"])];
    assert!(move_out(&mut w, &mut list, 0, 2));
    assert_eq!(names(&w), ["b", "a", "c", "d"]);
    assert_eq!(group_of(&w, &list, "a").as_deref(), Some("G"));
}
