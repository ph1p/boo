use super::*;
use crate::paths::BooPaths;

fn state() -> AppState {
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let workspaces = ["/tmp/a", "/tmp/b"].map(|dir| Workspace::new(dir, SidebarWorkspaceState::default()));
    state.windows.push(Window::new(workspaces.into(), Some(0)));
    state
}

/// The active pane of `workspace` and its first tab.
fn first_pane(state: &AppState, workspace: usize) -> (Id, Id) {
    let ws = &state.windows[0].workspaces[workspace];
    (ws.active_pane_id(), ws.pane(ws.active_pane_id()).unwrap().tabs()[0].id)
}

fn message(pane: Option<Id>) -> Message {
    let mut message = Message::new();
    if let Some(pane) = pane {
        message.insert("pane_id".into(), json!(pane.to_string()));
    }
    message
}

#[test]
fn a_moved_tabs_stale_pane_id_becomes_its_current_pane() {
    let mut state = state();
    let (old, tab) = first_pane(&state, 0);
    let (new, _) = first_pane(&state, 1);
    // The shell started in `old`; the tab now lives in `new`.
    assert!(state.move_tab_to_pane(tab, new, Some(0)));
    let rebased = rebase_pane(&state, Some((tab, old)), &message(Some(old)));
    assert_eq!(rebased.str("pane_id"), Some(new.to_string().as_str()));
    // A pane that no longer exists resolves the same way.
    let gone = Id::new();
    let rebased = rebase_pane(&state, Some((tab, gone)), &message(Some(gone)));
    assert_eq!(rebased.str("pane_id"), Some(new.to_string().as_str()));
}

#[test]
fn headless_has_no_shortcuts() {
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let mut frontend = crate::HeadlessFrontend::new();
    let events = crate::events::Events::default();
    let reply = dispatch(&mut state, &mut frontend, &events, "list_shortcuts", &Message::new());
    assert_eq!(reply.get("ok"), Some(&json!(true)));
    assert_eq!(reply.get("shortcuts"), Some(&json!([])));
    assert_eq!(reply.get("headless"), Some(&json!(true)));
}

#[test]
fn auto_direction_splits_the_longer_edge() {
    assert_eq!(fit_direction(Rect::new(0.0, 0.0, 800.0, 600.0)), PaneDirection::Right);
    assert_eq!(fit_direction(Rect::new(0.0, 0.0, 500.0, 500.0)), PaneDirection::Right);
    assert_eq!(fit_direction(Rect::new(0.0, 0.0, 400.0, 900.0)), PaneDirection::Down);
}

#[test]
fn only_the_opener_may_close() {
    let (opener, other) = (Id::new(), Id::new());
    assert!(may_close(opener, Some(opener)));
    assert!(!may_close(other, Some(opener)));
    assert!(!may_close(other, None), "not opened over the socket by anyone");
}

#[test]
fn opened_registry_records_and_forgets() {
    let (pane, tab) = (Id::new(), Id::new());
    record_opened(pane, tab);
    assert_eq!(opened_by(pane), Some(tab));
    forget_opened(pane);
    assert_eq!(opened_by(pane), None);
}

#[test]
fn other_pane_ids_and_unknown_callers_stay() {
    let state = state();
    let (pane, tab) = first_pane(&state, 0);
    let (spawned, explicit) = (Id::new(), Id::new());
    let id = |m: &Message| m.str("pane_id").map(str::to_string);
    let kept = rebase_pane(&state, Some((tab, spawned)), &message(Some(explicit)));
    assert_eq!(id(&kept), Some(explicit.to_string()));
    let in_place = rebase_pane(&state, Some((tab, pane)), &message(Some(pane)));
    assert_eq!(id(&in_place), Some(pane.to_string()));
    let no_caller = rebase_pane(&state, None, &message(Some(spawned)));
    assert_eq!(id(&no_caller), Some(spawned.to_string()));
    let no_pane = rebase_pane(&state, Some((tab, spawned)), &message(None));
    assert!(no_pane.get("pane_id").is_none());
    let lost_tab = rebase_pane(&state, Some((Id::new(), spawned)), &message(Some(spawned)));
    assert_eq!(id(&lost_tab), Some(spawned.to_string()));
}

#[test]
fn focus_cycle_covers_tiled_then_floating_and_skips_minimised() {
    let mut ws = Workspace::new("/tmp/a", SidebarWorkspaceState::default());
    let tiled = ws.active_pane_id();
    let f1 = ws.split_pane(tiled, SplitDirection::Horizontal, None, false).unwrap();
    let f2 = ws.split_pane(tiled, SplitDirection::Vertical, None, false).unwrap();
    let hidden = ws.split_pane(tiled, SplitDirection::Vertical, None, false).unwrap();
    assert!(ws.float_pane(f1) && ws.float_pane(f2) && ws.minimise_pane(hidden));
    let order = focus_cycle_order(&ws);
    assert_eq!(order[0], tiled);
    assert_eq!(order.len(), 3);
    assert!(order.contains(&f1) && order.contains(&f2) && !order.contains(&hidden));
    ws.raise_floating(f1);
    assert_eq!(focus_cycle_order(&ws), order, "raising a pane keeps the cycle order");
    // From the last floating pane the cycle wraps to the tiled ones.
    assert_eq!(order[(2 + 1) % order.len()], tiled);
}

#[test]
fn pane_list_marks_floating_and_minimised_panes() {
    let mut ws = Workspace::new("/tmp/a", SidebarWorkspaceState::default());
    let tiled = ws.active_pane_id();
    let floating = ws.split_pane(tiled, SplitDirection::Horizontal, None, false).unwrap();
    let minimised = ws.split_pane(tiled, SplitDirection::Vertical, None, false).unwrap();
    assert!(ws.float_pane(floating) && ws.minimise_pane(minimised));
    ws.set_floating_rect(floating, FloatRect { x: 0.1, y: 0.2, width: 0.5, height: 0.4 });
    let panes = pane_list(&ws, false);
    let ids: Vec<&str> = panes.iter().map(|pane| pane["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [tiled, floating, minimised].map(|id| id.to_string()));
    let states: Vec<&str> = panes.iter().map(|pane| pane["state"].as_str().unwrap()).collect();
    assert_eq!(states, ["tiled", "floating", "minimised"]);
    assert!(panes[0].get("float_rect").is_none() && panes[2].get("float_rect").is_none());
    assert_eq!(panes[1]["float_rect"], json!({ "x": 0.1, "y": 0.2, "width": 0.5, "height": 0.4 }));
    assert!(panes.iter().all(|pane| !pane["tabs"].as_array().unwrap().is_empty()));
}

#[test]
fn set_theme_accepts_a_saved_custom_theme() {
    let mut state = state();
    let mut custom = themes::import::CustomThemeData::from_theme(themes::find("Boo Dark"));
    custom.name = "Mine".into();
    state.settings.set_custom_themes(vec![custom.to_json()]);
    let mut frontend = crate::HeadlessFrontend::new();
    let events = crate::events::Events::default();
    let mut args = Message::new();
    args.insert("name".into(), json!("Mine"));
    let reply = dispatch(&mut state, &mut frontend, &events, "set_theme", &args);
    assert_eq!(reply.get("ok"), Some(&json!(true)), "{reply:?}");
    assert_eq!(state.settings.theme_name(), "Mine");
    assert!(!state.settings.auto_theme(), "a picked custom theme stays");
    args.insert("name".into(), json!("Nope"));
    let reply = dispatch(&mut state, &mut frontend, &events, "set_theme", &args);
    assert_eq!(reply.get("ok"), Some(&json!(false)));
}
