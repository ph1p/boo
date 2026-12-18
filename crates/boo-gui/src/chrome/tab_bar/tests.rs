use super::*;

fn pane(n: usize) -> Pane {
    let mut pane = Pane::default();
    for i in 0..n {
        pane.add_tab(&format!("/tmp/t{i}"), None);
    }
    pane
}

#[test]
fn only_the_active_tab_keeps_room_for_its_close_button() {
    assert_eq!(trailing(true), Space::XXS + Size::CLOSE + Space::MD + IconSize::INLINE / 2.0 - Size::CLOSE / 2.0);
    assert_eq!(trailing(false), Space::MD);
    assert!(trailing(false) < trailing(true));
}

#[test]
fn ungrouped_tabs_are_all_items() {
    assert_eq!(strip_items(&pane(3), true), [StripItem::Tab(0), StripItem::Tab(1), StripItem::Tab(2)]);
}

#[test]
fn a_group_gets_a_chip_before_its_first_tab() {
    let mut p = pane(4);
    let group = p.create_group(&[1, 2]).unwrap();
    assert_eq!(
        strip_items(&p, true),
        [StripItem::Tab(0), StripItem::Group(group), StripItem::Tab(1), StripItem::Tab(2), StripItem::Tab(3)]
    );
    // Without groups the chip goes and every tab shows.
    assert_eq!(strip_items(&p, false).len(), 4);
}

#[test]
fn a_collapsed_group_shows_only_its_chip() {
    let mut p = pane(3);
    let group = p.create_group(&[0, 1]).unwrap();
    p.update_group(group, |g| g.is_collapsed = true);
    assert_eq!(strip_items(&p, true), [StripItem::Group(group), StripItem::Tab(2)]);
    assert_eq!(strip_items(&p, false).len(), 3);
}

#[test]
fn helpers_show_only_through_their_parent() {
    let mut p = pane(3);
    let (parent, helper) = (p.tabs()[0].id, p.tabs()[2].id);
    assert!(p.nest_helper(helper, parent));
    assert_eq!(strip_items(&p, true), [StripItem::Tab(0), StripItem::Tab(2)]);
}

#[test]
fn a_tab_with_helpers_alone_in_its_pane_shows_as_a_title() {
    let mut p = pane(1);
    let parent = p.tabs()[0].id;
    p.add_helper("/tmp/h", parent).unwrap();
    assert!(title::bare(&p));
    p.add_tab("/tmp/x", None);
    assert!(!title::bare(&p));
}

#[test]
fn adjacent_groups_each_get_a_chip() {
    let mut p = pane(4);
    let a = p.create_group(&[0, 1]).unwrap();
    let b = p.create_group(&[2, 3]).unwrap();
    let chips: Vec<_> = strip_items(&p, true).into_iter().filter(|item| matches!(item, StripItem::Group(_))).collect();
    assert_eq!(chips, [StripItem::Group(a), StripItem::Group(b)]);
}

#[test]
fn tabs_shrink_before_the_strip_overflows() {
    // With room, each tab is as wide as its title, up to max.
    let roomy = strip_layout(1000.0, 0.0, &[60.0, 150.0, 300.0], 80.0, 240.0, 28.0, None);
    assert_eq!(roomy, StripLayout { tab_widths: vec![60.0, 150.0, 240.0], content: 450.0, overflow: false });
    // Short of room, the widest shrink to one shared width first.
    let natural = [100.0, 200.0, 240.0, 240.0];
    let shrunk = strip_layout(610.0, 0.0, &natural, 80.0, 240.0, 28.0, None);
    assert_eq!(shrunk, StripLayout { tab_widths: vec![100.0, 170.0, 170.0, 170.0], content: 610.0, overflow: false });
    // Chips take their room first.
    assert_eq!(
        strip_layout(710.0, 100.0, &natural, 80.0, 240.0, 28.0, None).tab_widths,
        vec![100.0, 170.0, 170.0, 170.0]
    );
}

#[test]
fn an_overflowing_strip_keeps_tabs_at_their_minimum_and_makes_room_for_its_menu() {
    let layout = strip_layout(500.0, 0.0, &[200.0; 6], 120.0, 240.0, 28.0, None);
    assert_eq!(layout, StripLayout { tab_widths: vec![120.0; 6], content: 720.0, overflow: true });
}

#[test]
fn the_active_tab_gets_the_room_its_close_button_costs() {
    // Overflowing: every tab at the minimum, the active one plus its close button.
    let layout = strip_layout(500.0, 0.0, &[200.0; 6], 120.0, 240.0, 28.0, Some((2, 10.0)));
    assert_eq!(layout.tab_widths, vec![120.0, 120.0, 130.0, 120.0, 120.0, 120.0]);
    assert!(layout.overflow);
    // Shrinking: the others share the cap, the active one keeps the same title room.
    let shrunk = strip_layout(410.0, 0.0, &[200.0, 210.0, 200.0], 80.0, 240.0, 28.0, Some((1, 10.0)));
    assert_eq!(shrunk.tab_widths, vec![133.33333, 143.33333, 133.33333]);
    // With room nothing changes: the natural width already counts the button.
    let roomy = strip_layout(1000.0, 0.0, &[60.0, 150.0], 80.0, 240.0, 28.0, Some((1, 10.0)));
    assert_eq!(roomy.tab_widths, vec![60.0, 150.0]);
}

#[test]
fn scrolling_stays_within_the_content() {
    assert_eq!(clamp_scroll(-10.0, 720.0, 400.0), 0.0);
    assert_eq!(clamp_scroll(500.0, 720.0, 400.0), 320.0);
    assert_eq!(clamp_scroll(100.0, 720.0, 400.0), 100.0);
    // Content that fits never scrolls.
    assert_eq!(clamp_scroll(50.0, 300.0, 400.0), 0.0);
}

#[test]
fn revealing_a_tab_scrolls_the_least() {
    // Already shown: no change.
    assert_eq!(reveal(100.0, 200.0, 320.0, 400.0), 100.0);
    // Left of the view: its start lines up.
    assert_eq!(reveal(300.0, 120.0, 240.0, 400.0), 120.0);
    // Right of the view: its end lines up.
    assert_eq!(reveal(0.0, 480.0, 600.0, 400.0), 200.0);
    // Wider than the view: its start wins.
    assert_eq!(reveal(0.0, 480.0, 1000.0, 400.0), 480.0);
}

#[test]
fn wrapped_tabs_fill_a_row_before_starting_the_next() {
    // 250 on the first row (the buttons take the rest), 400 after it.
    let layout = wrap_layout(&[100.0, 100.0, 100.0, 100.0], 250.0, 400.0, 30.0, 4);
    assert_eq!(layout.places, vec![Some((0, 0.0)), Some((0, 100.0)), Some((1, 0.0)), Some((1, 100.0))]);
    assert_eq!(layout.plus, (1, 200.0));
    assert_eq!(layout.rows, 2);
    assert!(!layout.overflow);
}

#[test]
fn a_tab_longer_than_its_row_is_cut_to_it_and_never_runs_under_the_buttons() {
    let layout = wrap_layout(&[300.0, 50.0], 180.0, 400.0, 30.0, 4);
    assert_eq!(layout.places, vec![Some((0, 0.0)), Some((1, 0.0))]);
    assert_eq!(layout.widths, vec![180.0, 50.0]);
    let layout = wrap_layout(&[100.0, 500.0], 400.0, 400.0, 30.0, 4);
    assert_eq!(layout.widths, vec![100.0, 400.0]);
}

#[test]
fn a_first_row_too_short_for_a_tab_stays_empty() {
    let layout = wrap_layout(&[120.0], 40.0, 300.0, 30.0, 4);
    assert_eq!(layout.places, vec![Some((1, 0.0))]);
    assert_eq!(layout.rows, 2);
    // One row only: the tab goes to the overflow menu, not under the buttons.
    let layout = wrap_layout(&[120.0], 40.0, 300.0, 30.0, 1);
    assert_eq!(layout.places, vec![None]);
    assert!(layout.overflow);
}

#[test]
fn the_new_tab_button_wraps_when_its_row_is_full() {
    let layout = wrap_layout(&[100.0, 100.0], 210.0, 210.0, 30.0, 4);
    assert_eq!(layout.plus, (1, 0.0));
    assert_eq!(layout.rows, 2);
}

#[test]
fn past_its_last_row_a_wrapped_strip_cuts_tabs_off_and_keeps_its_buttons() {
    let layout = wrap_layout(&[100.0; 6], 200.0, 200.0, 30.0, 2);
    assert!(layout.overflow);
    assert_eq!(layout.rows, 2);
    // The last row keeps room for the new-tab button and the menu.
    assert_eq!(&layout.places[..4], &[Some((0, 0.0)), Some((0, 100.0)), Some((1, 0.0)), None]);
    assert_eq!(layout.plus, (1, 100.0));
    assert_eq!(&layout.places[4..], &[None, None]);
}

#[test]
fn tab_icons_follow_content_and_process() {
    assert_eq!(tab_icon(ContentType::Terminal, None, false), Icon::SquareTerminal);
    assert_eq!(tab_icon(ContentType::Terminal, Some("ai"), false), Icon::Bot);
    assert_eq!(tab_icon(ContentType::Terminal, Some("shell"), true), Icon::Bot);
    assert_eq!(tab_icon(ContentType::Browser, Some("ai"), true), Icon::Globe);
    assert_eq!(tab_icon(ContentType::MarkdownPreview, None, false), Icon::FileText);
    assert_eq!(tab_icon(ContentType::VideoPlayer, None, false), Icon::Film);
}
