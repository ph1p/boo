use super::*;

fn item(width: f32, group: Option<usize>) -> Item {
    Item { width, group, active: false, activity: false, pinned: false }
}

fn group(chip_width: f32, collapsed: bool) -> Group {
    Group { collapsed, chip_width }
}

#[test]
fn widths_follow_swift() {
    assert_eq!(pill_width(10.0, false), MIN_PILL);
    // Lead-in 12, then the close slot: 18 plus 6 on each side.
    assert_eq!(pill_width(40.0, false), 40.0 + 12.0 + 30.0);
    assert_eq!(pill_width(40.0, true), 77.0);
    // Pad 12, chevron 8, gap 6, name, pad 12.
    assert_eq!(chip_width(30.0, None), 68.0);
    // Collapsed: + gap + badge (text + 12) + inset 6 - pad 12.
    assert_eq!(chip_width(30.0, Some(7.0)), 68.0 + 6.0 + 19.0 + 6.0 - 12.0);
    assert_eq!(chip_width(400.0, None), CHIP_MAX);
}

#[test]
fn ungrouped_pills_sit_a_gap_apart() {
    let layout = StripLayout::new(&[item(60.0, None), item(80.0, None)], &[]);
    assert_eq!(layout.pill_x, vec![0.0, 68.0]);
    assert_eq!(layout.width, 148.0);
    assert!(layout.trays.is_empty());
}

#[test]
fn a_tray_wraps_header_and_members() {
    let items = [item(60.0, None), item(70.0, Some(0)), item(50.0, Some(0)), item(40.0, None)];
    let layout = StripLayout::new(&items, &[group(64.0, false)]);
    let tray = &layout.trays[0];
    assert_eq!(tray.min_x, 68.0);
    assert_eq!(tray.chip_x, 70.0);
    assert_eq!(layout.pill_x[1], 70.0 + 64.0 + 2.0);
    assert_eq!(layout.pill_x[2], 136.0 + 72.0);
    assert_eq!(tray.max_x, 208.0 + 52.0);
    assert_eq!(layout.pill_x[3], 260.0 + 8.0);
    assert_eq!(tray.members, 1..3);
    assert!(layout.grouped[1] && !layout.grouped[3]);
}

#[test]
fn a_collapsed_group_keeps_its_active_member() {
    let mut items = [item(70.0, Some(0)), item(50.0, Some(0)), item(40.0, Some(0))];
    items[1].active = true;
    items[2].activity = true;
    let layout = StripLayout::new(&items, &[group(80.0, true)]);
    assert_eq!(layout.hidden, vec![true, false, true]);
    let tray = &layout.trays[0];
    assert_eq!(tray.hidden, 2);
    assert!(tray.hidden_activity);
    assert_eq!(layout.pill_x[1], 2.0 + 80.0 + 2.0);
    assert_eq!(tray.max_x, 84.0 + 52.0);
    assert_eq!(layout.width, 136.0);
}

#[test]
fn pinned_workspaces_never_join_a_tray() {
    let mut items = [item(60.0, Some(0)), item(60.0, Some(0))];
    items[0].pinned = true;
    let layout = StripLayout::new(&items, &[group(64.0, false)]);
    assert_eq!(layout.trays[0].members, 1..2);
    assert!(!layout.grouped[0]);
}

#[test]
fn hit_testing_gives_each_pill_its_gap() {
    let layout = StripLayout::new(&[item(60.0, None), item(80.0, None)], &[]);
    assert_eq!(layout.workspace_at(0.0), Some(0));
    assert_eq!(layout.workspace_at(65.0), Some(0));
    assert_eq!(layout.workspace_at(68.0), Some(1));
    assert_eq!(layout.workspace_at(200.0), None);
}

#[test]
fn insertion_index_and_indicator() {
    let items = [item(60.0, None), item(70.0, Some(0)), item(50.0, Some(0))];
    let layout = StripLayout::new(&items, &[group(64.0, false)]);
    assert_eq!(layout.insertion_index(10.0), 0);
    assert_eq!(layout.insertion_index(40.0), 1);
    assert_eq!(layout.insertion_index(1000.0), 3);
    // Before a tray's first member: before the tray.
    assert_eq!(layout.indicator_x(1), 68.0 - 4.0);
    // Between members: in the pad.
    assert_eq!(layout.indicator_x(2), layout.pill_x[2] - 1.0);
    assert_eq!(layout.indicator_x(3), layout.width + 4.0);
}

#[test]
fn drops_resolve_header_then_stack_then_reorder() {
    let items = [item(60.0, None), item(80.0, None), item(70.0, Some(0)), item(50.0, Some(0))];
    let layout = StripLayout::new(&items, &[group(64.0, false)]);
    let chip = layout.trays[0].chip_x + 10.0;
    assert_eq!(layout.drop_at(chip, 0, &items), Some(Drop::JoinGroup(0)));
    // A member onto its own header: not a join.
    assert_ne!(layout.drop_at(chip, 3, &items), Some(Drop::JoinGroup(0)));
    let middle = layout.pill_x[1] + 40.0;
    assert_eq!(layout.drop_at(middle, 0, &items), Some(Drop::Stack(1)));
    // Same group: no stack, a reorder.
    let sibling = layout.pill_x[2] + 35.0;
    assert_eq!(layout.drop_at(sibling, 3, &items), None);
    // Edge of a pill: reorder.
    assert_eq!(layout.drop_at(layout.pill_x[1] + 75.0, 0, &items), Some(Drop::Reorder(2)));
    // Its own spot: nothing.
    assert_eq!(layout.drop_at(5.0, 0, &items), None);
}

#[test]
fn reorders_never_cross_pinned_workspaces() {
    let mut items = [item(60.0, None), item(60.0, None), item(60.0, None)];
    items[0].pinned = true;
    assert_eq!(valid_drop_index(0, 2, &items), None);
    assert_eq!(valid_drop_index(1, 2, &items), Some(1));
    assert_eq!(valid_drop_index(2, 0, &items), None);
}

#[test]
fn a_group_drops_on_group_boundaries() {
    let items = [item(60.0, Some(0)), item(60.0, Some(0)), item(60.0, None), item(60.0, None)];
    let layout = StripLayout::new(&items, &[group(64.0, false)]);
    assert_eq!(layout.group_drop_at(layout.width + 10.0, 0, &items), Some(4));
    assert_eq!(layout.group_drop_at(layout.pill_x[1], 0, &items), None);
}

fn five_pills() -> StripLayout {
    let items: Vec<Item> = (0..5).map(|_| item(100.0, None)).collect();
    StripLayout::new(&items, &[])
}

#[test]
fn a_strip_scrolls_only_as_far_as_it_overflows() {
    let layout = five_pills();
    assert_eq!(layout.width, 532.0);
    assert_eq!(layout.max_scroll(300.0), 232.0);
    assert_eq!(layout.max_scroll(600.0), 0.0);
    assert_eq!(layout.clamp_scroll(-20.0, 300.0), 0.0);
    assert_eq!(layout.clamp_scroll(500.0, 300.0), 232.0);
    assert_eq!(layout.clamp_scroll(120.0, 300.0), 120.0);
    assert_eq!(layout.clamp_scroll(120.0, 600.0), 0.0);
}

#[test]
fn revealing_a_pill_scrolls_as_little_as_it_can() {
    let layout = five_pills();
    // In view already, clear of the fades: nothing moves.
    assert_eq!(layout.reveal(Some(1), 50.0, 300.0), 50.0);
    // Past the right edge: its right end plus the fade lands on the edge.
    assert_eq!(layout.reveal(Some(2), 0.0, 300.0), 216.0 + 100.0 + FADE - 300.0);
    // Before the left edge: its left end minus the fade lands on the edge.
    assert_eq!(layout.reveal(Some(1), 200.0, 300.0), 108.0 - FADE);
    // The ends of the strip need no fade room.
    assert_eq!(layout.reveal(Some(0), 200.0, 300.0), 0.0);
    assert_eq!(layout.reveal(Some(4), 0.0, 300.0), 232.0);
    // Nothing to reveal, or nothing overflows.
    assert_eq!(layout.reveal(None, 400.0, 300.0), 232.0);
    assert_eq!(layout.reveal(Some(4), 40.0, 600.0), 0.0);
}

#[test]
fn a_room_narrower_than_the_pill_shows_its_start() {
    let layout = five_pills();
    assert_eq!(layout.reveal(Some(2), 0.0, 80.0), 216.0 - FADE);
}

#[test]
fn only_edges_with_hidden_pills_fade() {
    let layout = five_pills();
    assert_eq!(layout.faded_edges(0.0, 300.0), (false, true));
    assert_eq!(layout.faded_edges(100.0, 300.0), (true, true));
    assert_eq!(layout.faded_edges(232.0, 300.0), (true, false));
    assert_eq!(layout.faded_edges(0.0, 600.0), (false, false));
}

#[test]
fn the_overflow_menu_lists_pills_out_of_view() {
    let layout = five_pills();
    assert_eq!(layout.overflow(0.0, 300.0), vec![2, 3, 4]);
    assert_eq!(layout.overflow(232.0, 300.0), vec![0, 1, 2]);
    assert!(layout.overflow(0.0, 600.0).is_empty());
}

#[test]
fn the_more_button_appears_only_on_overflow() {
    let plus = GAP + PLUS_SIZE;
    assert_eq!(fit(400.0, 200.0), (400.0 - plus, false));
    assert_eq!(fit(400.0, 400.0 - plus), (400.0 - plus, false));
    assert_eq!(fit(400.0, 500.0), (400.0 - plus - PLUS_SIZE - BUTTON_GAP, true));
    assert_eq!(fit(10.0, 500.0), (0.0, true));
}

#[test]
fn a_wheel_scrolls_along_its_larger_axis() {
    // Wheel down (egui: negative y) scrolls toward the end.
    assert_eq!(wheel_scroll(0.0, -30.0), 30.0);
    assert_eq!(wheel_scroll(0.0, 30.0), -30.0);
    // A sideways swipe wins over a little vertical drift.
    assert_eq!(wheel_scroll(-20.0, 4.0), 20.0);
    assert_eq!(wheel_scroll(0.0, 0.0), 0.0);
}

#[test]
fn easing_lands_without_overshoot() {
    let mut x = 0.0;
    let mut frames = 0;
    while x != 100.0 {
        let next = ease_toward(x, 100.0, 1.0 / 60.0);
        assert!(next > x && next <= 100.0);
        x = next;
        frames += 1;
    }
    // Ease out: most of the way within the slide time, done soon after.
    assert!(ease_toward(0.0, 100.0, SLIDE_SECS) > 90.0);
    assert!(frames <= 30, "{frames} frames");
    assert_eq!(ease_toward(100.0, 100.0, 0.016), 100.0);
    assert_eq!(ease_toward(99.8, 100.0, 0.0), 100.0);
}

#[test]
fn a_drag_near_an_edge_scrolls_toward_it() {
    assert_eq!(edge_scroll_speed(150.0, 300.0), 0.0);
    assert_eq!(edge_scroll_speed(0.0, 300.0), -EDGE_SPEED);
    assert_eq!(edge_scroll_speed(-50.0, 300.0), -EDGE_SPEED);
    assert_eq!(edge_scroll_speed(EDGE_ZONE / 2.0, 300.0), -EDGE_SPEED / 2.0);
    assert_eq!(edge_scroll_speed(300.0, 300.0), EDGE_SPEED);
    assert_eq!(edge_scroll_speed(300.0 - EDGE_ZONE / 2.0, 300.0), EDGE_SPEED / 2.0);
    assert_eq!(edge_scroll_speed(0.0, 0.0), 0.0);
}
