use super::*;
use std::collections::HashSet;
use std::time::{Duration, SystemTime};

/// `n` terminal tabs in `/tmp/a`, `/tmp/b`, …; the first is active.
fn pane(n: usize) -> Pane {
    let mut pane = Pane::default();
    for letter in "abcdefghij".chars().take(n) {
        pane.add_tab(&format!("/tmp/{letter}"), None);
    }
    pane.set_active_tab(0);
    pane
}

fn dirs(pane: &Pane) -> Vec<String> {
    pane.tabs().iter().map(|tab| path::last_path_component(tab.working_directory()).to_string()).collect()
}

fn active_dir(pane: &Pane) -> String {
    path::last_path_component(pane.active_tab().unwrap().working_directory()).to_string()
}

fn add_helper(pane: &mut Pane, name: &str) -> Id {
    let index = pane.add_tab(&format!("/tmp/{name}"), None);
    pane.tabs()[index].id
}

#[test]
fn add_tab_makes_it_active() {
    let mut pane = Pane::default();
    assert_eq!(pane.add_tab("/tmp", None), 0);
    assert_eq!(pane.active_tab_index(), Some(0));
    pane.add_tab("/tmp/x", None);
    pane.add_tab("/tmp/y", None);
    assert_eq!(pane.active_tab_index(), Some(2));
}

#[test]
fn set_active_ignores_out_of_bounds() {
    let mut pane = pane(3);
    pane.set_active_tab(1);
    assert_eq!(pane.active_tab_index(), Some(1));
    pane.set_active_tab(5);
    assert_eq!(pane.active_tab_index(), Some(1));
}

#[test]
fn remove_middle_and_last_tab() {
    let mut pane = pane(3);
    pane.remove_tab(1);
    assert_eq!(dirs(&pane), ["a", "c"]);
    let mut pane = self::pane(3);
    pane.set_active_tab(2);
    pane.remove_tab(2);
    assert_eq!(pane.active_tab_index(), Some(1));
}

#[test]
fn titles() {
    let mut pane = Pane::default();
    pane.add_tab("/Users/test/Documents", None);
    assert_eq!(pane.tabs()[0].title(), "Documents");
    pane.update_title(0, "vim");
    assert_eq!(pane.tabs()[0].title(), "vim");
    assert_eq!(pane.tabs()[0].state.content_state.title(), "vim");
    pane.update_title(0, "  cd /tmp");
    assert_eq!(pane.tabs()[0].title(), "vim");
    let browser = pane.add_tab_of(ContentType::Browser, "~", None);
    assert_eq!(pane.tabs()[browser].title(), "New Tab");
}

#[test]
fn stop_all_clears_tabs() {
    let mut pane = pane(2);
    pane.stop_all();
    assert!(pane.tabs().is_empty());
}

#[test]
fn remote_session_set_and_clear() {
    let mut pane = pane(1);
    pane.update_remote_session(0, Some(RemoteSessionType::Ssh { host: "h".into(), alias: None }));
    assert!(pane.update_remote_working_directory(0, Some("/srv")));
    assert!(!pane.update_remote_working_directory(0, Some("/srv")));
    pane.update_remote_session(0, None);
    assert_eq!(pane.tabs()[0].state.remote_session, None);
    assert_eq!(pane.tabs()[0].state.remote_working_directory, None);
}

#[test]
fn working_directory_reaches_terminal_content() {
    let mut pane = pane(1);
    assert!(pane.update_working_directory(0, "/srv"));
    assert!(!pane.update_working_directory(0, "/srv"));
    assert_eq!(pane.tabs()[0].state.content_state.file_directory(), None);
    match &pane.tabs()[0].state.content_state {
        ContentState::Terminal(terminal) => assert_eq!(terminal.working_directory, "/srv"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn content_type_change_replaces_state() {
    let mut pane = pane(1);
    let tab = pane.tab_mut(0).unwrap();
    tab.set_content_type(ContentType::Editor);
    assert_eq!(tab.state.content_state.content_type(), ContentType::Editor);
    assert_eq!(tab.state.content_state.title(), "a");
}

#[test]
fn update_content_state_mirrors_fields() {
    let mut pane = pane(1);
    let editor = ContentState::for_file("/src/main.rs", ContentType::Editor).unwrap();
    pane.update_content_state(0, editor, |_| None);
    let state = &pane.tabs()[0].state;
    assert_eq!(state.content_type, ContentType::Editor);
    assert_eq!(state.title, "main.rs");
    assert_eq!(state.working_directory, "/src");
}

#[test]
fn activity_clears_trigger_mark() {
    let mut pane = pane(1);
    assert!(pane.set_activity(true, 0));
    assert!(!pane.set_activity(true, 0));
    assert!(pane.set_trigger_mark(Some("error".into()), 0));
    assert!(pane.set_activity(false, 0));
    assert_eq!(pane.tabs()[0].state.trigger_mark, None);
    assert!(!pane.set_activity(true, 9));
}

#[test]
fn profile_changes_report() {
    let mut pane = pane(1);
    assert!(pane.set_profile(0, None, Some("Dark".into()), Some(ProfileSource::Rule("r1".into()))));
    assert!(!pane.set_profile(0, None, Some("Dark".into()), Some(ProfileSource::Rule("r1".into()))));
}

#[test]
fn extract_tab_returns_it() {
    let mut pane = pane(3);
    let tab = pane.extract_tab(1).unwrap();
    assert_eq!(tab.working_directory(), "/tmp/b");
    assert_eq!(dirs(&pane), ["a", "c"]);
    assert!(pane.extract_tab(9).is_none());
}

#[test]
fn extract_last_tab_leaves_no_active() {
    let mut pane = pane(1);
    pane.extract_tab(0);
    assert_eq!(pane.active_tab_index(), None);
}

#[test]
fn extract_keeps_active_tab() {
    let mut pane = pane(3);
    pane.set_active_tab(1);
    pane.extract_tab(1);
    assert_eq!(active_dir(&pane), "c");

    let mut pane = self::pane(3);
    pane.set_active_tab(2);
    pane.extract_tab(0);
    assert_eq!(pane.active_tab_index(), Some(1));
    assert_eq!(active_dir(&pane), "c");

    let mut pane = self::pane(3);
    pane.set_active_tab(0);
    pane.extract_tab(2);
    assert_eq!(pane.active_tab_index(), Some(0));
}

#[test]
fn insert_tab_clamps_and_activates() {
    let mut source = pane(4);
    let mut pane = pane(1);
    pane.insert_tab(source.extract_tab(0).unwrap(), 1);
    assert_eq!(pane.active_tab_index(), Some(1));
    pane.insert_tab(source.extract_tab(0).unwrap(), 0);
    assert_eq!(pane.active_tab_index(), Some(0));
    pane.insert_tab(source.extract_tab(0).unwrap(), -5);
    assert_eq!(pane.active_tab_index(), Some(0));
    pane.insert_tab(source.extract_tab(0).unwrap(), 99);
    assert_eq!(pane.active_tab_index(), Some(4));
    assert_eq!(dirs(&pane), ["c", "b", "a", "a", "d"]);
}

#[test]
fn dropping_onto_a_tab_groups_with_it() {
    let mut pane = pane(4);
    let gid = pane.group_tab(3, 1).unwrap();
    assert_eq!(dirs(&pane), ["a", "b", "d", "c"]);
    assert_eq!(pane.tab_indices_in_group(gid), [1, 2]);
    assert_eq!(pane.group(Some(gid)).unwrap().name, "b");
    assert_eq!(active_dir(&pane), "a");
    assert!(pane.is_first_tab_of_group(1));
    assert!(!pane.is_first_tab_of_group(2));
}

#[test]
fn joining_lands_at_group_end() {
    let mut pane = pane(4);
    let gid = pane.group_tab(1, 0).unwrap();
    pane.group_tab(3, 0);
    assert_eq!(dirs(&pane), ["a", "b", "d", "c"]);
    assert_eq!(pane.tab_indices_in_group(gid), [0, 1, 2]);
}

#[test]
fn new_groups_take_unused_colors() {
    let mut pane = pane(4);
    let first = pane.group_tab(1, 0).unwrap();
    let second = pane.group_tab(3, 2).unwrap();
    assert_ne!(pane.group(Some(first)).unwrap().color, pane.group(Some(second)).unwrap().color);
}

#[test]
fn remove_from_group_and_ungroup() {
    let mut pane = pane(4);
    let gid = pane.group_tab(1, 0).unwrap();
    pane.group_tab(2, 0);
    pane.remove_tab_from_group(0);
    assert_eq!(dirs(&pane), ["b", "c", "a", "d"]);
    assert_eq!(pane.tab_indices_in_group(gid), [0, 1]);
    assert_eq!(active_dir(&pane), "a");
    pane.ungroup(gid);
    assert!(pane.groups().is_empty());
    assert!(pane.tabs().iter().all(|tab| tab.group_id.is_none()));
}

#[test]
fn group_goes_with_its_last_tab() {
    let mut pane = pane(3);
    pane.group_tab(1, 0).unwrap();
    pane.remove_tab(0);
    pane.remove_tab(0);
    assert!(pane.groups().is_empty());
}

#[test]
fn moving_between_group_tabs_joins() {
    let mut pane = pane(4);
    let gid = pane.group_tab(2, 1).unwrap();
    pane.move_tab(3, 1);
    assert_eq!(dirs(&pane), ["a", "d", "b", "c"]);
    // Landing on the group's first slot: the right neighbor is in the group,
    // the left is not, so the tab stays out.
    assert_eq!(pane.tabs()[1].group_id, None);
    pane.move_tab(1, 2);
    assert_eq!(pane.tabs()[2].group_id, Some(gid));
}

#[test]
fn moving_out_leaves_and_inside_stays() {
    let mut pane = pane(4);
    let gid = pane.group_tab(1, 0).unwrap();
    pane.move_tab(0, 3);
    assert_eq!(pane.tabs()[3].group_id, None);
    assert_eq!(pane.tab_indices_in_group(gid), [0]);

    let mut pane = self::pane(4);
    let gid = pane.group_tab(1, 0).unwrap();
    pane.group_tab(2, 0);
    pane.move_tab(0, 2);
    assert_eq!(pane.tab_indices_in_group(gid), [0, 1, 2]);
}

#[test]
fn tab_from_other_pane_arrives_ungrouped() {
    let mut source = pane(2);
    source.group_tab(1, 0).unwrap();
    let mut pane = pane(2);
    pane.insert_tab(source.extract_tab(0).unwrap(), 1);
    assert!(pane.tabs().iter().all(|tab| tab.group_id.is_none()));
}

#[test]
fn collapse_hides_and_activation_uncollapses() {
    let mut pane = pane(4);
    let gid = pane.group_tab(2, 1).unwrap();
    assert_eq!(pane.outside_tab_index(gid), Some(3));
    pane.update_group(gid, |group| group.is_collapsed = true);
    assert!(pane.is_tab_hidden(1) && pane.is_tab_hidden(2));
    assert!(!pane.is_tab_hidden(0));
    pane.set_active_tab(2);
    assert!(!pane.group(Some(gid)).unwrap().is_collapsed);
}

#[test]
fn outside_tab_index_edges() {
    let mut pane = pane(2);
    let gid = pane.group_tab(1, 0).unwrap();
    assert_eq!(pane.outside_tab_index(gid), None);
    let mut pane = self::pane(3);
    let gid = pane.group_tab(2, 1).unwrap();
    assert_eq!(pane.outside_tab_index(gid), Some(0));
}

#[test]
fn restore_drops_unknown_groups() {
    let mut pane = pane(3);
    let known = TabGroup::new(Id::new(), "k", WorkspaceColor::Blue);
    let memberships = [Some(known.id), Some(known.id), Some(Id::new())];
    pane.restore_groups(vec![known.clone()], &memberships);
    assert_eq!(pane.tab_indices_in_group(known.id), [0, 1]);
    assert_eq!(pane.tabs()[2].group_id, None);
}

#[test]
fn create_group_gathers_at_first() {
    let mut pane = pane(5);
    pane.set_active_tab(3);
    let gid = pane.create_group(&[1, 4, 3]).unwrap();
    assert_eq!(dirs(&pane), ["a", "b", "d", "e", "c"]);
    assert_eq!(pane.tab_indices_in_group(gid), [1, 2, 3]);
    assert_eq!(pane.group(Some(gid)).unwrap().name, "b");
    assert_eq!(active_dir(&pane), "d");
    assert!(pane.create_group(&[9]).is_none());
}

#[test]
fn add_to_existing_group() {
    let mut pane = pane(4);
    let gid = pane.create_group(&[1]).unwrap();
    pane.add_tab_to_group(3, gid);
    assert_eq!(dirs(&pane), ["a", "b", "d", "c"]);
}

#[test]
fn moving_between_groups_drops_emptied_group() {
    let mut pane = pane(3);
    let g1 = pane.create_group(&[0]).unwrap();
    let g2 = pane.create_group(&[2]).unwrap();
    pane.add_tab_to_group(0, g2);
    assert_eq!(dirs(&pane), ["b", "c", "a"]);
    assert!(pane.group(Some(g1)).is_none());
    assert_eq!(pane.tab_indices_in_group(g2), [1, 2]);
}

#[test]
fn move_group_snaps_and_keeps_active() {
    let mut pane = pane(5);
    let g1 = pane.create_group(&[0, 1]).unwrap();
    pane.create_group(&[2, 3]).unwrap();
    pane.move_group(g1, 5);
    assert_eq!(dirs(&pane), ["c", "d", "e", "a", "b"]);
    assert_eq!(active_dir(&pane), "a");
    pane.move_group(g1, 1);
    assert_eq!(dirs(&pane), ["a", "b", "c", "d", "e"]);
    pane.move_group(g1, 1);
    assert_eq!(dirs(&pane), ["a", "b", "c", "d", "e"]);
}

#[test]
fn extract_and_insert_group() {
    let mut source = pane(4);
    let gid = source.create_group(&[1, 2]).unwrap();
    source.update_group(gid, |group| group.is_collapsed = true);
    let (group, moved) = source.extract_group(gid).unwrap();
    assert_eq!(dirs(&source), ["a", "d"]);

    let mut pane = pane(3);
    let other = pane.create_group(&[0, 1]).unwrap();
    pane.insert_group(group, moved, 1);
    assert_eq!(dirs(&pane), ["a", "b", "b", "c", "c"]);
    assert_eq!(pane.tab_indices_in_group(other), [0, 1]);
    assert_eq!(pane.tab_indices_in_group(gid), [2, 3]);
    assert!(!pane.group(Some(gid)).unwrap().is_collapsed);
    assert_eq!(pane.active_tab_index(), Some(2));
}

#[test]
fn helpers_nest_after_parent_and_hide() {
    let mut pane = pane(3);
    let parent = pane.tabs()[1].id;
    let h1 = add_helper(&mut pane, "h1");
    assert!(pane.nest_helper(h1, parent));
    let h2 = add_helper(&mut pane, "h2");
    assert!(pane.nest_helper(h2, parent));
    assert_eq!(dirs(&pane), ["a", "b", "h1", "h2", "c"]);
    assert_eq!(pane.helpers_of(1), [2, 3]);
    assert_eq!(pane.crew_members(3), [1, 2, 3]);
    assert_eq!(pane.crew_root(2), 1);
    assert!(pane.is_tab_hidden(2) && pane.is_tab_hidden(3) && !pane.is_tab_hidden(1));
    assert!(pane.groups().is_empty());
    // Nesting keeps what was shown: the last added helper.
    assert_eq!(active_dir(&pane), "h2");
    assert!(pane.crew_shows(1));
}

#[test]
fn a_helpers_helper_nests_in_the_root() {
    let mut pane = pane(2);
    let parent = pane.tabs()[0].id;
    let h1 = add_helper(&mut pane, "h1");
    pane.nest_helper(h1, parent);
    let h2 = add_helper(&mut pane, "h2");
    pane.nest_helper(h2, h1);
    assert_eq!(dirs(&pane), ["a", "h1", "h2", "b"]);
    assert_eq!(pane.helpers_of(0), [1, 2]);
}

#[test]
fn helpers_follow_their_parent() {
    let mut pane = pane(3);
    let parent = pane.tabs()[0].id;
    let h1 = add_helper(&mut pane, "h1");
    pane.nest_helper(h1, parent);
    pane.set_active_tab(3);
    pane.move_tab(0, 3);
    assert_eq!(dirs(&pane), ["b", "c", "a", "h1"]);
    assert_eq!(active_dir(&pane), "c");
    let gid = pane.group_tab(2, 0).unwrap();
    assert_eq!(dirs(&pane), ["b", "a", "h1", "c"]);
    assert_eq!(pane.tabs()[2].group_id, Some(gid));
}

#[test]
fn helpers_unnest_once_their_parent_leaves() {
    let mut pane = pane(2);
    let parent = pane.tabs()[0].id;
    let h1 = add_helper(&mut pane, "h1");
    pane.nest_helper(h1, parent);
    pane.remove_tab(0);
    assert_eq!(dirs(&pane), ["h1", "b"]);
    assert!(!pane.is_helper(0) && !pane.is_tab_hidden(0));
}

#[test]
fn a_shown_helper_that_closes_shows_its_parent() {
    let mut pane = pane(3);
    let parent = pane.tabs()[1].id;
    let h1 = add_helper(&mut pane, "h1");
    pane.nest_helper(h1, parent);
    pane.set_active_tab(pane.index_of(h1).unwrap());
    pane.remove_tab(pane.index_of(h1).unwrap());
    assert_eq!(active_dir(&pane), "b");
}

#[test]
fn add_helper_nests_it_and_keeps_the_view() {
    let mut pane = pane(2);
    let parent = pane.tabs()[0].id;
    pane.set_active_tab(1);
    let h1 = pane.add_helper("/tmp/h1", parent).unwrap();
    assert_eq!(dirs(&pane), ["a", "h1", "b"]);
    assert_eq!(pane.index_of(h1), Some(1));
    assert!(pane.is_helper(1));
    assert_eq!(active_dir(&pane), "b");
    assert!(pane.add_helper("/tmp/x", Id::new()).is_none());
    assert_eq!(pane.tabs().len(), 3);
}

#[test]
fn a_crew_moves_between_panes_as_one() {
    let mut source = pane(3);
    let parent = source.tabs()[1].id;
    let h1 = source.add_helper("/tmp/h1", parent).unwrap();
    let h2 = source.add_helper("/tmp/h2", parent).unwrap();
    source.set_active_tab(source.index_of(h1).unwrap());
    assert_eq!(source.crew_len(1), 3);
    let crew = source.extract_crew(1).unwrap();
    assert_eq!(crew.iter().map(|tab| tab.id).collect::<Vec<_>>(), [parent, h1, h2]);
    assert_eq!(dirs(&source), ["a", "c"]);
    assert!(source.active_tab_index().is_some());
    let mut target = pane(2);
    target.insert_crew(crew, 1);
    assert_eq!(dirs(&target), ["a", "b", "h1", "h2", "b"]);
    assert_eq!(target.helpers_of(1), [2, 3]);
    assert_eq!(target.active_tab().map(|tab| tab.id), Some(parent));
}

#[test]
fn a_helper_moved_alone_leaves_its_crew() {
    let mut source = pane(2);
    let parent = source.tabs()[0].id;
    let h1 = source.add_helper("/tmp/h1", parent).unwrap();
    assert_eq!(source.crew_len(1), 1);
    let crew = source.extract_crew(source.index_of(h1).unwrap()).unwrap();
    let mut target = pane(1);
    target.insert_crew(crew, 1);
    assert!(!target.is_helper(1));
    assert_eq!(target.root_count(), 2);
}

#[test]
fn auto_color_is_stable_and_spread() {
    let root = std::env::temp_dir().join(format!("boo-color-{}", std::process::id()));
    let sub = root.join("src/deep");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    let home = "/nonexistent";
    let at_root = WorkspaceColor::auto_for_folder(root.to_str().unwrap(), home);
    assert_eq!(WorkspaceColor::auto_for_folder(sub.to_str().unwrap(), home), at_root);
    assert_eq!(WorkspaceColor::auto_for_folder(&format!("{}/", root.to_str().unwrap()), home), at_root);
    std::fs::remove_dir_all(&root).unwrap();

    let colors: HashSet<WorkspaceColor> =
        (0..8).map(|i| WorkspaceColor::auto_for_folder(&format!("/nonexistent/project{i}"), home)).collect();
    assert!(!colors.contains(&WorkspaceColor::None));
    assert!(colors.len() > 2);
}

#[test]
fn color_raw_and_label() {
    for color in WorkspaceColor::ALL {
        assert_eq!(WorkspaceColor::from_raw(color.raw()), Some(color));
    }
    assert_eq!(WorkspaceColor::Purple.label(), "Purple");
}

fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

#[test]
fn progress_reports() {
    let now = at(1000);
    assert_eq!(TerminalProgress::applying(ProgressReport::Remove, 50, None, now), None);
    let set = TerminalProgress::applying(ProgressReport::Set, 140, None, now).unwrap();
    assert_eq!((set.state, set.percent), (ProgressState::Normal, Some(100)));
    let set = TerminalProgress::applying(ProgressReport::Set, -1, None, now).unwrap();
    assert_eq!(set.percent, Some(0));
    let base = TerminalProgress::applying(ProgressReport::Set, 40, None, now).unwrap();
    let error = TerminalProgress::applying(ProgressReport::Error, -1, Some(&base), now).unwrap();
    assert_eq!((error.state, error.percent), (ProgressState::Error, Some(40)));
    let paused = TerminalProgress::applying(ProgressReport::Pause, 70, Some(&base), now).unwrap();
    assert_eq!((paused.state, paused.percent), (ProgressState::Paused, Some(70)));
    let spin = TerminalProgress::applying(ProgressReport::Indeterminate, 30, Some(&base), now).unwrap();
    assert_eq!((spin.state, spin.percent), (ProgressState::Indeterminate, None));
    assert_eq!(spin.fraction(), 1.0);
    assert_eq!(base.fraction(), 0.4);
}

#[test]
fn progress_staleness_and_summary() {
    let old = TerminalProgress::applying(ProgressReport::Error, 10, None, at(0)).unwrap();
    let now = at(15 * 60);
    assert!(old.is_stale(now));
    let low = TerminalProgress::applying(ProgressReport::Set, 20, None, now).unwrap();
    let high = TerminalProgress::applying(ProgressReport::Set, 80, None, now).unwrap();
    let spin = TerminalProgress::applying(ProgressReport::Indeterminate, -1, None, now).unwrap();
    assert_eq!(TerminalProgress::summary(&[old, spin, low, high], now).unwrap().percent, Some(80));
    assert_eq!(TerminalProgress::summary(&[spin], now).unwrap().state, ProgressState::Indeterminate);
    let error = TerminalProgress::applying(ProgressReport::Error, 5, None, now).unwrap();
    assert_eq!(TerminalProgress::summary(&[high, error], now).unwrap().state, ProgressState::Error);
    assert_eq!(TerminalProgress::summary(&[old], now), None);
}

#[test]
fn set_progress_reports_visible_changes() {
    let mut pane = pane(1);
    let now = at(0);
    let p = TerminalProgress::applying(ProgressReport::Set, 10, None, now);
    assert!(pane.set_progress(p, 0));
    let later = TerminalProgress::applying(ProgressReport::Set, 10, None, at(5));
    assert!(!pane.set_progress(later, 0));
    assert!(pane.set_progress(None, 0));
}

#[test]
fn a_pane_of_panels_only_is_a_panel_pane() {
    let panel = |id: &str| Tab::new(TabState::panel(crate::content::PluginViewContentState::panel(id, "", ""), "/tmp"));
    assert!(!Pane::default().is_panel_pane(), "empty");
    assert!(Pane::with_tabs(Id::new(), vec![panel("git"), panel("docker")], 0).is_panel_pane());
    let mut mixed = Pane::with_tabs(Id::new(), vec![panel("git")], 0);
    mixed.add_tab("/tmp", None);
    assert!(!mixed.is_panel_pane());
    assert!(!pane(1).is_panel_pane());
}
