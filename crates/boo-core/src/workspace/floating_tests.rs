use super::*;
use crate::Size;

fn workspace() -> Workspace {
    Workspace::new("/tmp", SidebarWorkspaceState::default())
}

/// Three panes: `a | (b / c)`.
fn three() -> (Workspace, Id, Id, Id) {
    let mut ws = workspace();
    let a = ws.active_pane_id();
    let b = ws.split_pane(a, SplitDirection::Horizontal, None, false).unwrap();
    let c = ws.split_pane(b, SplitDirection::Vertical, None, false).unwrap();
    (ws, a, b, c)
}

#[test]
fn minimise_and_restore_round_trip_the_tree() {
    let (mut ws, a, b, c) = three();
    let before = ws.split_tree().clone();
    ws.set_active_pane_id(b);
    assert!(ws.minimise_pane(b));
    assert!(!ws.split_tree().contains(b));
    assert!(ws.is_minimised(b));
    assert!(ws.pane(b).is_some(), "its terminals keep running");
    assert_eq!(ws.split_tree().leaf_ids(), vec![a, c]);
    assert!(ws.restore_minimised(b));
    assert_eq!(*ws.split_tree(), before);
    assert_eq!(ws.active_pane_id(), b);
    assert!(ws.minimised_panes().is_empty());
}

#[test]
fn the_last_tiled_pane_is_never_minimised_or_floated() {
    let mut ws = workspace();
    let only = ws.active_pane_id();
    assert!(!ws.minimise_pane(only));
    assert!(!ws.float_pane(only));
    let other = ws.split_pane(only, SplitDirection::Horizontal, None, false).unwrap();
    assert!(ws.minimise_pane(other));
    assert!(!ws.minimise_pane(only), "one left");
    assert!(!ws.float_pane(only));
    assert!(!ws.minimise_pane(Id::new()), "unknown pane");
}

#[test]
fn minimising_the_focused_pane_moves_focus() {
    let (mut ws, a, b, c) = three();
    ws.set_active_pane_id(a);
    ws.set_active_pane_id(b);
    ws.set_active_pane_id(c);
    ws.minimise_pane(c);
    assert_eq!(ws.active_pane_id(), b, "most recently focused");
    ws.minimise_pane(b);
    assert_eq!(ws.active_pane_id(), a);
}

#[test]
fn restoring_everything_rebuilds_the_layout() {
    let (mut ws, a, b, c) = three();
    ws.minimise_pane(b);
    ws.minimise_pane(c);
    assert_eq!(*ws.split_tree(), SplitTree::Leaf(a));
    assert_eq!(ws.restore_all_minimised(), 2);
    let mut leaves = ws.split_tree().leaf_ids();
    leaves.sort();
    let mut all = vec![a, b, c];
    all.sort();
    assert_eq!(leaves, all);
}

#[test]
fn float_and_dock_round_trip_the_tree() {
    let (mut ws, _a, b, _c) = three();
    let before = ws.split_tree().clone();
    ws.set_active_pane_id(b);
    assert!(ws.float_pane(b));
    assert!(ws.is_floating(b));
    assert!(!ws.split_tree().contains(b));
    assert_eq!(ws.active_pane_id(), b, "the floating pane keeps focus");
    assert_eq!(ws.floating_panes()[0].rect, FloatRect::centred());
    assert!(ws.dock_pane(b));
    assert_eq!(*ws.split_tree(), before);
    assert!(ws.floating_panes().is_empty());
}

#[test]
fn floating_panes_stack_and_clamp() {
    let (mut ws, a, b, c) = three();
    ws.float_pane(b);
    ws.float_pane(c);
    assert_ne!(ws.floating_panes()[0].rect, ws.floating_panes()[1].rect, "cascaded");
    ws.raise_floating(b);
    assert_eq!(ws.floating_panes().last().unwrap().id, b);
    ws.set_floating_rect(b, FloatRect { x: 0.9, y: -1.0, width: 0.5, height: 0.01 });
    let rect = ws.floating_panes().last().unwrap().rect;
    assert_eq!(rect, FloatRect { x: 0.5, y: 0.0, width: 0.5, height: FloatRect::MIN_SIDE });
    ws.set_floating_rect(b, FloatRect { x: f64::NAN, y: 0.0, width: 0.5, height: 0.5 });
    assert_eq!(ws.floating_panes().last().unwrap().rect, FloatRect::centred());
    assert_eq!(ws.split_tree().leaf_ids(), vec![a]);
}

#[test]
fn docking_without_a_slot_goes_beside_the_focused_pane() {
    let (mut ws, a, b, c) = three();
    ws.float_pane(c);
    // The old neighbour is gone: the slot falls back to the focused pane.
    ws.close_pane(b, true);
    ws.set_active_pane_id(a);
    assert!(ws.dock_pane(c));
    assert_eq!(ws.split_tree().leaf_ids().len(), 2);
    assert!(ws.split_tree().contains(c));
    assert_eq!(ws.active_pane_id(), c);
}

#[test]
fn closing_an_out_of_layout_pane_removes_it() {
    let (mut ws, a, b, c) = three();
    ws.float_pane(b);
    ws.minimise_pane(c);
    assert!(ws.close_pane(b, true).is_some());
    assert!(ws.close_pane(c, true).is_some());
    assert!(ws.floating_panes().is_empty() && ws.minimised_panes().is_empty());
    assert!(ws.pane(b).is_none() && ws.pane(c).is_none());
    assert_eq!(ws.active_pane_id(), a);
}

#[test]
fn normalizing_keeps_out_of_layout_panes() {
    let (mut ws, _a, b, c) = three();
    ws.float_pane(b);
    ws.minimise_pane(c);
    ws.normalize_pane_state();
    assert!(ws.pane(b).is_some() && ws.pane(c).is_some());
    assert!(ws.is_floating(b) && ws.is_minimised(c));
}

#[test]
fn remapping_follows_out_of_layout_panes() {
    let (mut ws, _a, b, c) = three();
    ws.float_pane(b);
    ws.minimise_pane(c);
    let (nb, nc) = (Id::new(), Id::new());
    ws.remap_pane_ids(&HashMap::from([(b, nb), (c, nc)]));
    assert!(ws.is_floating(nb) && ws.is_minimised(nc));
    assert!(ws.pane(nb).is_some() && ws.pane(nc).is_some());
}

#[test]
fn tmux_layouts_refuse() {
    let (mut ws, _a, b, _c) = three();
    ws.tmux_window_id = Some("@1".into());
    assert!(!ws.minimise_pane(b));
    assert!(!ws.float_pane(b));
}

fn area() -> Size {
    Size::new(1000.0, 1000.0)
}

#[test]
fn directional_focus_matches_the_tree_for_tiled_panes() {
    let (ws, a, b, c) = three();
    assert_eq!(
        ws.neighbor_in(a, PaneDirection::Right, area()),
        ws.split_tree().neighbor_in(a, PaneDirection::Right, area())
    );
    assert_eq!(ws.neighbor_in(b, PaneDirection::Down, area()), Some(c));
    assert_eq!(ws.neighbor_in(c, PaneDirection::Left, area()), Some(a));
    assert_eq!(ws.neighbor_in(a, PaneDirection::Left, area()), None);
}

#[test]
fn directional_focus_returns_to_the_pane_it_came_from() {
    let (mut ws, a, b, c) = three();
    // b and c both border a evenly: the last focused one wins.
    ws.set_active_pane_id(c);
    ws.set_active_pane_id(a);
    assert_eq!(ws.neighbor_in(a, PaneDirection::Right, area()), Some(c));
    ws.set_active_pane_id(b);
    ws.set_active_pane_id(a);
    assert_eq!(ws.neighbor_in(a, PaneDirection::Right, area()), Some(b));
}

#[test]
fn directional_focus_reaches_floating_panes() {
    let (mut ws, a, b, c) = three();
    assert!(ws.float_pane(c));
    ws.set_floating_rect(c, FloatRect { x: 0.6, y: 0.2, width: 0.3, height: 0.2 });
    // An adjacent tile beats a floating pane further away.
    assert_eq!(ws.neighbor_in(a, PaneDirection::Right, area()), Some(b));
    // The floating pane sits over the right tile, above its centre.
    assert_eq!(ws.neighbor_in(b, PaneDirection::Up, area()), Some(c));
    assert_eq!(ws.neighbor_in(c, PaneDirection::Down, area()), Some(b));
    assert_eq!(ws.neighbor_in(c, PaneDirection::Left, area()), Some(a));
}

#[test]
fn directional_focus_skips_minimised_panes_and_floats_while_zoomed() {
    let (mut ws, a, b, c) = three();
    assert!(ws.float_pane(c));
    ws.set_floating_rect(c, FloatRect { x: 0.6, y: 0.6, width: 0.3, height: 0.3 });
    assert_eq!(ws.neighbor_in(b, PaneDirection::Down, area()), Some(c));
    ws.set_zoomed_pane_id(Some(a));
    // The hidden tiles keep their places; the floating pane is out of reach.
    assert_eq!(ws.neighbor_in(a, PaneDirection::Right, area()), Some(b));
    assert_eq!(ws.neighbor_in(b, PaneDirection::Down, area()), None);
    let (mut ws, _, b, c) = three();
    assert!(ws.minimise_pane(c));
    assert_eq!(ws.neighbor_in(b, PaneDirection::Down, area()), None);
}
