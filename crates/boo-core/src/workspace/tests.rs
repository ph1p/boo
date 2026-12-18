use super::groups;
use super::*;
use serde_json::Value;
use std::collections::BTreeSet;

fn workspace(folder: &str) -> Workspace {
    Workspace::new(folder, SidebarWorkspaceState::default())
}

#[test]
fn init() {
    let ws = workspace("/Users/test");
    assert_eq!(ws.folder_path, "/Users/test");
    assert_eq!(ws.display_name(), "test");
    assert_eq!(ws.panes().len(), 1);
    assert!(ws.pane(ws.active_pane_id()).is_some());
    assert_eq!(ws.total_tab_count(), 1);
    assert_eq!(ws.active_working_directory(), Some("/Users/test"));
}

#[test]
fn custom_name() {
    let mut ws = workspace("/Users/test");
    assert_eq!(ws.display_name(), "test");
    ws.custom_name = Some("My Workspace".into());
    assert_eq!(ws.display_name(), "My Workspace");
}

#[test]
fn split_pane() {
    let mut ws = workspace("/tmp");
    let original = ws.active_pane_id();
    let new_id = ws.split_pane(original, SplitDirection::Horizontal, None, false).unwrap();
    assert_eq!(ws.panes().len(), 2);
    assert!(ws.pane(original).is_some());
    let pane = ws.pane(new_id).unwrap();
    assert_eq!(pane.tabs().len(), 1);
    assert_eq!(pane.tabs()[0].title(), "");
    assert_eq!(ws.split_tree().leaf_ids().len(), 2);
}

#[test]
fn split_pane_working_directory() {
    let mut ws = workspace("/tmp");
    let root = ws.active_pane_id();
    ws.pane_mut(root).unwrap().update_working_directory(0, "/tmp/sub");
    let inherited = ws.split_pane(root, SplitDirection::Horizontal, None, true).unwrap();
    assert_eq!(ws.pane(inherited).unwrap().tabs()[0].working_directory(), "/tmp/sub");
    let default = ws.split_pane(root, SplitDirection::Horizontal, None, false).unwrap();
    assert_eq!(ws.pane(default).unwrap().tabs()[0].working_directory(), "/tmp");
    let explicit = ws.split_pane(root, SplitDirection::Horizontal, Some("/var"), true).unwrap();
    assert_eq!(ws.pane(explicit).unwrap().tabs()[0].working_directory(), "/var");
}

#[test]
fn split_pane_in_tmux_workspace_is_no_op() {
    let mut ws = workspace("/tmp");
    ws.tmux_window_id = Some("@1".into());
    let before = ws.split_tree().clone();
    assert!(ws.split_pane(ws.active_pane_id(), SplitDirection::Horizontal, None, false).is_none());
    assert_eq!(*ws.split_tree(), before, "tmux owns the layout");
    assert_eq!(ws.panes().len(), 1);
}

#[test]
fn split_pane_non_existent_leaf_is_no_op() {
    let mut ws = workspace("/tmp");
    let before = ws.split_tree().clone();
    assert!(ws.split_pane(Id::new(), SplitDirection::Horizontal, None, false).is_none());
    assert_eq!(*ws.split_tree(), before);
    assert_eq!(ws.panes().len(), 1);
}

#[test]
fn split_pane_toward_edges() {
    let mut ws = workspace("/tmp");
    let root = ws.active_pane_id();
    let left = ws.split_pane_toward(root, PaneDirection::Left, false, None, false).unwrap();
    assert_eq!(ws.split_tree().leaf_ids(), vec![left, root]);

    let right = ws.split_pane_toward(root, PaneDirection::Right, true, None, false).unwrap();
    match ws.split_tree() {
        SplitTree::Split { direction, second, ratio, .. } => {
            assert_eq!(*direction, SplitDirection::Horizontal);
            assert_eq!(**second, SplitTree::Leaf(right));
            // Two panes already side by side: the new one gets a third.
            assert!((ratio - 2.0 / 3.0).abs() < 1e-9);
        }
        other => panic!("expected a split, got {other:?}"),
    }
}

#[test]
fn close_pane() {
    let mut ws = workspace("/tmp");
    let original = ws.active_pane_id();
    let new_id = ws.split_pane(original, SplitDirection::Horizontal, None, false).unwrap();
    let removed = ws.close_pane(new_id, true).unwrap();
    assert_eq!(removed.id, new_id);
    assert!(removed.tabs().is_empty(), "stopping clears its tabs");
    assert_eq!(ws.panes().len(), 1);
    assert!(ws.pane(new_id).is_none());
    assert!(ws.pane(original).is_some());
}

#[test]
fn close_last_pane() {
    let mut ws = workspace("/tmp");
    assert!(ws.close_pane(ws.active_pane_id(), true).is_none());
}

#[test]
fn close_without_stopping_and_restore_at_slot() {
    let mut ws = workspace("/tmp");
    let root = ws.active_pane_id();
    let other = ws.split_pane(root, SplitDirection::Vertical, None, false).unwrap();
    let before = ws.split_tree().clone();
    let slot = ws.split_tree().slot(other).unwrap();
    let pane = ws.close_pane(other, false).unwrap();
    assert_eq!(pane.tabs().len(), 1, "kept running");
    ws.restore_pane_at(pane, &slot);
    assert_eq!(*ws.split_tree(), before);
    assert_eq!(ws.active_pane_id(), other);
}

#[test]
fn stop_all() {
    let mut ws = workspace("/tmp");
    ws.split_pane(ws.active_pane_id(), SplitDirection::Vertical, None, false);
    ws.stop_all();
    assert!(ws.panes().is_empty());
}

#[test]
fn resolved_color_preset() {
    let mut ws = workspace("/tmp");
    assert!(ws.resolved_color().is_none());
    ws.color = WorkspaceColor::Blue;
    assert_eq!(ws.resolved_color(), Rgb::of(WorkspaceColor::Blue));
    assert!(ws.resolved_color().is_some());
}

#[test]
fn resolved_color_custom_overrides_preset() {
    let mut ws = workspace("/tmp");
    ws.color = WorkspaceColor::Blue;
    ws.custom_color = Some(Rgb::new(1.0, 0.0, 0.0));
    assert_eq!(ws.resolved_color(), Some(Rgb::new(1.0, 0.0, 0.0)));
}

#[test]
fn resolved_color_custom_alone() {
    let mut ws = workspace("/tmp");
    ws.custom_color = Some(Rgb::new(0.5, 0.5, 0.5));
    assert_eq!(ws.resolved_color(), Some(Rgb::new(0.5, 0.5, 0.5)));
}

#[test]
fn resolved_color_clear_custom() {
    let mut ws = workspace("/tmp");
    ws.custom_color = Some(Rgb::new(1.0, 0.0, 0.0));
    ws.custom_color = None;
    ws.color = WorkspaceColor::Green;
    assert_eq!(ws.resolved_color(), Rgb::of(WorkspaceColor::Green));
}

#[test]
fn normalize_restores_fallback_tab_for_empty_leaf_pane() {
    let mut ws = workspace("/tmp");
    let second = ws.split_pane(ws.active_pane_id(), SplitDirection::Horizontal, None, false).unwrap();
    ws.pane_mut(second).unwrap().extract_tab(0);
    assert!(ws.pane(second).unwrap().tabs().is_empty());
    ws.normalize_pane_state();
    let pane = ws.pane(second).unwrap();
    assert_eq!(pane.tabs().len(), 1);
    assert_eq!(pane.active_tab().unwrap().working_directory(), "/tmp");
}

#[test]
fn normalize_recreates_missing_leaf_pane() {
    let (root, second) = (Id::new(), Id::new());
    let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(root), SplitTree::Leaf(second), 0.5);
    let mut ws = Workspace::restored("/tmp", Id::new(), tree, root);
    let mut root_pane = Pane::new(root);
    root_pane.add_tab("/tmp/root", None);
    assert!(ws.restore_pane(root_pane));
    ws.normalize_pane_state();
    assert_eq!(ws.panes().len(), 2);
    let pane = ws.pane(second).unwrap();
    assert_eq!(pane.tabs().len(), 1);
    assert_eq!(pane.active_tab().unwrap().working_directory(), "/tmp");
}

#[test]
fn normalize_fixes_empty_tree_and_foreign_active_pane() {
    let mut ws = Workspace::restored("/tmp", Id::new(), SplitTree::Leaf(Id::new()), Id::new());
    ws.normalize_pane_state();
    assert_eq!(ws.split_tree().leaf_ids(), vec![ws.active_pane_id()]);
    assert_eq!(ws.total_tab_count(), 1);
}

#[test]
fn restore_pane_rejects_pane_outside_split_tree() {
    let mut ws = workspace("/tmp");
    let foreign_id = Id::new();
    let mut foreign = Pane::new(foreign_id);
    foreign.add_tab("/tmp/foreign", None);
    assert!(!ws.restore_pane(foreign));
    assert!(ws.pane(foreign_id).is_none());
    assert_eq!(ws.panes().len(), 1);
    assert_eq!(ws.split_tree().leaf_ids(), vec![ws.active_pane_id()]);
}

#[test]
fn zoom_rules() {
    let mut ws = workspace("/tmp");
    let root = ws.active_pane_id();
    ws.set_zoomed_pane_id(Some(root));
    assert_eq!(ws.zoomed_pane_id(), None, "one pane: nothing to zoom");
    let other = ws.split_pane(root, SplitDirection::Horizontal, None, false).unwrap();
    ws.set_zoomed_pane_id(Some(Id::new()));
    assert_eq!(ws.zoomed_pane_id(), None, "not in the layout");
    ws.set_zoomed_pane_id(Some(other));
    assert_eq!(ws.displayed_tree(), SplitTree::Leaf(other));
    ws.equalize_splits();
    assert_eq!(ws.zoomed_pane_id(), Some(other), "ratio change keeps zoom");
    ws.split_pane(root, SplitDirection::Vertical, None, false);
    assert_eq!(ws.zoomed_pane_id(), None, "structure change unzooms");
    assert_eq!(ws.displayed_tree(), *ws.split_tree());
}

#[test]
fn adopt_drops_missing_panes_and_refocuses() {
    let mut ws = workspace("/tmp");
    let root = ws.active_pane_id();
    let fresh = Id::new();
    let mut pane = Pane::new(fresh);
    pane.add_tab("/tmp", None);
    let gone = ws.adopt(SplitTree::Leaf(fresh), vec![pane]);
    assert_eq!(gone, vec![root]);
    assert_eq!(ws.active_pane_id(), fresh);
    assert_eq!(ws.panes().len(), 1);
}

#[test]
fn remap_pane_ids_moves_panes_and_focus() {
    let mut ws = workspace("/tmp");
    let root = ws.active_pane_id();
    let renamed = Id::new();
    ws.remap_pane_ids(&HashMap::from([(root, renamed)]));
    assert_eq!(ws.active_pane_id(), renamed);
    assert_eq!(ws.split_tree().leaf_ids(), vec![renamed]);
    assert_eq!(ws.pane(renamed).unwrap().id, renamed);
    assert!(ws.pane(root).is_none());
}

#[test]
fn unique_pane_ids_across_workspaces() {
    let mut first = workspace("/a");
    let shared = first.active_pane_id();
    let mut second = Workspace::restored("/b", Id::new(), SplitTree::Leaf(shared), shared);
    second.normalize_pane_state();
    let mut all = vec![first.clone(), second];
    ensure_unique_pane_ids(&mut all);
    assert_eq!(all[0].active_pane_id(), shared);
    assert_ne!(all[1].active_pane_id(), shared);
    assert_eq!(all[1].split_tree().leaf_ids(), vec![all[1].active_pane_id()]);
    first.stop_all();
}

#[test]
fn active_pane_switches_on_close() {
    let mut ws = workspace("/tmp");
    let first = ws.active_pane_id();
    let second = ws.split_pane(first, SplitDirection::Vertical, None, false).unwrap();
    ws.set_active_pane_id(second);
    ws.close_pane(second, true).unwrap();
    assert_eq!(ws.active_pane_id(), first);
}

#[test]
fn multiple_splits() {
    let mut ws = workspace("/tmp");
    let a = ws.active_pane_id();
    let b = ws.split_pane(a, SplitDirection::Horizontal, None, false).unwrap();
    let c = ws.split_pane(b, SplitDirection::Vertical, None, false).unwrap();
    assert_eq!(ws.split_tree().leaf_ids(), vec![a, b, c]);
    assert_eq!(ws.panes().len(), 3);
}

#[test]
fn split_tree_after_closing_pane() {
    let mut ws = workspace("/tmp");
    let a = ws.active_pane_id();
    let b = ws.split_pane(a, SplitDirection::Horizontal, None, false).unwrap();
    ws.close_pane(b, true);
    assert_eq!(*ws.split_tree(), SplitTree::Leaf(a));
}

#[test]
fn close_pane_focuses_closest_sibling() {
    // id1 | (id2 / id3): closing id2 focuses id3, not id1.
    let mut ws = workspace("/tmp");
    let id1 = ws.active_pane_id();
    let id2 = ws.split_pane(id1, SplitDirection::Horizontal, None, false).unwrap();
    let id3 = ws.split_pane(id2, SplitDirection::Vertical, None, false).unwrap();
    ws.set_active_pane_id(id2);
    assert!(ws.close_pane(id2, true).is_some());
    assert_eq!(ws.active_pane_id(), id3);
}

#[test]
fn close_pane_focuses_sibling_in_simple_split() {
    let mut ws = workspace("/tmp");
    let id1 = ws.active_pane_id();
    let id2 = ws.split_pane(id1, SplitDirection::Horizontal, None, false).unwrap();
    ws.set_active_pane_id(id1);
    assert!(ws.close_pane(id1, true).is_some());
    assert_eq!(ws.active_pane_id(), id2);
}

#[test]
fn close_pane_prefers_focus_history() {
    let mut ws = workspace("/tmp");
    let id1 = ws.active_pane_id();
    let id2 = ws.split_pane(id1, SplitDirection::Horizontal, None, false).unwrap();
    let id3 = ws.split_pane(id2, SplitDirection::Vertical, None, false).unwrap();
    ws.set_active_pane_id(id3);
    ws.set_active_pane_id(id1);
    ws.set_active_pane_id(id2);
    ws.close_pane(id2, true);
    assert_eq!(ws.active_pane_id(), id1, "last focused wins over sibling {id3}");
}

#[test]
fn focus_history_is_capped_and_unique() {
    let mut ws = workspace("/tmp");
    let root = ws.active_pane_id();
    for _ in 0..40 {
        ws.set_active_pane_id(Id::new());
    }
    ws.set_active_pane_id(root);
    ws.set_active_pane_id(Id::new());
    ws.set_active_pane_id(root);
    assert_eq!(ws.focus_history().len(), FOCUS_HISTORY_LIMIT);
    assert_eq!(ws.focus_history().iter().filter(|id| **id == root).count(), 1);
    assert_eq!(ws.focus_history().last(), Some(&root));
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Position {
    Left,
    Right,
}

impl TryFrom<i64> for Position {
    type Error = ();
    fn try_from(raw: i64) -> Result<Self, ()> {
        match raw {
            0 => Ok(Self::Left),
            1 => Ok(Self::Right),
            _ => Err(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Overflow {
    Scroll,
    Wrap,
    Vertical,
}

impl TryFrom<i64> for Overflow {
    type Error = ();
    fn try_from(raw: i64) -> Result<Self, ()> {
        match raw {
            0 => Ok(Self::Scroll),
            1 => Ok(Self::Wrap),
            2 => Ok(Self::Vertical),
            _ => Err(()),
        }
    }
}

#[test]
fn settings_round_trip_and_empty() {
    assert!(WorkspaceSettings::default().is_empty());
    assert!(serde_json::from_str::<WorkspaceSettings>("{}").unwrap().is_empty());
    assert_eq!(serde_json::to_string(&WorkspaceSettings::default()).unwrap(), "{}");

    let settings = WorkspaceSettings {
        default_profile: Some("prod".into()),
        sidebar_default_tab: Some("git-panel".into()),
        sidebar_position: Some(0),
        tab_overflow_mode: Some(2),
        status_bar_hidden_segments: Some(vec!["time".into()]),
        ..Default::default()
    };
    assert!(!settings.is_empty());
    let json = serde_json::to_string(&settings).unwrap();
    assert!(json.contains("\"defaultProfile\":\"prod\""));
    assert!(json.contains("\"statusBarHiddenSegments\":[\"time\"]"));
    assert_eq!(serde_json::from_str::<WorkspaceSettings>(&json).unwrap(), settings);
}

#[test]
fn effective_settings_prefer_workspace_values() {
    let inherited = EffectiveSettings::resolve(Some(&WorkspaceSettings::default()), Position::Right, Overflow::Wrap);
    assert_eq!(inherited.sidebar_position, Position::Right);
    assert_eq!(inherited.tab_overflow_mode, Overflow::Wrap);
    assert_eq!(inherited.status_bar_hidden_segments, None);
    assert_eq!(inherited.sidebar_default_tab, None);
    assert_eq!(inherited, EffectiveSettings::resolve(None, Position::Right, Overflow::Wrap));

    let overridden = EffectiveSettings::resolve(
        Some(&WorkspaceSettings {
            default_profile: Some("prod".into()),
            sidebar_default_tab: Some("git-panel".into()),
            sidebar_position: Some(0),
            tab_overflow_mode: Some(2),
            status_bar_hidden_segments: Some(vec![]),
            ..Default::default()
        }),
        Position::Right,
        Overflow::Wrap,
    );
    assert_eq!(overridden.sidebar_position, Position::Left);
    assert_eq!(overridden.tab_overflow_mode, Overflow::Vertical);
    assert_eq!(overridden.status_bar_hidden_segments, Some(BTreeSet::new()));
    assert_eq!(overridden.sidebar_default_tab.as_deref(), Some("git-panel"));
}

#[test]
fn unknown_raw_values_inherit() {
    let effective = EffectiveSettings::resolve(
        Some(&WorkspaceSettings { sidebar_position: Some(9), tab_overflow_mode: Some(9), ..Default::default() }),
        Position::Left,
        Overflow::Scroll,
    );
    assert_eq!(effective.sidebar_position, Position::Left);
    assert_eq!(effective.tab_overflow_mode, Overflow::Scroll);
}

#[test]
fn set_segment_and_surface_look() {
    let mut settings = WorkspaceSettings::default();
    settings.set_segment("time", true);
    settings.set_segment("ports", true);
    settings.set_segment("time", false);
    assert_eq!(settings.status_bar_hidden_segments, Some(vec!["ports".to_string()]));

    let mut other = settings.clone();
    other.default_profile = Some("prod".into());
    assert!(settings.same_surface_look(&other));
    other.font_size = Some(14.0);
    assert!(!settings.same_surface_look(&other));
}

fn members(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

#[test]
fn create_assign_and_delete_group() {
    let mut list = Vec::new();
    assert!(groups::create(&mut list, "  ", &members(&["a"])).is_none());
    assert!(groups::create(&mut list, "Empty", &[]).is_none());
    let id = groups::create(&mut list, " Client ", &members(&["a"])).unwrap();
    assert!(groups::assign(&mut list, "b", Some(&id)));
    assert_eq!(groups::group_for_member(&list, "a").unwrap().name, "Client");
    assert_eq!(groups::group_for_member(&list, "b").unwrap().id, id);

    assert!(groups::rename(&mut list, &id, "Work"));
    assert!(!groups::rename(&mut list, &id, "  "));
    assert!(groups::set_collapsed(&mut list, &id, true));
    assert!(!groups::set_collapsed(&mut list, &id, true));
    assert_eq!(list[0].name, "Work");
    assert!(list[0].is_collapsed);

    assert!(groups::delete(&mut list, &id));
    assert!(groups::group_for_member(&list, "a").is_none());
}

#[test]
fn assigning_moves_member_between_groups_and_drops_empty_ones() {
    let mut list = Vec::new();
    let first = groups::create(&mut list, "One", &members(&["a"])).unwrap();
    let second = groups::create(&mut list, "Two", &members(&["b"])).unwrap();
    groups::assign(&mut list, "a", Some(&second));
    assert_eq!(groups::group_for_member(&list, "a").unwrap().id, second);
    assert!(!list.iter().any(|group| group.id == first), "One lost its only member");

    groups::assign(&mut list, "a", None);
    assert!(groups::group_for_member(&list, "a").is_none());
    assert!(list.is_empty(), "Two, left with b alone, is no group any more");
}

#[test]
fn a_group_of_one_stays_until_it_shrinks_to_one() {
    let mut list = Vec::new();
    let id = groups::create(&mut list, "Solo", &members(&["a"])).unwrap();
    assert!(groups::rename(&mut list, &id, "Still solo"));
    assert_eq!(list.len(), 1, "made with one member, it stays");
    groups::assign(&mut list, "b", Some(&id));
    groups::assign(&mut list, "c", Some(&id));
    groups::assign(&mut list, "c", None);
    assert_eq!(groups::group_for_member(&list, "b").unwrap().id, id, "two left: still a group");
    groups::assign(&mut list, "b", None);
    assert!(list.is_empty(), "a alone goes back to the top level");
}

#[test]
fn several_groups_coexist() {
    let mut list = Vec::new();
    let one = groups::create(&mut list, "One", &members(&["ws-1", "ws-2"])).unwrap();
    let two = groups::create(&mut list, "Two", &members(&["ws-3", "ws-4"])).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(groups::group_for_member(&list, "ws-2").unwrap().id, one);
    assert_eq!(groups::group_for_member(&list, "ws-3").unwrap().id, two);
    let by_member = groups::group_id_by_member(&list);
    assert_eq!(by_member["ws-1"], one);
    assert_eq!(by_member["ws-4"], two);
}

#[test]
fn remove_workspaces_from_groups() {
    let mut list = Vec::new();
    let id = groups::create(&mut list, "H", &members(&["c", "d", "e"])).unwrap();
    groups::remove_members(&mut list, &members(&["c"]));
    assert!(groups::group_for_member(&list, "c").is_none());
    assert_eq!(groups::group_for_member(&list, "d").unwrap().id, id);
    groups::remove_members(&mut list, &members(&["d"]));
    assert!(list.is_empty(), "e alone is no group");
}

#[test]
fn next_group_name_skips_taken_names() {
    let mut list = Vec::new();
    assert_eq!(groups::next_name(&list), "Group");
    let name = groups::next_name(&list);
    groups::create(&mut list, &name, &members(&["a"])).unwrap();
    assert_eq!(groups::next_name(&list), "Group 2");
    let name = groups::next_name(&list);
    groups::create(&mut list, &name, &members(&["b"])).unwrap();
    assert_eq!(groups::next_name(&list), "Group 3");
}

#[test]
fn group_color_persists() {
    let mut list = Vec::new();
    let id = groups::create(&mut list, "G", &members(&["a"])).unwrap();
    assert_eq!(list[0].color, WorkspaceColor::None);
    assert!(list[0].resolved_color().is_none());
    groups::set_color(&mut list, &id, WorkspaceColor::Purple);
    assert_eq!(list[0].color, WorkspaceColor::Purple);
    assert_eq!(WorkspaceGroup::from_dictionary(&list[0].to_dictionary()).unwrap().color, WorkspaceColor::Purple);

    // A custom color wins over the preset and survives the round-trip.
    groups::set_custom_color(&mut list, &id, Rgb::new(0.2, 0.4, 0.6));
    assert_eq!(list[0].custom_color_hex.as_deref(), Some("#336699"));
    let restored = WorkspaceGroup::from_dictionary(&list[0].to_dictionary()).unwrap();
    assert_eq!(restored.resolved_color().unwrap().hex_string(), "#336699");
    assert_eq!(restored, list[0]);
    // Picking a preset again drops the custom color.
    groups::set_color(&mut list, &id, WorkspaceColor::Green);
    assert!(list[0].custom_color_hex.is_none());
}

#[test]
fn group_dictionary_validation() {
    let group = WorkspaceGroup::new("G", members(&["a"]));
    assert_eq!(group.id, group.id.to_uppercase());
    let mut dict = group.to_dictionary();
    assert_eq!(dict["collapsed"], Value::Bool(false));
    assert!(!dict.contains_key("customColor"));
    dict.insert("customColor".into(), Value::from("#12345"));
    assert!(WorkspaceGroup::from_dictionary(&dict).unwrap().custom_color_hex.is_none());
    dict.remove("name");
    assert!(WorkspaceGroup::from_dictionary(&dict).is_none());
}

#[test]
fn hex_parsing() {
    assert_eq!(Rgb::from_hex(" #FF0000 "), Some(Rgb::new(1.0, 0.0, 0.0)));
    assert_eq!(Rgb::from_hex("00ff00"), Some(Rgb::new(0.0, 1.0, 0.0)));
    assert!(Rgb::from_hex("#GG0000").is_none());
    assert!(Rgb::from_hex("#FFF").is_none());
    assert_eq!(Rgb::new(2.0, -1.0, 0.5).hex_string(), "#FF0080");
}

#[test]
fn group_drop_snaps_to_group_edges() {
    let ranges = [1..3, 4..7];
    // Inside the dragged group or right after it: no move.
    assert_eq!(groups::drop_index(2, 1..3, &ranges, 0), None);
    assert_eq!(groups::drop_index(3, 1..3, &ranges, 0), None);
    // Never splits the other group.
    assert_eq!(groups::drop_index(5, 1..3, &ranges, 0), Some(4));
    assert_eq!(groups::drop_index(6, 1..3, &ranges, 0), Some(7));
    // Stays past pinned workspaces.
    assert_eq!(groups::drop_index(0, 4..7, &ranges, 1), Some(1));
}

#[test]
fn a_focused_viewer_keeps_the_terminal_pane() {
    let mut ws = workspace("/tmp");
    let shell = ws.active_pane_id();
    let viewer = ws.split_pane(shell, SplitDirection::Horizontal, Some("/Users/me"), false).unwrap();
    ws.pane_mut(viewer).unwrap().tab_mut(0).unwrap().set_content_type(crate::content::ContentType::Editor);
    ws.set_active_pane_id(viewer);
    assert_eq!(ws.terminal_pane_id(), shell);
    assert_eq!(ws.active_working_directory(), Some("/tmp"));
    let other = ws.split_pane(shell, SplitDirection::Vertical, Some("/var"), false).unwrap();
    ws.set_active_pane_id(other);
    ws.set_active_pane_id(viewer);
    assert_eq!(ws.terminal_pane_id(), other);
}

#[test]
fn a_focused_panel_pane_sends_new_tabs_to_the_pane_before() {
    let mut ws = workspace("/tmp");
    let shell = ws.active_pane_id();
    let panels = ws.split_pane(shell, SplitDirection::Horizontal, None, false).unwrap();
    let state = crate::pane::TabState::panel(crate::content::PluginViewContentState::panel("git", "Git", "git"), "/");
    let pane = ws.pane_mut(panels).unwrap();
    pane.tab_mut(0).unwrap().state = state;
    ws.set_active_pane_id(panels);
    assert_eq!(ws.tab_pane_id(), shell);
    ws.set_active_pane_id(shell);
    assert_eq!(ws.tab_pane_id(), shell);
}
