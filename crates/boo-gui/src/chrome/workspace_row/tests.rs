use super::fit::fuzzy;
use super::*;

fn id(n: u32) -> Id {
    format!("00000000-0000-0000-0000-{n:012}").parse().expect("id")
}

#[test]
fn a_new_active_workspace_deals_in_first_and_pushes_out_the_oldest() {
    let eligible: Vec<Id> = (1..=6).map(id).collect();
    let mut recent = vec![id(1), id(2), id(3), id(4)];
    let (dealt, leaving) = update_recents(&mut recent, &eligible, &[], Some(id(5)), RECENTS);
    assert!(dealt);
    assert_eq!(leaving, Some(id(4)));
    assert_eq!(recent, vec![id(5), id(1), id(2), id(3)]);
}

#[test]
fn switching_among_recents_keeps_their_order() {
    let eligible: Vec<Id> = (1..=6).map(id).collect();
    let mut recent = vec![id(1), id(2), id(3), id(4)];
    let (dealt, leaving) = update_recents(&mut recent, &eligible, &[], Some(id(3)), RECENTS);
    assert!(!dealt);
    assert_eq!(leaving, None);
    assert_eq!(recent, vec![id(1), id(2), id(3), id(4)]);
}

#[test]
fn recents_fill_from_the_mru_then_model_order_and_drop_the_ineligible() {
    let eligible = vec![id(1), id(2), id(3), id(5), id(6)];
    let mut recent = vec![id(4), id(2)];
    let (dealt, _) = update_recents(&mut recent, &eligible, &[id(6), id(4)], None, RECENTS);
    assert!(!dealt);
    assert_eq!(recent, vec![id(2), id(6), id(1), id(3)]);
}

#[test]
fn loose_pills_fill_the_room_and_leave_space_for_more() {
    // Each pill takes 100 + GAP; "more" 50.
    let pills = [100.0; 6];
    assert_eq!(loose_fit(&pills, 10_000.0, 50.0), 6);
    let step = 100.0 + GAP;
    // Room for three pills and "more".
    assert_eq!(loose_fit(&pills, 3.0 * step + 50.0, 50.0), 3);
    assert_eq!(loose_fit(&pills, 3.0 * step + 49.0, 50.0), 2);
    // The last one needs no "more" after it.
    assert_eq!(loose_fit(&pills, 6.0 * step, 50.0), 6);
    assert_eq!(loose_fit(&pills, 0.0, 50.0), 0);
}

#[test]
fn a_wider_cap_keeps_more_recents_and_a_narrower_one_drops_the_oldest() {
    let eligible: Vec<Id> = (1..=6).map(id).collect();
    let mut recent = vec![id(1), id(2), id(3), id(4)];
    update_recents(&mut recent, &eligible, &[], None, 6);
    assert_eq!(recent, vec![id(1), id(2), id(3), id(4), id(5), id(6)]);
    update_recents(&mut recent, &eligible, &[], None, 4);
    assert_eq!(recent, vec![id(1), id(2), id(3), id(4)]);
}

fn widths(recents: usize, trays: usize) -> Widths {
    Widths {
        fixed: 0.0,
        recents: vec![100.0; recents],
        active_recent: Some(0),
        trays: vec![TrayWidth { width: 80.0, active: false }; trays],
        hidden: 0,
        more: 60.0,
        jump: 50.0,
        jump_compact: 28.0,
    }
}

#[test]
fn everything_shows_when_it_fits() {
    let fit = fit(&widths(3, 1), 1000.0);
    assert_eq!(fit.recents, vec![true; 3]);
    assert_eq!(fit.dropped, vec![false]);
    assert!(!fit.compact);
}

#[test]
fn recents_give_way_from_the_oldest_but_never_the_active_one() {
    let mut w = widths(4, 0);
    w.active_recent = Some(3);
    // 4 × 104 + 50 = 466; "N more" (64) joins once one goes.
    let some = fit(&w, 400.0);
    assert_eq!(some.recents, vec![true, false, false, true]);
    let most = fit(&w, 10.0);
    assert_eq!(most.recents, vec![false, false, false, true]);
    assert!(most.compact);
}

#[test]
fn then_trays_drop_then_the_jump_turns_compact() {
    let w = widths(1, 2);
    // 104 + 2 × 84 + 50 = 322 fits; dropping one adds "N more":
    // 104 + 84 + 64 + 50 = 302.
    assert_eq!(fit(&w, 330.0).dropped, vec![false, false]);
    let one = fit(&w, 310.0);
    assert_eq!(one.dropped, vec![false, true]);
    let all = fit(&w, 100.0);
    assert_eq!(all.dropped, vec![true, true]);
    assert!(all.compact);
}

#[test]
fn a_tray_with_the_active_workspace_never_drops() {
    let mut w = widths(0, 2);
    w.active_recent = None;
    w.trays[1].active = true;
    let fit = fit(&w, 10.0);
    assert_eq!(fit.dropped, vec![true, false]);
}

#[test]
fn fuzzy_matches_a_subsequence_ignoring_case() {
    assert!(fuzzy("frp", "feat/rust-port"));
    assert!(fuzzy("BOO", "boo"));
    assert!(fuzzy("", "anything"));
    assert!(!fuzzy("xyz", "boo"));
    assert!(!fuzzy("oob", "boo"));
}

fn ws(name: &str, branch: Option<&str>) -> WorkspaceInfo {
    WorkspaceInfo {
        id: Id::new(),
        name: name.into(),
        color: None,
        pinned: false,
        branch: branch.map(Into::into),
        panes: 1,
        tabs: Vec::new(),
        folder: String::new(),
        branch_folder: String::new(),
    }
}

#[test]
fn overflow_sections_put_the_hidden_that_ask_first() {
    let all = vec![ws("a", None), ws("b", None), ws("c", None), ws("d", None), ws("e", Some("main"))];
    let statuses = vec![Status::Idle, Status::Error, Status::NeedsInput, Status::Idle, Status::Done];
    let groups = vec![("clients", vec![4])];
    let sections = overflow_sections(&all, &statuses, &[0, 1, 2], &[3], &groups, "");
    let titles: Vec<&str> = sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, ["Needs attention", "Not in strip", "In strip", "clients"]);
    assert_eq!(sections[0].rows, vec![2, 1]);
    assert_eq!(sections[1].rows, vec![0]);
}

#[test]
fn the_filter_matches_name_branch_or_group_and_drops_empty_sections() {
    let all = vec![ws("korro", None), ws("handbook", Some("fix/login")), ws("site", None)];
    let statuses = vec![Status::Idle; 3];
    let groups = vec![("clients", vec![2])];
    let by_branch = overflow_sections(&all, &statuses, &[0, 1], &[], &groups, "login");
    assert_eq!(by_branch, vec![Section { title: "Not in strip".into(), rows: vec![1], reorders: false }]);
    let by_group = overflow_sections(&all, &statuses, &[0, 1], &[], &groups, "cli");
    assert_eq!(by_group, vec![Section { title: "clients".into(), rows: vec![2], reorders: true }]);
    assert!(overflow_sections(&all, &statuses, &[0, 1], &[], &groups, "zzz").is_empty());
}

#[test]
fn digits_follow_the_published_strip_order() {
    let ctx = egui::Context::default();
    let all = vec![ws("a", None), ws("b", None), ws("c", None)];
    assert_eq!(strip_target(&ctx, &all, 9), Some(2));
    publish_order(&ctx, vec![all[2].id, all[0].id]);
    assert_eq!(strip_target(&ctx, &all, 1), Some(2));
    assert_eq!(strip_target(&ctx, &all, 2), Some(0));
    assert_eq!(strip_target(&ctx, &all, 3), None);
    assert_eq!(strip_digit(&ctx, &all, 2), Some(1));
    assert_eq!(strip_digit(&ctx, &all, 1), None);
    clear_order(&ctx);
    assert_eq!(strip_target(&ctx, &all, 1), Some(0));
}

#[test]
fn a_row_dragged_within_its_list_lands_between_rows() {
    let row = |index: usize, top: f32| (index, Rect::from_min_size(pos2(0.0, top), vec2(100.0, 10.0)));
    // A group list at model indices 4..7, a filtered one skipping 5.
    let rows = [row(4, 0.0), row(5, 10.0), row(6, 20.0)];
    assert_eq!(list_drop(&rows, 4, 26.0), Some(7));
    assert_eq!(list_drop(&rows, 6, 2.0), Some(4));
    assert_eq!(list_drop(&rows, 6, 14.0), Some(5));
    // Beside its own place: no move.
    assert_eq!(list_drop(&rows, 5, 12.0), None);
    assert_eq!(list_drop(&rows, 5, 18.0), None);
    let filtered = [row(4, 0.0), row(6, 10.0)];
    assert_eq!(list_drop(&filtered, 4, 18.0), Some(7));
    assert_eq!(list_drop(&[], 4, 0.0), None);
}

#[test]
fn a_hidden_group_member_shows_only_in_its_group() {
    let all = vec![ws("a", None), ws("b", None), ws("c", None)];
    let statuses = vec![Status::Idle, Status::Error, Status::Idle];
    // The group's tray has no room: its members are hidden too.
    let groups = vec![("clients", vec![1, 2])];
    let sections = overflow_sections(&all, &statuses, &[0, 1, 2], &[], &groups, "");
    let titles: Vec<&str> = sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, ["Not in strip", "clients"]);
    assert_eq!(sections[0].rows, vec![0]);
    assert_eq!(sections[1].rows, vec![1, 2]);
}
