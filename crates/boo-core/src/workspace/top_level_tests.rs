use super::*;

/// Slots from a compact spec: `p` pinned, `.` loose, a letter a group id.
fn slots(spec: &str) -> Vec<Slot<'static>> {
    const GROUPS: [&str; 3] = ["a", "b", "c"];
    spec.chars()
        .map(|c| match c {
            'p' => Slot::pinned(),
            '.' => Slot::loose(),
            'a' => Slot::member(GROUPS[0]),
            'b' => Slot::member(GROUPS[1]),
            'c' => Slot::member(GROUPS[2]),
            other => panic!("unknown slot {other}"),
        })
        .collect()
}

fn group(id: &str, members: Range<usize>) -> TopItem {
    TopItem::Group { id: id.to_string(), members }
}

#[test]
fn loose_workspaces_and_groups_interleave_in_one_list() {
    let s = slots("p.aab.");
    assert_eq!(
        items(&s),
        [TopItem::Workspace(0), TopItem::Workspace(1), group("a", 2..4), group("b", 4..5), TopItem::Workspace(5)]
    );
    assert!(is_normalized(&s));
}

#[test]
fn a_pinned_workspace_is_never_part_of_a_group() {
    let s = vec![Slot { pinned: true, group: Some("a") }, Slot::member("a")];
    assert_eq!(items(&s), [TopItem::Workspace(0), group("a", 1..2)]);
}

#[test]
fn a_split_group_yields_one_entry_per_run() {
    assert_eq!(items(&slots("a.a")), [group("a", 0..1), TopItem::Workspace(1), group("a", 2..3)]);
    assert!(!is_normalized(&slots("a.a")));
}

#[test]
fn migration_gathers_each_group_at_its_first_member() {
    // An old session: a group split by a loose workspace and another group.
    assert_eq!(normalized(&slots("a.ba")), [0, 3, 1, 2]);
    assert_eq!(normalized(&slots(".ab.ba")), [0, 1, 5, 2, 4, 3]);
}

#[test]
fn migration_leaves_pinned_workspaces_in_place() {
    assert_eq!(normalized(&slots(".p.ap")), [0, 1, 2, 3, 4]);
    assert_eq!(normalized(&slots("ap.a")), [0, 3, 1, 2]);
}

#[test]
fn migration_keeps_a_valid_order() {
    for spec in ["", "...", "pp.aa.bb", "ab", "p.aabbc."] {
        let s = slots(spec);
        assert_eq!(normalized(&s), (0..s.len()).collect::<Vec<_>>(), "{spec}");
    }
}

#[test]
fn a_workspace_moves_between_two_groups() {
    // . aa bb  ->  aa . bb
    assert_eq!(move_item(&slots(".aabb"), 0, 2), Some(vec![1, 2, 0, 3, 4]));
}

#[test]
fn a_group_moves_between_two_workspaces_and_to_the_end() {
    // aa . .  ->  . aa .
    assert_eq!(move_item(&slots("aa.."), 0, 2), Some(vec![2, 0, 1, 3]));
    // aa bb .  ->  bb . aa
    assert_eq!(move_item(&slots("aabb."), 0, 3), Some(vec![2, 3, 4, 0, 1]));
}

#[test]
fn moves_skip_the_pinned_lead_and_no_ops() {
    let s = slots("p.aa");
    // Before the pinned workspace means right after it: no change here.
    assert_eq!(move_item(&s, 1, 0), None);
    assert_eq!(move_item(&s, 2, 0), Some(vec![0, 2, 3, 1]));
    // Pinned entries never move; own spot and the next are no moves.
    assert_eq!(move_item(&s, 0, 3), None);
    assert_eq!(move_item(&s, 2, 2), None);
    assert_eq!(move_item(&s, 2, 3), None);
    assert_eq!(move_item(&s, 9, 0), None);
    assert_eq!(move_item(&s, 1, 9), None);
}
