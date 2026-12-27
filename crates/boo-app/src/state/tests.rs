use super::*;
use boo_core::session::{QuickTerminalSession, SessionDetachedPane};
use boo_core::workspace::WorkspaceGroup;
use serde_json::json;

/// A tab whose daemon terminal still runs reattaches and is not resumed again; the other resumes.
#[test]
fn adopted_terminals_skip_the_agent_resume() {
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let mut workspace = Workspace::new(&folder, SidebarWorkspaceState::default());
    let pane = workspace.pane_mut(workspace.active_pane_id()).unwrap();
    pane.add_tab(&folder, None);
    let (kept, lost) = (pane.tabs()[0].id, pane.tabs()[1].id);
    state.windows = vec![Window::new(vec![workspace], Some(0))];
    let agent = |id: &str| json!({ "kind": "claude", "sessionID": id });
    state.set_agent_sessions(HashMap::from([(kept, agent("a")), (lost, agent("b"))]));
    crate::pty::set_terminal_id(kept, "term-kept".into());
    crate::pty::set_terminal_id(lost, "term-lost".into());
    let saved = state.snapshot();
    crate::pty::forget_terminal(kept);
    crate::pty::forget_terminal(lost);

    let mut restored = AppState::new(BooPaths::new(std::env::temp_dir()));
    restored.restore(&saved, &|_| true);
    let alive = std::collections::HashSet::from(["term-kept".to_string()]);
    let adopted = restored.adopt_terminals(&alive);
    assert_eq!(adopted.len(), 1);
    assert_eq!(adopted[0].1, "term-kept");
    let resumes = restored.take_pending_resumes();
    assert_eq!(resumes.len(), 1);
    assert_eq!(resumes[0].0["sessionID"], "b");
    assert_ne!(resumes[0].1, adopted[0].0);
    assert!(restored.adopt_terminals(&alive).is_empty(), "matches are taken once");
}

/// Helper links survive a restart on the new tab ids, and a save before the
/// runtime picks them up keeps them.
#[test]
fn crew_links_come_back_on_the_new_tab_ids() {
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let mut workspace = Workspace::new(&folder, SidebarWorkspaceState::default());
    let pane = workspace.pane_mut(workspace.active_pane_id()).unwrap();
    pane.add_tab(&folder, None);
    let (parent, helper) = (pane.tabs()[0].id, pane.tabs()[1].id);
    state.windows = vec![Window::new(vec![workspace], Some(0))];
    state.set_crew_links(HashMap::from([(helper, SessionCrewLink { parent, name: "tests".into() })]));
    let saved = state.snapshot();

    let mut restored = AppState::new(BooPaths::new(std::env::temp_dir()));
    restored.restore(&saved, &|_| true);
    let again = restored.snapshot();
    let workspace = &restored.windows[0].workspaces[0];
    let pane = workspace.pane(workspace.active_pane_id()).unwrap();
    let tabs: Vec<Id> = pane.tabs().iter().map(|tab| tab.id).collect();
    assert_eq!(restored.take_pending_links(), vec![(tabs[1], tabs[0], "tests".to_string())]);
    let kept = &again.all_windows()[0].workspaces[0].panes[0].tabs[1];
    assert_eq!(kept.crew, Some(SessionCrewLink { parent: tabs[0], name: "tests".into() }));
}

/// An older session that splits a group loads in the one top-level
/// order: each group together, a pinned workspace where it was.
#[test]
fn restore_migrates_a_split_group_into_one_run() {
    let base = std::env::temp_dir().to_string_lossy().into_owned();
    let named = |name: &str, pinned: bool| {
        let mut ws = Workspace::new(format!("{base}/{name}"), SidebarWorkspaceState::default());
        ws.is_pinned = pinned;
        ws
    };
    let list = vec![named("a1", false), named("x", false), named("a2", false), named("p", true)];
    let group = WorkspaceGroup::new("A", vec![list[0].id.to_string(), list[2].id.to_string()]);
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    state.settings.set_workspace_groups(&[group]);
    state.windows = vec![Window::new(list, Some(1))];
    let saved = state.snapshot();

    state.restore(&saved, &|_| true);
    let names: Vec<&str> =
        state.windows[0].workspaces.iter().map(|ws| ws.folder_path.rsplit('/').next().unwrap()).collect();
    assert_eq!(names, ["a1", "a2", "x", "p"]);
    assert_eq!(state.windows[0].active_workspace, Some(2), "the shown workspace stays shown");
}

#[test]
fn side_windows_go_from_load_to_save() {
    let side = SideWindows {
        quick_terminal: Some(QuickTerminalSession { tabs: vec!["/tmp".into()], ..Default::default() }),
        detached_panes: vec![SessionDetachedPane {
            pane_id: Id::new(),
            workspace_id: Id::new(),
            frame: None,
            extra: Default::default(),
        }],
    };
    let mut saved = SessionSnapshot::new(0, Vec::new());
    saved.set_side_windows(&side);
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    state.restore(&saved, &|_| true);
    assert_eq!(state.side_windows, side);
    assert_eq!(state.snapshot().side_windows(), side);

    state.side_windows = SideWindows::default();
    let snapshot = state.snapshot();
    assert_eq!((snapshot.quick_terminal, snapshot.detached_panes), (None, None));
}

#[test]
fn recently_closed_items_go_from_load_to_save_unless_expired() {
    use boo_core::closed::ClosedItem;
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    // The setting is pinned on this state's own in-memory settings.
    state.settings.set_keep_closed_minutes(10);
    let ws = Workspace::new("/w", SidebarWorkspaceState::default());
    let tab = ws.pane(ws.active_pane_id()).unwrap().tabs()[0].id;
    let item = ClosedItem::closing_tab(&ws, tab).unwrap();
    let now = closed::now();
    state.closed.push_at(item.clone(), now - 3_600);
    state.closed.push_at(item, now);

    let saved = state.snapshot();
    assert_eq!(saved.recently_closed.as_ref().and_then(Value::as_array).map(Vec::len), Some(1), "the old one expired");
    let mut loaded = AppState::new(BooPaths::new(std::env::temp_dir()));
    loaded.settings.set_keep_closed_minutes(10);
    loaded.restore(&saved, &|_| true);
    assert_eq!(loaded.closed.len(), 1);

    loaded.settings.set_keep_closed_minutes(0);
    assert_eq!(loaded.snapshot().recently_closed, None, "until quit is not saved");
    loaded.restore(&saved, &|_| true);
    assert!(loaded.closed.is_empty(), "nor loaded");
}

#[test]
fn every_window_keeps_its_frame_and_the_key_window() {
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let workspace = || Workspace::new(&folder, SidebarWorkspaceState::default());
    let mut first = Window::new(vec![workspace()], Some(0));
    first.frame = Some([10.0, 20.0, 800.0, 600.0]);
    let mut second = Window::new(vec![workspace(), workspace()], Some(1));
    second.frame = Some([400.0, 300.0, 1000.0, 700.0]);
    second.full_screen = true;
    state.windows = vec![first, second];
    state.active_window = 1;

    let saved = state.snapshot();
    let mut restored = AppState::new(BooPaths::new(std::env::temp_dir()));
    restored.restore(&saved, &|_| true);
    assert_eq!(restored.windows.len(), 2);
    assert_eq!(restored.active_window, 1);
    assert_eq!(restored.windows[0].frame, Some([10.0, 20.0, 800.0, 600.0]));
    assert_eq!(restored.windows[1].frame, Some([400.0, 300.0, 1000.0, 700.0]));
    assert!(restored.windows[1].full_screen && !restored.windows[0].full_screen);
    assert_eq!((restored.windows[1].workspaces.len(), restored.windows[1].active_workspace), (2, Some(1)));
    assert_ne!(restored.windows[0].id, restored.windows[1].id);
}

#[test]
fn closing_a_window_keeps_the_key_window_and_never_the_last() {
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let window = || Window::new(vec![Workspace::new(&folder, SidebarWorkspaceState::default())], Some(0));
    state.windows = vec![window(), window(), window()];
    let ids: Vec<Id> = state.windows.iter().map(|window| window.id).collect();
    state.active_window = 2;
    assert!(state.close_window(ids[0]));
    assert_eq!((state.windows.len(), state.active_window), (2, 1));
    assert_eq!(state.window().map(|window| window.id), Some(ids[2]));
    assert!(state.close_window(ids[2]));
    assert_eq!((state.windows.len(), state.active_window), (1, 0));
    assert!(!state.close_window(ids[1]), "the last window quits instead");
    assert!(!state.close_window(Id::new()));
    assert_eq!(state.windows.len(), 1);
}

#[test]
fn closing_a_window_takes_its_workspaces_out_of_their_groups() {
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let window = |count: usize| {
        let list = (0..count).map(|_| Workspace::new(&folder, SidebarWorkspaceState::default())).collect();
        Window::new(list, Some(0))
    };
    state.windows = vec![window(2), window(2)];
    let ids = |window: &Window| window.workspaces.iter().map(|ws| ws.id.to_string()).collect::<Vec<_>>();
    let (kept, closed) = (ids(&state.windows[0]), ids(&state.windows[1]));
    let mixed = WorkspaceGroup::new("mixed", vec![kept[0].clone(), kept[1].clone(), closed[0].clone()]);
    let gone = WorkspaceGroup::new("gone", vec![closed[1].clone()]);
    state.settings.set_workspace_groups(&[mixed, gone]);

    assert!(state.close_window(state.windows[1].id));
    let groups = state.settings.workspace_groups();
    assert_eq!(groups.len(), 1, "a group left empty goes");
    assert_eq!((groups[0].name.as_str(), &groups[0].members), ("mixed", &kept));

    assert!(!state.close_window(state.windows[0].id));
    assert_eq!(state.settings.workspace_groups()[0].members, kept, "the last window stays, grouped");
}

/// During a remote session the reported folder (OSC 7 or a prompt title) is
/// the remote one; the local folder stays where the shell left it.
#[test]
fn remote_sessions_take_the_reported_folder() {
    let events = crate::events::Events::default();
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let workspace = Workspace::new(&folder, SidebarWorkspaceState::default());
    let tab = workspace.pane(workspace.active_pane_id()).unwrap().tabs()[0].id;
    state.windows = vec![Window::new(vec![workspace], Some(0))];
    let tab_state =
        |state: &mut AppState| state.with_tab(tab, |pane, index| pane.tabs()[index].state.clone()).unwrap().1;

    let session = boo_core::remote::detect_session("ssh", "ssh me@box");
    assert!(state.report_remote_session(tab, session.clone(), &events));
    assert!(!state.report_remote_session(tab, session, &events), "an unchanged session reports nothing");
    assert!(state.report_cwd(tab, "/srv/app", &events));
    state.report_title(tab, "me@box: ~/src", &events);
    let remote = tab_state(&mut state);
    assert_eq!(remote.remote_working_directory.as_deref(), Some("~/src"));
    assert_eq!(remote.working_directory, folder);

    assert!(state.report_remote_session(tab, None, &events));
    assert_eq!(tab_state(&mut state).remote_working_directory, None);
}

/// With detection off in the Files (Remote) settings, an ssh tab stays local
/// and a session it had ends.
#[test]
fn remote_session_detection_can_be_turned_off() {
    use boo_core::remote::{detect_session, DETECT_SETTING, SETTINGS_PLUGIN};
    let events = crate::events::Events::default();
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let workspace = Workspace::new("/work", SidebarWorkspaceState::default());
    let tab = workspace.pane(workspace.active_pane_id()).unwrap().tabs()[0].id;
    state.windows = vec![Window::new(vec![workspace], Some(0))];
    let session = |state: &mut AppState| {
        state.with_tab(tab, |pane, index| pane.tabs()[index].state.remote_session.clone()).unwrap().1
    };

    assert!(state.report_remote_session(tab, detect_session("ssh", "ssh me@box"), &events));
    state.settings.set_plugin_setting(SETTINGS_PLUGIN, DETECT_SETTING, serde_json::json!(false));
    assert!(state.report_remote_session(tab, detect_session("ssh", "ssh me@box"), &events));
    assert_eq!(session(&mut state), None);
}

/// The local shell reports its folder as soon as ssh exits: the tab checks
/// its process first, so the folder is not taken as a remote one.
#[test]
fn a_folder_reported_after_ssh_exits_is_local() {
    use crate::frontend::{Frontend, HeadlessFrontend};
    let events = crate::events::Events::default();
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let workspace = Workspace::new("/work", SidebarWorkspaceState::default());
    let tab = workspace.pane(workspace.active_pane_id()).unwrap().tabs()[0].id;
    state.windows = vec![Window::new(vec![workspace], Some(0))];
    let mut frontend = HeadlessFrontend::new();
    frontend.open_terminal(tab, "/work", None);

    state.report_remote_session(tab, boo_core::remote::detect_session("ssh", "ssh me@box"), &events);
    // The headless frontend has no foreground process: ssh is gone.
    state.recheck_remote_session(tab, &frontend, &events);
    state.report_cwd(tab, "/work/next", &events);
    let tab_state = state.with_tab(tab, |pane, index| pane.tabs()[index].state.clone()).unwrap().1;
    assert_eq!(tab_state.remote_session, None);
    assert_eq!(tab_state.remote_working_directory, None);
    assert_eq!(tab_state.working_directory, "/work/next");
}

/// A workspace's new default profile reaches its tabs on a default
/// profile; a tab with a profile picked by hand keeps it.
#[test]
fn a_workspace_default_profile_reaches_its_default_tabs() {
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    state.profiles = vec![
        boo_core::profile::Profile { name: "work".into(), ..Default::default() },
        boo_core::profile::Profile { name: "mine".into(), ..Default::default() },
    ];
    let mut workspace = Workspace::new(&folder, SidebarWorkspaceState::default());
    let id = workspace.id;
    let pane = workspace.pane_mut(workspace.active_pane_id()).unwrap();
    pane.add_tab(&folder, None);
    pane.set_profile(1, Some("mine".into()), Some("mine".into()), Some(boo_core::pane::ProfileSource::Manual));
    state.windows = vec![Window::new(vec![workspace], Some(0))];

    let settings =
        boo_core::workspace::WorkspaceSettings { default_profile: Some("work".into()), ..Default::default() };
    assert!(state.set_workspace_settings(id, settings.clone()));
    assert!(!state.set_workspace_settings(id, settings), "unchanged settings change nothing");
    let ws = &state.windows[0].workspaces[0];
    let tabs = ws.panes().values().next().unwrap().tabs();
    assert_eq!(tabs[0].state.profile.as_deref(), Some("work"));
    assert_eq!(tabs[1].state.profile.as_deref(), Some("mine"));
}

#[test]
fn a_workspace_takes_a_base_folder_only_when_it_is_one() {
    let home = std::env::temp_dir();
    let mut state = AppState::new(BooPaths::new(home.clone()));
    let workspace = Workspace::new("/", SidebarWorkspaceState::default());
    let id = workspace.id;
    state.windows.push(Window::new(vec![workspace], Some(0)));
    assert!(!state.set_workspace_folder(id, "~/boo-no-such-folder"));
    assert!(!state.set_workspace_folder(id, "  "));
    assert!(state.set_workspace_folder(id, "~"));
    assert_eq!(state.windows[0].workspaces[0].folder_path, home.to_string_lossy());
    assert!(!state.set_workspace_folder(id, "~"));
}

/// Autosave writes the session only when it changed since it was last written.
#[test]
fn autosave_writes_only_a_changed_session() {
    let dir = std::env::temp_dir().join(format!("boo-autosave-{}", Id::new()));
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let mut state = AppState::new(BooPaths::new(dir.clone()));
    state.session_file = dir.join("session.json");
    state.writable = true;
    state.windows = vec![Window::new(vec![Workspace::new(&folder, SidebarWorkspaceState::default())], Some(0))];

    assert!(state.save_if_changed().unwrap());
    assert!(state.session_file.is_file());
    assert!(!state.save_if_changed().unwrap());

    let workspace = &mut state.windows[0].workspaces[0];
    let pane = workspace.active_pane_id();
    workspace.pane_mut(pane).unwrap().add_tab(&folder, None);
    assert!(state.save_if_changed().unwrap());
    assert!(!state.save_if_changed().unwrap());
    // A save at quit always writes.
    assert!(state.save().unwrap());

    state.writable = false;
    assert!(!state.save_if_changed().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A crew board survives a restart on the new tab ids, and a save before the
/// runtime picks it up keeps it.
#[test]
fn boards_come_back_on_the_new_tab_ids() {
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let mut workspace = Workspace::new(&folder, SidebarWorkspaceState::default());
    let pane = workspace.pane_mut(workspace.active_pane_id()).unwrap();
    pane.add_tab(&folder, None);
    let (lead, member) = (pane.tabs()[0].id, pane.tabs()[1].id);
    state.windows = vec![Window::new(vec![workspace], Some(0))];
    let mut boards = Boards::default();
    let handle = |_: Id| String::new();
    boards.handle_command(json!({ "op": "add", "title": "tests" }).as_object().unwrap(), lead, lead, "lead", &handle);
    boards.handle_command(json!({ "op": "done", "id": 1 }).as_object().unwrap(), lead, member, "lead", &handle);
    state.set_boards(boards.to_session());
    let saved = state.snapshot();

    let mut restored = AppState::new(BooPaths::new(std::env::temp_dir()));
    restored.restore(&saved, &|_| true);
    let again = restored.snapshot();
    let workspace = &restored.windows[0].workspaces[0];
    let pane = workspace.pane(workspace.active_pane_id()).unwrap();
    let tabs: Vec<Id> = pane.tabs().iter().map(|tab| tab.id).collect();
    let pending = restored.take_pending_boards().unwrap();
    assert_eq!(pending[0]["lead"], json!(tabs[0]));
    assert_eq!(pending[0]["cards"][0]["member"], json!(tabs[1]));
    assert_eq!(again.boards, Some(pending));
}

fn two_workspaces() -> (AppState, Id, Id) {
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
    let first = Workspace::new(&folder, SidebarWorkspaceState::default());
    let second = Workspace::new(&folder, SidebarWorkspaceState::default());
    let (id, tab) = (first.id, first.pane(first.active_pane_id()).unwrap().tabs()[0].id);
    state.windows = vec![Window::new(vec![first, second], Some(1))];
    (state, id, tab)
}

/// A shell that ends by itself never takes its workspace along: at logout
/// every shell ends before the last save.
#[test]
fn an_exited_last_shell_keeps_its_workspace() {
    let (mut state, id, tab) = two_workspaces();
    let group = state.settings.create_workspace_group("Tools", &[id.to_string()]);
    assert!(state.shell_exited(tab));
    let kept = &state.windows[0].workspaces[0];
    assert_eq!((state.windows[0].workspaces.len(), kept.id, kept.total_tab_count()), (2, id, 1));
    assert_eq!(state.windows[0].active_workspace, Some(1));
    assert!(state.locate_tab(tab).is_none(), "the tab is a fresh one");
    assert!(state.recent.is_empty());
    assert_eq!(state.settings.workspace_group_for_member(&id.to_string()).map(|g| g.id), group);
    assert!(!state.shell_exited(tab), "it is gone");
}

/// A replacement whose shell ends at once waits before it starts another.
#[test]
fn a_shell_that_keeps_ending_is_held_back() {
    let (mut state, _, tab) = two_workspaces();
    let only_tab = |state: &AppState| {
        let ws = &state.windows[0].workspaces[0];
        ws.pane(ws.active_pane_id()).unwrap().tabs()[0].id
    };
    state.shell_exited(tab);
    let second = only_tab(&state);
    assert!(!state.is_held_back(second));
    state.shell_exited(second);
    let third = only_tab(&state);
    assert!(state.is_held_back(third));

    state.windows[0].active_workspace = Some(0);
    let mut frontend = crate::frontend::HeadlessFrontend::new();
    crate::control::sync_terminals(&mut state, &mut frontend);
    assert!(!crate::frontend::Frontend::has_terminal(&frontend, third));
    state.replacements.insert(third, Instant::now());
    crate::control::sync_terminals(&mut state, &mut frontend);
    assert!(crate::frontend::Frontend::has_terminal(&frontend, third));
}

/// Closing the last tab closes the workspace, which Open Recent keeps.
#[test]
fn a_closed_last_tab_puts_the_workspace_in_open_recent() {
    let (mut state, id, tab) = two_workspaces();
    state.settings.create_workspace_group("Tools", &[id.to_string()]);
    assert!(state.close_tab(tab));
    assert_eq!(state.windows[0].workspaces.len(), 1);
    assert_eq!(state.windows[0].active_workspace, Some(0));
    assert_eq!(state.recent.len(), 1);
    assert!(state.settings.workspace_group_for_member(&id.to_string()).is_none());
}

/// The first removal of a run keeps the session file from before it.
#[test]
fn a_removed_workspace_leaves_a_session_backup() {
    let dir = std::env::temp_dir().join(format!("boo-backup-{}", Id::new()));
    let (mut state, id, tab) = two_workspaces();
    state.session_file = dir.join("session.json");
    state.writable = true;
    let backup = dir.join("session.json.bak");
    state.save().unwrap();
    assert!(!backup.exists());

    state.close_tab(tab);
    state.save_if_changed().unwrap();
    let kept = |path: &Path| session::load(path).unwrap().all_windows()[0].workspaces.iter().any(|ws| ws.id == id);
    assert!(kept(&backup));
    assert!(!kept(&state.session_file));

    // A later removal does not replace it.
    state.windows[0].workspaces = vec![Workspace::new("/", SidebarWorkspaceState::default())];
    state.save().unwrap();
    assert!(kept(&backup));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A session that cannot be read is set aside, not overwritten; a read-only
/// run leaves it alone.
#[test]
fn an_unreadable_session_is_set_aside() {
    let dir = std::env::temp_dir().join(format!("boo-unreadable-{}", Id::new()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("session.json");
    std::fs::write(&file, "{").unwrap();
    let aside = dir.join("session.json.unreadable");
    let mut options = LoadOptions { save: false, session_file: Some(file.clone()) };
    AppState::load(BooPaths::new(dir.clone()), &options);
    assert!(file.exists() && !aside.exists());

    options.save = true;
    let mut state = AppState::load(BooPaths::new(dir.clone()), &options);
    state.save().unwrap();
    assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{");
    assert!(session::load(&file).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}
