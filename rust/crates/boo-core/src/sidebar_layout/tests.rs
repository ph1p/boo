use super::*;
use serde_json::json;

fn stack(layout: &SidebarLayout) -> Vec<&str> {
    layout.stack.iter().map(String::as_str).collect()
}

#[test]
fn the_default_is_the_panel_over_the_switcher() {
    let layout = SidebarLayout::default();
    assert_eq!(stack(&layout), [MAIN, SWITCHER]);
    assert_eq!(layout.islands().count(), 0);
}

#[test]
fn a_new_island_lands_under_the_main_group() {
    let mut layout = SidebarLayout::default();
    assert!(layout.insert("tasks", None));
    assert_eq!(stack(&layout), [MAIN, SWITCHER, "tasks"]);
    // With the switcher on top, the island goes right under the panel.
    let mut layout = SidebarLayout { stack: vec![SWITCHER.into(), MAIN.into()], ..SidebarLayout::default() };
    layout.insert("git/branches", None);
    assert_eq!(stack(&layout), [SWITCHER, MAIN, "git/branches"]);
}

#[test]
fn islands_can_sit_between_the_switcher_and_the_panel() {
    let mut layout = SidebarLayout { stack: vec![SWITCHER.into(), MAIN.into()], ..SidebarLayout::default() };
    layout.insert("agents/inbox", Some(1));
    assert_eq!(stack(&layout), [SWITCHER, "agents/inbox", MAIN]);
    // Moving down counts the slot from before the move.
    layout.insert("agents/inbox", Some(3));
    assert_eq!(stack(&layout), [SWITCHER, MAIN, "agents/inbox"]);
    assert!(!layout.insert("agents/inbox", Some(3)), "already there");
}

#[test]
fn a_panel_shows_once_a_plugin_many_times() {
    let mut layout = SidebarLayout::default();
    layout.insert("git/branches", None);
    layout.insert("git/changes", None);
    layout.insert("git", Some(0));
    assert_eq!(stack(&layout), ["git", MAIN, SWITCHER, "git/changes", "git/branches"]);
    layout.insert("git/branches", Some(0));
    assert_eq!(stack(&layout), ["git/branches", "git", MAIN, SWITCHER, "git/changes"]);
    // Saved twice, it loads once: the first.
    let saved = json!({ "stack": [MAIN, SWITCHER, "git/branches", "git", "git/branches", "git"] });
    let layout = SidebarLayout::from_value(&saved).unwrap();
    assert_eq!(stack(&layout), [MAIN, SWITCHER, "git/branches", "git"]);
}

#[test]
fn removing_keeps_the_fixed_entries() {
    let mut layout = SidebarLayout::default();
    layout.insert("git", None);
    layout.set_height("git", 300.0);
    assert!(layout.is_pinned("git"));
    assert!(layout.remove("git"));
    assert!(!layout.is_pinned("git"));
    assert!(layout.heights.is_empty());
    assert!(!layout.remove(MAIN));
    assert!(!layout.remove(SWITCHER));
}

#[test]
fn stored_values_normalize() {
    let layout = SidebarLayout::from_value(&json!({"stack": ["git", "git", ""], "heights": {"gone": 10}})).unwrap();
    assert_eq!(stack(&layout), [MAIN, SWITCHER, "git"]);
    assert!(layout.heights.is_empty());
    let back = SidebarLayout::from_value(&layout.to_value()).unwrap();
    assert_eq!(back, layout);
    assert_eq!(SidebarLayout::from_value(&json!({"switcher": "toolbar"})).unwrap().switcher, SwitcherPlace::Toolbar);
}

#[test]
fn the_switcher_leaves_the_column_on_a_side_or_the_toolbar() {
    let mut layout = SidebarLayout::default();
    layout.insert("tasks", None);
    layout.place_switcher(SwitcherPlace::Left, None);
    assert_eq!(layout.column().collect::<Vec<_>>(), [MAIN, "tasks"]);
    layout.place_switcher(SwitcherPlace::Stack, Some(0));
    assert_eq!(layout.column().collect::<Vec<_>>(), [SWITCHER, MAIN, "tasks"]);
    // Off the stack, a new island goes right under the panel.
    layout.place_switcher(SwitcherPlace::Toolbar, None);
    assert_eq!(layout.default_slot(), 2);
}

#[test]
fn ids_name_their_plugin() {
    assert_eq!(plugin_of("git/branches"), "git");
    assert_eq!(plugin_of("git"), "git");
    assert_eq!(island_id("git", ""), "git");
    assert_eq!(island_id("git", "log"), "git/log");
}

#[test]
fn heights_give_the_main_panel_the_rest() {
    let mut layout = SidebarLayout::default();
    layout.insert("tasks", None);
    layout.set_height("tasks", 200.0);
    let entries = [MAIN, SWITCHER, "tasks"];
    let h = heights(&layout, &entries, 800.0, 36.0, 8.0);
    assert_eq!(h, vec![800.0 - 16.0 - 36.0 - 200.0, 36.0, 200.0]);
    // Too tall: the islands shrink, the panel keeps a third.
    layout.set_height("tasks", 2000.0);
    let h = heights(&layout, &entries, 800.0, 36.0, 8.0);
    assert!((h[0] - (800.0 - 16.0) / 3.0).abs() < 0.01, "{h:?}");
    assert!((h.iter().sum::<f64>() + 16.0 - 800.0).abs() < 0.01);
}

#[test]
fn without_the_main_panel_the_last_island_fills() {
    let mut layout = SidebarLayout::default();
    layout.insert("git", None);
    layout.insert("tasks", None);
    let h = heights(&layout, &["git", "tasks"], 600.0, 36.0, 8.0);
    assert_eq!(h, vec![DEFAULT_HEIGHT, 600.0 - 8.0 - DEFAULT_HEIGHT]);
}

#[test]
fn the_workspace_list_tops_the_stack_and_never_closes() {
    let mut layout = SidebarLayout::default();
    layout.show_workspaces(true);
    assert_eq!(layout.stack, vec![WORKSPACES, MAIN, SWITCHER]);
    assert_eq!(layout.islands().count(), 0);
    assert!(!layout.remove(WORKSPACES));
    layout.retain_islands(|_| false);
    assert!(layout.contains(WORKSPACES));
    // Moved below the panel, it keeps its place when shown again.
    layout.insert(WORKSPACES, Some(2));
    layout.show_workspaces(true);
    assert_eq!(layout.stack, vec![MAIN, WORKSPACES, SWITCHER]);
    layout.show_workspaces(false);
    assert_eq!(layout.stack, vec![MAIN, SWITCHER]);
}

#[test]
fn the_aside_holds_islands_once_and_apart_from_the_stack() {
    let mut layout = SidebarLayout::default();
    layout.insert("git", None);
    assert!(layout.insert_aside("git", None), "out of the stack, into the aside");
    assert_eq!(layout.stack, vec![MAIN, SWITCHER]);
    assert!(layout.insert_aside("git/branches", Some(0)));
    assert_eq!(layout.aside, vec!["git/branches", "git"]);
    // Moved within it: the slot counts from before the move.
    assert!(layout.insert_aside("git/branches", Some(2)));
    assert_eq!(layout.aside, vec!["git", "git/branches"]);
    assert!(!layout.insert_aside("git/branches", Some(2)), "already there");
    assert!(!layout.insert_aside(MAIN, None) && !layout.insert_aside(WORKSPACES, None));
    assert!(layout.contains("git") && layout.is_pinned("git"));
    assert_eq!(layout.islands().collect::<Vec<_>>(), vec!["git", "git/branches"]);

    // Back in the stack, it leaves the aside.
    assert!(layout.insert("git", None));
    assert_eq!(layout.aside, vec!["git/branches"]);
    // The last one out closes it.
    layout.set_height("git/branches", 300.0);
    assert!(layout.remove("git/branches"));
    assert!(layout.aside.is_empty() && !layout.heights.contains_key("git/branches"));
    assert!(!layout.remove("git/branches"));
}

#[test]
fn a_saved_aside_loads_without_the_stacks_entries() {
    let value = serde_json::json!({
        "stack": [MAIN, SWITCHER, "git"],
        "aside": ["git", "", MAIN, "notes", "notes"],
        "asideWidth": 320.0,
    });
    let layout = SidebarLayout::from_value(&value).unwrap();
    assert_eq!(layout.aside, vec!["notes"]);
    assert_eq!(layout.aside_width, Some(320.0));
    // An empty aside is left out of what is saved.
    let saved = SidebarLayout::default().to_value();
    assert!(saved.get("aside").is_none() && saved.get("asideWidth").is_none());
}
