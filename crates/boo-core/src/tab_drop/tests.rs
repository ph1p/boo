use super::*;
use crate::workspace::SidebarWorkspaceState;
use crate::SplitDirection;

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect::new(x, y, width, height)
}

/// A pane at `frame` with a 26pt horizontal strip of `tabs` 100pt slots.
fn horizontal(pane: Id, frame: Rect, tabs: usize) -> PaneGeometry {
    let bar = rect(frame.x, frame.y, frame.width, 26.0);
    let body = rect(frame.x, frame.y + 26.0, frame.width, frame.height - 26.0);
    let slots = (0..tabs)
        .map(|index| TabSlot { index, rect: rect(frame.x + index as f64 * 100.0, frame.y, 100.0, 26.0) })
        .collect();
    PaneGeometry { pane, frame, bar, body, slots, tab_count: tabs, roots: tabs, vertical: false }
}

/// A pane at `frame` with a 160pt vertical column of 36pt rows.
fn vertical(pane: Id, frame: Rect, tabs: usize) -> PaneGeometry {
    let bar = rect(frame.x, frame.y, 160.0, frame.height);
    let body = rect(frame.x + 160.0, frame.y, frame.width - 160.0, frame.height);
    let slots = (0..tabs)
        .map(|index| TabSlot { index, rect: rect(frame.x, frame.y + index as f64 * 36.0, 160.0, 36.0) })
        .collect();
    PaneGeometry { pane, frame, bar, body, slots, tab_count: tabs, roots: tabs, vertical: true }
}

struct Layout {
    a: Id,
    b: Id,
    panes: Vec<PaneGeometry>,
}

/// Two side-by-side 500x400 panes: `a` with 3 tabs, `b` with 1.
fn two_panes() -> Layout {
    let (a, b) = (Id::new(), Id::new());
    let panes = vec![horizontal(a, rect(0.0, 0.0, 500.0, 400.0), 3), horizontal(b, rect(500.0, 0.0, 500.0, 400.0), 1)];
    Layout { a, b, panes }
}

fn drop_at(layout: &Layout, point: (f64, f64), source: Option<(Id, usize)>, swap: bool) -> Option<DropTarget> {
    let query =
        DropQuery { point, workspace: rect(0.0, 0.0, 1000.0, 400.0), panes: &layout.panes, source, swap, group: true };
    resolve_drop(&query)
}

fn zone(layout: &Layout, point: (f64, f64), source: Option<(Id, usize)>) -> Option<DropZone> {
    drop_at(layout, point, source, false).map(|target| target.zone)
}

#[test]
fn nothing_outside_every_pane() {
    let layout = two_panes();
    assert_eq!(drop_at(&layout, (1200.0, 50.0), None, false), None);
}

#[test]
fn strip_inserts_before_the_slot_past_the_pointer() {
    let layout = two_panes();
    let source = Some((layout.b, 0));
    assert_eq!(zone(&layout, (10.0, 10.0), source), Some(DropZone::Insert(0)));
    assert_eq!(zone(&layout, (60.0, 10.0), source), Some(DropZone::Insert(1)));
    assert_eq!(zone(&layout, (260.0, 10.0), source), Some(DropZone::Insert(3)));
    // Past the last slot appends.
    assert_eq!(zone(&layout, (450.0, 10.0), source), Some(DropZone::Insert(3)));
}

#[test]
fn middle_third_of_a_tab_in_the_same_pane_groups() {
    let layout = two_panes();
    // The last tab drags, so the tabs before it keep their places.
    let source = Some((layout.a, 2));
    assert_eq!(zone(&layout, (150.0, 10.0), source), Some(DropZone::Group(1)));
    // Outer thirds insert.
    assert_eq!(zone(&layout, (110.0, 10.0), source), Some(DropZone::Insert(1)));
    assert_eq!(zone(&layout, (190.0, 10.0), source), Some(DropZone::Insert(2)));
    // Not onto itself.
    assert_eq!(zone(&layout, (250.0, 10.0), source), Some(DropZone::Insert(3)));
}

#[test]
fn grouping_aims_at_the_tabs_as_shown_with_the_source_gap_closed() {
    let layout = two_panes();
    // Tab 0 drags: tab 1 shows at 0..100 and tab 2 at 100..200.
    let source = Some((layout.a, 0));
    assert_eq!(zone(&layout, (50.0, 10.0), source), Some(DropZone::Group(1)));
    assert_eq!(zone(&layout, (150.0, 10.0), source), Some(DropZone::Group(2)));
    assert_eq!(zone(&layout, (10.0, 10.0), source), Some(DropZone::Insert(0)));
    let pane = &layout.panes[0];
    assert_eq!(pane.closed_slot(Some(0), 2), Some(rect(100.0, 0.0, 100.0, 26.0)));
    assert_eq!(pane.closed_slot(Some(2), 1), Some(rect(100.0, 0.0, 100.0, 26.0)));
    assert_eq!(pane.closed_slot(None, 1), Some(rect(100.0, 0.0, 100.0, 26.0)));
}

#[test]
fn a_scrolled_strip_resolves_tabs_past_the_bars_end() {
    // Six 100pt tabs scrolled 250pt left in a 300pt bar: tab 3 shows at
    // 50..150 and tab 5 runs off the end.
    let (a, b) = (Id::new(), Id::new());
    let mut pane = horizontal(a, rect(0.0, 0.0, 300.0, 400.0), 6);
    for slot in &mut pane.slots {
        slot.rect.x -= 250.0;
    }
    let layout = Layout { a, b, panes: vec![pane, horizontal(b, rect(300.0, 0.0, 500.0, 400.0), 1)] };
    let source = Some((b, 0));
    assert_eq!(zone(&layout, (60.0, 10.0), source), Some(DropZone::Insert(3)));
    assert_eq!(zone(&layout, (120.0, 10.0), source), Some(DropZone::Insert(4)));
    // Tab 5 starts at 250, off the bar's view but still in the strip.
    assert_eq!(zone(&layout, (260.0, 10.0), source), Some(DropZone::Insert(5)));
}

#[test]
fn unarmed_grouping_reorders_across_the_whole_tab() {
    let layout = two_panes();
    let source = Some((layout.a, 2));
    let query = |point| DropQuery {
        point,
        workspace: rect(0.0, 0.0, 1000.0, 400.0),
        panes: &layout.panes,
        source,
        swap: false,
        group: false,
    };
    assert_eq!(resolve_drop(&query((140.0, 10.0))).map(|t| t.zone), Some(DropZone::Insert(1)));
    assert_eq!(resolve_drop(&query((160.0, 10.0))).map(|t| t.zone), Some(DropZone::Insert(2)));
}

#[test]
fn grouping_needs_the_same_pane() {
    let layout = two_panes();
    assert_eq!(zone(&layout, (140.0, 10.0), Some((layout.b, 0))), Some(DropZone::Insert(1)));
}

#[test]
fn vertical_strip_uses_the_y_axis() {
    let (a, b) = (Id::new(), Id::new());
    let layout = Layout {
        a,
        b,
        panes: vec![vertical(a, rect(0.0, 0.0, 500.0, 400.0), 3), vertical(b, rect(500.0, 0.0, 500.0, 400.0), 1)],
    };
    let source = Some((a, 0));
    assert_eq!(zone(&layout, (80.0, 5.0), source), Some(DropZone::Insert(0)));
    // Tab 0 drags, so tab 1 shows at 0..36 and tab 2 at 36..72.
    assert_eq!(zone(&layout, (80.0, 18.0), source), Some(DropZone::Group(1)));
    assert_eq!(zone(&layout, (80.0, 54.0), source), Some(DropZone::Group(2)));
    assert_eq!(zone(&layout, (80.0, 40.0), source), Some(DropZone::Insert(1)));
    assert_eq!(zone(&layout, (80.0, 300.0), source), Some(DropZone::Insert(3)));
    // The body starts right of the column.
    assert_eq!(zone(&layout, (330.0, 200.0), Some((b, 0))), Some(DropZone::Center));
}

#[test]
fn a_wrapped_strip_inserts_by_row_then_along_it() {
    // Tabs 0 and 1 on the first row, 2 and 3 on the second.
    let (a, b) = (Id::new(), Id::new());
    let mut pane = horizontal(a, rect(0.0, 0.0, 500.0, 400.0), 4);
    pane.bar = rect(0.0, 0.0, 500.0, 52.0);
    pane.body = rect(0.0, 52.0, 500.0, 348.0);
    for slot in &mut pane.slots {
        let (row, column) = (slot.index / 2, slot.index % 2);
        slot.rect = rect(column as f64 * 100.0, row as f64 * 26.0, 100.0, 26.0);
    }
    let layout = Layout { a, b, panes: vec![pane, horizontal(b, rect(500.0, 0.0, 500.0, 400.0), 1)] };
    // Past the first row's end: before the second row's first tab.
    assert_eq!(zone(&layout, (400.0, 10.0), None), Some(DropZone::Insert(2)));
    assert_eq!(zone(&layout, (20.0, 40.0), None), Some(DropZone::Insert(2)));
    assert_eq!(zone(&layout, (180.0, 40.0), None), Some(DropZone::Insert(4)));
    assert_eq!(zone(&layout, (20.0, 10.0), None), Some(DropZone::Insert(0)));
}

#[test]
fn body_edges_split_and_the_middle_appends() {
    let layout = two_panes();
    let source = Some((layout.a, 0));
    // Body of b: x 500..1000, y 26..400 (edge bands 100 wide, 112.2 high).
    assert_eq!(zone(&layout, (550.0, 200.0), source), Some(DropZone::Left));
    assert_eq!(zone(&layout, (950.0, 200.0), source), Some(DropZone::Right));
    assert_eq!(zone(&layout, (750.0, 60.0), source), Some(DropZone::Top));
    assert_eq!(zone(&layout, (750.0, 370.0), source), Some(DropZone::Bottom));
    assert_eq!(zone(&layout, (750.0, 210.0), source), Some(DropZone::Center));
}

#[test]
fn corners_split_along_the_closer_edge() {
    let layout = two_panes();
    let source = Some((layout.a, 0));
    // 30 from the left (0.3 of the band), 60 below the strip (0.53).
    assert_eq!(zone(&layout, (530.0, 86.0), source), Some(DropZone::Left));
    // 90 from the left (0.9), 20 below the strip (0.18).
    assert_eq!(zone(&layout, (590.0, 46.0), source), Some(DropZone::Top));
}

#[test]
fn outer_band_splits_the_whole_workspace() {
    let layout = two_panes();
    let source = Some((layout.a, 0));
    assert_eq!(zone(&layout, (995.0, 200.0), source), Some(DropZone::WorkspaceEdge(PaneDirection::Right)));
    assert_eq!(zone(&layout, (5.0, 200.0), source), Some(DropZone::WorkspaceEdge(PaneDirection::Left)));
    assert_eq!(zone(&layout, (750.0, 395.0), source), Some(DropZone::WorkspaceEdge(PaneDirection::Down)));
    // The top band sits below the strip.
    assert_eq!(zone(&layout, (750.0, 30.0), source), Some(DropZone::WorkspaceEdge(PaneDirection::Up)));
    // The inner edge between the panes is no workspace edge.
    assert_eq!(zone(&layout, (505.0, 200.0), source), Some(DropZone::Left));
}

#[test]
fn a_single_pane_has_no_workspace_band() {
    let a = Id::new();
    let layout = Layout { a, b: a, panes: vec![horizontal(a, rect(0.0, 0.0, 1000.0, 400.0), 2)] };
    assert_eq!(zone(&layout, (995.0, 200.0), Some((a, 0))), Some(DropZone::Right));
}

#[test]
fn only_tab_back_onto_its_pane_is_a_no_op() {
    let layout = two_panes();
    let source = Some((layout.b, 0));
    assert_eq!(zone(&layout, (750.0, 210.0), source), None);
    assert_eq!(zone(&layout, (550.0, 200.0), source), None);
    assert_eq!(zone(&layout, (550.0, 10.0), source), None);
    // Except the workspace edge, which re-lays the pane out.
    assert_eq!(zone(&layout, (995.0, 200.0), source), Some(DropZone::WorkspaceEdge(PaneDirection::Right)));
}

#[test]
fn swap_modifier_over_another_pane_middle_swaps() {
    let layout = two_panes();
    let target = drop_at(&layout, (750.0, 210.0), Some((layout.a, 0)), true);
    assert_eq!(target, Some(DropTarget { pane: layout.b, zone: DropZone::SwapPanes }));
    // Never with the source pane itself, whose middle is no target at all.
    assert_eq!(drop_at(&layout, (250.0, 210.0), Some((layout.a, 0)), true), None);
}

#[test]
fn split_placement_matches_the_zone() {
    assert_eq!(DropZone::Left.split_placement(), Some((PaneDirection::Left, false)));
    assert_eq!(DropZone::Top.split_placement(), Some((PaneDirection::Up, false)));
    assert_eq!(DropZone::Bottom.split_placement(), Some((PaneDirection::Down, false)));
    assert_eq!(DropZone::WorkspaceEdge(PaneDirection::Right).split_placement(), Some((PaneDirection::Right, true)));
    assert_eq!(DropZone::Center.split_placement(), None);
    assert_eq!(DropZone::Insert(2).split_placement(), None);
}

#[test]
fn reorder_index_accounts_for_the_leaving_source() {
    assert_eq!(reorder_index(0, 3), 2);
    assert_eq!(reorder_index(2, 0), 0);
    assert_eq!(reorder_index(1, 1), 1);
}

fn workspace_with(tabs: &[&str]) -> (Workspace, Id) {
    let mut ws = Workspace::new("/tmp", SidebarWorkspaceState::default());
    let pane = ws.active_pane_id();
    let target = ws.pane_mut(pane).unwrap();
    target.remove_tab(0);
    for dir in tabs {
        target.add_tab(&format!("/tmp/{dir}"), None);
    }
    (ws, pane)
}

fn titles(ws: &Workspace, pane: Id) -> Vec<String> {
    ws.pane(pane).unwrap().tabs().iter().map(|tab| tab.title().to_string()).collect()
}

fn tab_id(ws: &Workspace, pane: Id, index: usize) -> Id {
    ws.pane(pane).unwrap().tabs()[index].id
}

#[test]
fn move_within_a_pane_reorders() {
    let (mut ws, pane) = workspace_with(&["a", "b", "c"]);
    let a = tab_id(&ws, pane, 0);
    assert!(ws.move_tab_to_pane(a, pane, Some(3)));
    assert_eq!(titles(&ws, pane), ["b", "c", "a"]);
    assert_eq!(ws.pane(pane).unwrap().active_tab().map(|tab| tab.id), Some(a));
    let c = tab_id(&ws, pane, 1);
    assert!(ws.move_tab_to_pane(c, pane, Some(0)));
    assert_eq!(titles(&ws, pane), ["c", "b", "a"]);
    // None appends.
    assert!(ws.move_tab_to_pane(c, pane, None));
    assert_eq!(titles(&ws, pane), ["b", "a", "c"]);
}

#[test]
fn move_between_panes_inserts_and_focuses() {
    let (mut ws, left) = workspace_with(&["a", "b"]);
    let right = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    let b = tab_id(&ws, left, 1);
    assert!(ws.move_tab_to_pane(b, right, Some(0)));
    assert_eq!(titles(&ws, left), ["a"]);
    assert_eq!(titles(&ws, right), ["b", ""]);
    assert_eq!(ws.pane(right).unwrap().active_tab().map(|tab| tab.id), Some(b));
    assert_eq!(ws.active_pane_id(), right);
    // The index clamps to the end.
    let a = tab_id(&ws, left, 0);
    assert!(ws.move_tab_to_pane(a, right, Some(99)));
    assert_eq!(titles(&ws, right), ["b", "", "a"]);
}

#[test]
fn moving_the_last_tab_closes_its_pane() {
    let (mut ws, left) = workspace_with(&["a"]);
    let right = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    let a = tab_id(&ws, left, 0);
    assert!(ws.move_tab_to_pane(a, right, None));
    assert!(ws.pane(left).is_none());
    assert_eq!(ws.split_tree().leaf_ids(), [right]);
    assert_eq!(ws.active_pane_id(), right);
}

#[test]
fn move_of_an_unknown_tab_or_pane_does_nothing() {
    let (mut ws, pane) = workspace_with(&["a"]);
    assert!(!ws.move_tab_to_pane(Id::new(), pane, None));
    let a = tab_id(&ws, pane, 0);
    assert!(!ws.move_tab_to_pane(a, Id::new(), None));
    assert_eq!(titles(&ws, pane), ["a"]);
}

#[test]
fn a_tab_moved_to_another_pane_leaves_its_group() {
    let (mut ws, left) = workspace_with(&["a", "b", "c"]);
    let right = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    let gid = ws.pane_mut(left).unwrap().create_group(&[0, 1]).unwrap();
    let a = tab_id(&ws, left, 0);
    ws.move_tab_to_pane(a, right, None);
    let moved = ws.pane(right).unwrap().tabs().last().unwrap();
    assert_eq!(moved.group_id, None);
    assert_eq!(ws.pane(left).unwrap().tabs()[0].group_id, Some(gid));
}

#[test]
fn split_with_tab_moves_it_into_a_new_pane() {
    let (mut ws, pane) = workspace_with(&["a", "b"]);
    let b = tab_id(&ws, pane, 1);
    let new = ws.split_with_tab(b, pane, PaneDirection::Left, false).unwrap();
    assert_eq!(titles(&ws, pane), ["a"]);
    assert_eq!(titles(&ws, new), ["b"]);
    assert_eq!(ws.pane(new).unwrap().active_tab().map(|tab| tab.id), Some(b));
    assert_eq!(ws.active_pane_id(), new);
    // Left: the new pane comes first.
    assert_eq!(ws.split_tree().leaf_ids(), [new, pane]);
}

#[test]
fn split_with_the_only_tab_of_its_own_pane_is_refused() {
    let (mut ws, pane) = workspace_with(&["a"]);
    let a = tab_id(&ws, pane, 0);
    assert_eq!(ws.split_with_tab(a, pane, PaneDirection::Right, false), None);
    assert_eq!(ws.panes().len(), 1);
}

#[test]
fn split_onto_another_pane_closes_the_emptied_source() {
    let (mut ws, left) = workspace_with(&["a"]);
    let right = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    let a = tab_id(&ws, left, 0);
    let new = ws.split_with_tab(a, right, PaneDirection::Down, false).unwrap();
    assert!(ws.pane(left).is_none());
    assert_eq!(ws.split_tree().leaf_ids(), [right, new]);
    assert_eq!(titles(&ws, new), ["a"]);
}

#[test]
fn workspace_edge_split_spans_the_side() {
    let (mut ws, left) = workspace_with(&["a", "b"]);
    let right = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    let b = tab_id(&ws, left, 1);
    let new = ws.split_with_tab(b, right, PaneDirection::Down, true).unwrap();
    match ws.split_tree() {
        crate::SplitTree::Split { direction, second, .. } => {
            assert_eq!(*direction, SplitDirection::Vertical);
            assert_eq!(**second, crate::SplitTree::Leaf(new));
        }
        other => panic!("expected a split, got {other:?}"),
    }
}

#[test]
fn swap_panes_trades_places() {
    let (mut ws, left) = workspace_with(&["a"]);
    let right = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    assert!(ws.swap_panes(left, right));
    assert_eq!(ws.split_tree().leaf_ids(), [right, left]);
    assert!(!ws.swap_panes(left, left));
    assert!(!ws.swap_panes(left, Id::new()));
}

#[test]
fn a_floating_pane_swaps_with_nothing() {
    let (mut ws, left) = workspace_with(&["a"]);
    let right = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    let third = ws.split_pane(right, SplitDirection::Horizontal, Some("/tmp/t"), false).unwrap();
    assert!(ws.float_pane(third));
    let before = ws.split_tree().clone();
    assert!(!ws.swap_panes(left, third));
    assert!(!ws.swap_panes(third, right));
    assert_eq!(*ws.split_tree(), before);
}

#[test]
fn the_middle_of_its_own_pane_is_no_target() {
    let layout = two_panes();
    assert_eq!(zone(&layout, (250.0, 210.0), Some((layout.a, 1))), None);
    // Its edges still split it, and other panes' middles still take it.
    assert_eq!(zone(&layout, (60.0, 210.0), Some((layout.a, 1))), Some(DropZone::Left));
    assert_eq!(zone(&layout, (750.0, 210.0), Some((layout.a, 1))), Some(DropZone::Center));
}

#[test]
fn a_lone_crew_back_onto_its_pane_is_a_no_op() {
    // Pane b holds one tab and its two helpers: three tabs, one crew.
    let mut layout = two_panes();
    layout.panes[1].tab_count = 3;
    let source = Some((layout.b, 0));
    assert_eq!(zone(&layout, (550.0, 200.0), source), None);
    assert_eq!(zone(&layout, (550.0, 10.0), source), None);
    assert_eq!(zone(&layout, (995.0, 200.0), source), Some(DropZone::WorkspaceEdge(PaneDirection::Right)));
    // A second crew there makes a split meaningful again.
    layout.panes[1].roots = 2;
    assert_eq!(zone(&layout, (550.0, 200.0), source), Some(DropZone::Left));
}

#[test]
fn the_only_tab_of_the_only_pane_dropped_on_itself_is_a_no_op() {
    let a = Id::new();
    let layout = Layout { a, b: a, panes: vec![horizontal(a, rect(0.0, 0.0, 1000.0, 400.0), 1)] };
    let source = Some((a, 0));
    // Strip, body middle, body edges and the outer band: nothing lands.
    for point in [(10.0, 10.0), (500.0, 200.0), (5.0, 200.0), (995.0, 200.0), (500.0, 395.0)] {
        assert_eq!(zone(&layout, point, source), None, "at {point:?}");
    }
    let (mut ws, pane) = workspace_with(&["a"]);
    let tab = tab_id(&ws, pane, 0);
    assert!(ws.move_tab_to_pane(tab, pane, None));
    assert_eq!(ws.split_with_tab(tab, pane, PaneDirection::Right, false), None);
    assert_eq!(ws.split_with_tab(tab, pane, PaneDirection::Right, true), None);
    assert_eq!(ws.split_tree().leaf_ids(), [pane]);
    assert_eq!((ws.active_pane_id(), tab_id(&ws, pane, 0)), (pane, tab));
}

#[test]
fn the_last_tab_of_a_pane_spans_the_workspace_edge() {
    let (mut ws, left) = workspace_with(&["a"]);
    let right = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    let a = tab_id(&ws, left, 0);
    let new = ws.split_with_tab(a, left, PaneDirection::Down, true).unwrap();
    assert!(ws.pane(left).is_none());
    assert_eq!(ws.split_tree().leaf_ids(), [right, new]);
    assert_eq!(tab_id(&ws, new, 0), a);
    assert_eq!(ws.active_pane_id(), new);
}

#[test]
fn moving_the_last_tab_into_another_pane_focuses_it_there() {
    let (mut ws, left) = workspace_with(&["a"]);
    let middle = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/m"), false).unwrap();
    let right = ws.split_pane(middle, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    ws.set_active_pane_id(left);
    let a = tab_id(&ws, left, 0);
    assert!(ws.move_tab_to_pane(a, right, Some(0)));
    assert_eq!(ws.split_tree().leaf_ids(), [middle, right]);
    assert_eq!(ws.active_pane_id(), right);
    assert_eq!(ws.pane(right).unwrap().active_tab().map(|tab| tab.id), Some(a));
}

#[test]
fn departure_names_what_the_source_loses() {
    let (mut ws, left) = workspace_with(&["a", "b"]);
    let a = tab_id(&ws, left, 0);
    assert_eq!(ws.departure(a), Some(Departure::PaneStays));
    assert_eq!(ws.departure(Id::new()), None);
    let right = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    let r = tab_id(&ws, right, 0);
    assert_eq!(ws.departure(r), Some(Departure::PaneCloses));
    let (single, pane) = workspace_with(&["only"]);
    assert_eq!(single.departure(tab_id(&single, pane, 0)), Some(Departure::WorkspaceCloses));
}

#[test]
fn departure_counts_a_tab_with_its_helpers() {
    let (mut ws, left) = workspace_with(&["a"]);
    let a = tab_id(&ws, left, 0);
    ws.pane_mut(left).unwrap().add_helper("/tmp/h", a).unwrap();
    assert_eq!(ws.departure(a), Some(Departure::WorkspaceCloses));
    ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    assert_eq!(ws.departure(a), Some(Departure::PaneCloses));
}

#[test]
fn a_crew_that_fills_its_pane_cannot_split_it() {
    let (mut ws, pane) = workspace_with(&["a"]);
    let a = tab_id(&ws, pane, 0);
    ws.pane_mut(pane).unwrap().add_helper("/tmp/h", a).unwrap();
    assert_eq!(ws.split_with_tab(a, pane, PaneDirection::Right, false), None);
    assert_eq!(ws.pane(pane).unwrap().tabs().len(), 2);
}

#[test]
fn a_crew_moves_to_another_pane_together() {
    let (mut ws, left) = workspace_with(&["a", "b"]);
    let right = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    let a = tab_id(&ws, left, 0);
    let h = ws.pane_mut(left).unwrap().add_helper("/tmp/h", a).unwrap();
    assert!(ws.move_tab_to_pane(a, right, None));
    let to = ws.pane(right).unwrap();
    assert_eq!(to.tabs().iter().map(|tab| tab.id).collect::<Vec<_>>()[1..], [a, h]);
    assert_eq!(to.helpers_of(1), [2]);
    assert_eq!(ws.pane(left).unwrap().tabs().len(), 1);
}

#[test]
fn a_crew_alone_in_its_group_keeps_it_when_reordered() {
    let (mut ws, pane) = workspace_with(&["a", "b", "c"]);
    let a = tab_id(&ws, pane, 0);
    let group = ws.pane_mut(pane).unwrap().create_group(&[0]).unwrap();
    let h = ws.pane_mut(pane).unwrap().add_helper("/tmp/h", a).unwrap();
    assert!(ws.move_tab_to_pane(a, pane, Some(4)));
    let tabs = ws.pane(pane).unwrap().tabs();
    assert_eq!(tabs.iter().map(|tab| tab.id).collect::<Vec<_>>()[2..], [a, h]);
    assert_eq!(tabs[2].group_id, Some(group));
    assert_eq!(tabs[3].group_id, Some(group));
}

#[test]
fn a_window_keeps_its_only_workspace() {
    assert!(Departure::PaneStays.allowed(1));
    assert!(Departure::PaneCloses.allowed(1));
    assert!(!Departure::WorkspaceCloses.allowed(1));
    assert!(Departure::WorkspaceCloses.allowed(2));
}

#[test]
fn take_crew_closes_the_emptied_pane_and_keeps_the_tab_id() {
    let (mut ws, left) = workspace_with(&["a"]);
    let right = ws.split_pane(left, SplitDirection::Horizontal, Some("/tmp/r"), false).unwrap();
    ws.set_active_pane_id(left);
    let a = tab_id(&ws, left, 0);
    assert_eq!(ws.take_crew(a).map(|crew| crew[0].id), Some(a));
    assert!(ws.pane(left).is_none());
    assert_eq!(ws.split_tree().leaf_ids(), [right]);
    assert_eq!(ws.active_pane_id(), right);
    assert!(ws.take_crew(a).is_none());
}

#[test]
fn take_crew_of_the_last_tab_leaves_an_empty_workspace() {
    let (mut ws, pane) = workspace_with(&["a"]);
    let a = tab_id(&ws, pane, 0);
    assert!(ws.take_crew(a).is_some());
    assert_eq!(ws.total_tab_count(), 0);
    assert_eq!(ws.split_tree().leaf_ids(), [pane]);
}
