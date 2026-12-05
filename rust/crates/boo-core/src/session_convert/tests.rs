use super::*;
use crate::content::{BrowserContentState, EditorContentState, MarkdownPreviewContentState, PluginViewContentState};
use crate::{SplitDirection, SplitTree};
use std::path::Path;

/// Restores with only `/tmp`, `/a`, `/b` and `files` present.
fn restore_with(window: &SessionWindow, files: &[&str]) -> Restored {
    let exists = |path: &str| ["/tmp", "/a", "/b"].contains(&path) || files.contains(&path);
    workspaces_from_window(
        window,
        &RestoreOptions { exists: &exists, default_sidebar: SidebarWorkspaceState::default() },
    )
}

fn restore(window: &SessionWindow) -> Restored {
    restore_with(window, &[])
}

/// Save then restore, through JSON like the real file.
fn round_trip(workspaces: &mut [Workspace], active: Option<usize>) -> (SessionWindow, Restored) {
    let window = build_window(workspaces, active, &HashMap::new());
    let json = serde_json::to_string(&window).unwrap();
    let window: SessionWindow = serde_json::from_str(&json).unwrap();
    let restored = restore(&window);
    (window, restored)
}

fn workspace(folder: &str) -> Workspace {
    Workspace::new(folder, SidebarWorkspaceState::default())
}

fn session_workspace(id: Id, folder: &str, pane: Id, tabs: Vec<SessionTab>) -> SessionWorkspace {
    SessionWorkspace {
        id,
        folder_path: folder.into(),
        custom_name: None,
        color: "none".into(),
        custom_color_red: None,
        custom_color_green: None,
        custom_color_blue: None,
        is_pinned: false,
        split_tree: SplitTree::Leaf(pane),
        panes: vec![SessionPane { id: pane, tabs, active_tab_index: 0, groups: None, extra: Map::new() }],
        active_pane_id: pane,
        sidebar_is_visible: None,
        sidebar_width: None,
        settings: None,
        extra: Map::new(),
    }
}

fn terminal_tab(cwd: &str) -> SessionTab {
    let state = ContentState::Terminal(TerminalContentState { working_directory: cwd.into(), ..Default::default() });
    SessionTab { content_state: Some(state.to_value()), ..Default::default() }
}

fn active_pane(workspace: &Workspace) -> &Pane {
    workspace.pane(workspace.active_pane_id()).unwrap()
}

#[test]
fn restore_preserves_metadata() {
    let mut ws = workspace("/tmp");
    ws.custom_name = Some("Restored".into());
    ws.color = WorkspaceColor::Green;
    let (_, restored) = round_trip(&mut [ws], Some(0));
    assert_eq!(restored.workspaces.len(), 1);
    let ws = &restored.workspaces[0];
    assert_eq!(ws.custom_name.as_deref(), Some("Restored"));
    assert_eq!(ws.color, WorkspaceColor::Green);
    assert!(!ws.is_pinned);
}

#[test]
fn restore_skips_missing_folder_path() {
    let (window, restored) = round_trip(&mut [workspace("/nonexistent/path")], Some(0));
    assert!(restored.workspaces.is_empty());
    assert!(!has_restorable_workspace(&window, &|path| path == "/tmp"));
    assert!(has_restorable_workspace(&window, &|path| path == "/nonexistent/path"));
}

fn three_workspace_window(ids: [Id; 3]) -> SessionWindow {
    SessionWindow::new(2, ids.iter().map(|id| session_workspace(*id, "/tmp", Id::new(), vec![])).collect())
}

#[test]
fn resolved_active_index_matches_by_id() {
    let ids = [Id::new(), Id::new(), Id::new()];
    let window = three_workspace_window(ids);
    assert_eq!(resolved_active_index(&window, &ids), 2);
}

#[test]
fn resolved_active_index_adjusts_when_earlier_workspace_dropped() {
    let [a, b, c] = [Id::new(), Id::new(), Id::new()];
    let window = three_workspace_window([a, b, c]);
    assert_eq!(resolved_active_index(&window, &[b, c]), 1);
}

#[test]
fn resolved_active_index_falls_back_when_active_workspace_dropped() {
    let [a, b, c] = [Id::new(), Id::new(), Id::new()];
    let window = three_workspace_window([a, b, c]);
    assert_eq!(resolved_active_index(&window, &[a, b]), 1);
}

#[test]
fn resolved_active_index_empty_is_zero() {
    assert_eq!(resolved_active_index(&SessionWindow::new(0, vec![]), &[]), 0);
    let mut negative = three_workspace_window([Id::new(), Id::new(), Id::new()]);
    negative.active_workspace_index = -1;
    assert_eq!(resolved_active_index(&negative, &[Id::new()]), 0);
}

#[test]
fn restore_reconstructs_split_tree() {
    let mut ws = workspace("/tmp");
    ws.split_pane(ws.active_pane_id(), SplitDirection::Vertical, None, false);
    let tree = ws.split_tree().clone();
    let (_, restored) = round_trip(&mut [ws], Some(0));
    assert_eq!(*restored.workspaces[0].split_tree(), tree);
    assert_eq!(restored.workspaces[0].panes().len(), 2);
}

#[test]
fn restore_reconstructs_tabs() {
    let mut ws = workspace("/tmp");
    ws.pane_mut(ws.active_pane_id()).unwrap().add_tab("/tmp/bar", Some("bar"));
    let (_, restored) = round_trip(&mut [ws], Some(0));
    let pane = active_pane(&restored.workspaces[0]);
    assert_eq!(pane.tabs().len(), 2);
    assert!(pane.tabs().iter().any(|tab| tab.working_directory() == "/tmp/bar"));
}

#[test]
fn save_and_restore_content_tabs() {
    // Real files, as Swift's test: the default `exists` check is the caller's.
    let dir = std::env::temp_dir();
    let notes = dir.join(format!("boo_test_notes_{}.md", Id::new()));
    let readme = dir.join(format!("boo_test_readme_{}.md", Id::new()));
    std::fs::write(&notes, "").unwrap();
    std::fs::write(&readme, "").unwrap();
    let (notes_path, readme_path) = (notes.to_string_lossy().to_string(), readme.to_string_lossy().to_string());
    let folder = dir.to_string_lossy().trim_end_matches('/').to_string();

    let mut ws = workspace(&folder);
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    let browser = pane.add_tab_of(ContentType::Browser, &folder, Some("Example"));
    pane.update_content_state(
        browser,
        ContentState::Browser(BrowserContentState {
            title: "Example".into(),
            url: "https://example.com/docs".into(),
            ..Default::default()
        }),
        |_| None,
    );
    let editor = pane.add_tab_of(ContentType::Editor, &folder, Some("notes.md"));
    pane.update_content_state(
        editor,
        ContentState::Editor(EditorContentState {
            title: "notes.md".into(),
            file_path: Some(notes_path.clone()),
            is_dirty: true,
            ..Default::default()
        }),
        |_| None,
    );
    let markdown = pane.add_tab_of(ContentType::MarkdownPreview, &folder, Some("README.md"));
    pane.update_content_state(
        markdown,
        ContentState::MarkdownPreview(MarkdownPreviewContentState {
            title: "README.md".into(),
            file_path: readme_path.clone(),
            ..Default::default()
        }),
        |_| None,
    );

    let window = build_window(&mut [ws], Some(0), &HashMap::new());
    let saved = &window.workspaces[0].panes[0].tabs;
    let saved_type =
        |index: usize| ContentState::from_value(saved[index].content_state.as_ref().unwrap()).unwrap().content_type();
    assert_eq!(saved_type(browser), ContentType::Browser);
    assert_eq!(saved_type(editor), ContentType::Editor);
    assert_eq!(saved_type(markdown), ContentType::MarkdownPreview);

    let exists = |path: &str| Path::new(path).exists();
    let options = RestoreOptions { exists: &exists, default_sidebar: SidebarWorkspaceState::default() };
    let restored = workspaces_from_window(&window, &options);
    std::fs::remove_file(&notes).ok();
    std::fs::remove_file(&readme).ok();

    let tabs = active_pane(&restored.workspaces[0]).tabs();
    match &tabs[browser].state.content_state {
        ContentState::Browser(state) => assert_eq!(state.url, "https://example.com/docs"),
        other => panic!("expected browser, got {other:?}"),
    }
    match &tabs[editor].state.content_state {
        ContentState::Editor(state) => {
            assert_eq!(state.file_path.as_deref(), Some(notes_path.as_str()));
            assert!(state.is_dirty);
        }
        other => panic!("expected editor, got {other:?}"),
    }
    match &tabs[markdown].state.content_state {
        ContentState::MarkdownPreview(state) => assert_eq!(state.file_path, readme_path),
        other => panic!("expected markdown preview, got {other:?}"),
    }
    assert_eq!(tabs[editor].working_directory(), folder, "file tabs work in the file's folder");
}

#[test]
fn missing_file_path_falls_back_to_terminal() {
    let mut ws = workspace("/tmp");
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    let editor = pane.add_tab_of(ContentType::Editor, "/tmp", Some("gone.swift"));
    pane.update_content_state(
        editor,
        ContentState::Editor(EditorContentState {
            title: "gone.swift".into(),
            file_path: Some("/nonexistent/path/gone.swift".into()),
            ..Default::default()
        }),
        |_| None,
    );
    let markdown = pane.add_tab_of(ContentType::MarkdownPreview, "/tmp", Some("gone.md"));
    pane.update_content_state(
        markdown,
        ContentState::MarkdownPreview(MarkdownPreviewContentState {
            title: "gone.md".into(),
            file_path: "/nonexistent/path/gone.md".into(),
            ..Default::default()
        }),
        |_| None,
    );
    let (_, restored) = round_trip(&mut [ws], Some(0));
    let tabs = active_pane(&restored.workspaces[0]).tabs();
    assert_eq!(tabs[editor].content_type(), ContentType::Terminal);
    assert_eq!(tabs[markdown].content_type(), ContentType::Terminal);
    assert_eq!(tabs[editor].working_directory(), "/tmp");
}

#[test]
fn plugin_views_are_not_persisted() {
    let mut ws = workspace("/tmp");
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    let plugin = pane.add_tab_of(ContentType::PluginView, "/tmp", None);
    pane.update_content_state(plugin, ContentState::PluginView(PluginViewContentState::default()), |_| None);
    let (window, restored) = round_trip(&mut [ws], Some(0));
    assert!(window.workspaces[0].panes[0].tabs[plugin].content_state.is_none());
    assert_eq!(active_pane(&restored.workspaces[0]).tabs()[plugin].content_type(), ContentType::Terminal);
}

#[test]
fn restore_drops_non_positive_sidebar_width() {
    let pane = Id::new();
    let mut saved = session_workspace(Id::new(), "/tmp", pane, vec![terminal_tab("/tmp")]);
    saved.custom_name = Some("Zero".into());
    saved.sidebar_is_visible = Some(true);
    saved.sidebar_width = Some(0.0);
    saved.panes[0].tabs[0].sidebar_width = Some(-5.0);
    saved.panes[0].tabs[0].sidebar_visible = Some(false);
    let exists = |path: &str| path == "/tmp";
    let options = RestoreOptions {
        exists: &exists,
        default_sidebar: SidebarWorkspaceState { is_visible: Some(false), width: Some(250.0) },
    };
    let restored = workspaces_from_window(&SessionWindow::new(0, vec![saved]), &options);
    let ws = &restored.workspaces[0];
    assert_eq!(ws.sidebar_state, SidebarWorkspaceState { is_visible: Some(true), width: Some(250.0) });
    let tab = &active_pane(ws).tabs()[0];
    assert_eq!(tab.state.sidebar_width, None);
    assert_eq!(tab.state.sidebar_visible, Some(false));
}

#[test]
fn restore_remaps_duplicate_pane_ids_across_workspaces() {
    let shared = Id::new();
    let window = SessionWindow::new(
        0,
        vec![
            session_workspace(Id::new(), "/a", shared, vec![terminal_tab("/a")]),
            session_workspace(Id::new(), "/b", shared, vec![terminal_tab("/b")]),
        ],
    );
    let restored = restore(&window);
    let [first, second] = &restored.workspaces[..] else { panic!("expected two workspaces") };
    assert_eq!(first.active_pane_id(), shared);
    assert_ne!(second.active_pane_id(), shared);
    assert_eq!(second.split_tree().leaf_ids(), vec![second.active_pane_id()]);
    assert_eq!(active_pane(second).tabs()[0].working_directory(), "/b");
}

#[test]
fn restore_takes_first_of_repeated_pane_in_one_workspace() {
    let pane = Id::new();
    let mut saved = session_workspace(Id::new(), "/tmp", pane, vec![terminal_tab("/tmp/first")]);
    let mut repeat = saved.panes[0].clone();
    repeat.tabs = vec![terminal_tab("/tmp/second")];
    saved.panes.push(repeat);
    let restored = restore(&SessionWindow::new(0, vec![saved]));
    assert_eq!(active_pane(&restored.workspaces[0]).tabs()[0].working_directory(), "/tmp/first");
}

#[test]
fn restore_preserves_custom_color() {
    let mut ws = workspace("/tmp");
    ws.custom_color = Some(Rgb::new(0.25, 0.5, 0.75));
    let (window, restored) = round_trip(&mut [ws], Some(0));
    assert_eq!(window.workspaces[0].custom_color_green, Some(0.5));
    assert_eq!(restored.workspaces[0].custom_color, Some(Rgb::new(0.25, 0.5, 0.75)));

    let mut partial = window.clone();
    partial.workspaces[0].custom_color_blue = None;
    assert_eq!(restore(&partial).workspaces[0].custom_color, None, "needs all three channels");
}

#[test]
fn restore_multiple_workspaces_preserves_order() {
    let mut list = [workspace("/a"), workspace("/tmp"), workspace("/b")];
    let ids: Vec<Id> = list.iter().map(|ws| ws.id).collect();
    let (_, restored) = round_trip(&mut list, Some(0));
    assert_eq!(restored.workspaces.iter().map(|ws| ws.id).collect::<Vec<_>>(), ids);
}

#[test]
fn restore_sidebar_state_falls_back_to_defaults() {
    let saved = session_workspace(Id::new(), "/tmp", Id::new(), vec![]);
    let exists = |path: &str| path == "/tmp";
    let default_sidebar = SidebarWorkspaceState { is_visible: Some(true), width: Some(300.0) };
    let restored = workspaces_from_window(
        &SessionWindow::new(0, vec![saved]),
        &RestoreOptions { exists: &exists, default_sidebar },
    );
    assert_eq!(restored.workspaces[0].sidebar_state, default_sidebar);
}

#[test]
fn per_workspace_sidebar_width_and_visibility_are_independent() {
    let mut first = workspace("/a");
    first.sidebar_state = SidebarWorkspaceState { is_visible: Some(true), width: Some(200.0) };
    let mut second = workspace("/b");
    second.sidebar_state = SidebarWorkspaceState { is_visible: Some(false), width: Some(320.0) };
    let (_, restored) = round_trip(&mut [first, second], Some(0));
    assert_eq!(
        restored.workspaces[0].sidebar_state,
        SidebarWorkspaceState { is_visible: Some(true), width: Some(200.0) }
    );
    assert_eq!(
        restored.workspaces[1].sidebar_state,
        SidebarWorkspaceState { is_visible: Some(false), width: Some(320.0) }
    );
}

#[test]
fn save_preserves_active_workspace_index() {
    let (window, _) = round_trip(&mut [workspace("/a"), workspace("/b")], Some(1));
    assert_eq!(window.active_workspace_index, 1);
}

#[test]
fn save_skips_tmux_workspaces_and_keeps_active() {
    let mut tmux = workspace("/a");
    tmux.tmux_window_id = Some("@1".into());
    let mut list = [tmux, workspace("/b"), workspace("/tmp")];
    let window = build_window(&mut list, Some(2), &HashMap::new());
    assert_eq!(window.workspaces.len(), 2);
    assert_eq!(window.active_workspace_index, 1, "follows the active workspace");

    let window = build_window(&mut list, Some(0), &HashMap::new());
    assert_eq!(window.active_workspace_index, 0, "active tmux workspace: clamped index");
    let mut only_tmux = [list[0].clone()];
    assert_eq!(build_window(&mut only_tmux, Some(0), &HashMap::new()).active_workspace_index, -1);
    assert_eq!(build_window(&mut [], None, &HashMap::new()).active_workspace_index, -1);
}

#[test]
fn active_tab_index_restored_after_round_trip() {
    let mut ws = workspace("/tmp");
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    pane.add_tab("/tmp", None);
    pane.add_tab("/tmp", None);
    pane.set_active_tab(1);
    let (window, restored) = round_trip(&mut [ws], Some(0));
    assert_eq!(window.workspaces[0].panes[0].active_tab_index, 1);
    assert_eq!(active_pane(&restored.workspaces[0]).active_tab_index(), Some(1));
}

#[test]
fn out_of_range_active_tab_index_is_clamped() {
    let pane = Id::new();
    let mut saved = session_workspace(Id::new(), "/tmp", pane, vec![terminal_tab("/tmp"), terminal_tab("/tmp")]);
    saved.panes[0].active_tab_index = 7;
    let restored = restore(&SessionWindow::new(0, vec![saved.clone()]));
    assert_eq!(active_pane(&restored.workspaces[0]).active_tab_index(), Some(1));
    saved.panes[0].active_tab_index = -3;
    let restored = restore(&SessionWindow::new(0, vec![saved]));
    assert_eq!(active_pane(&restored.workspaces[0]).active_tab_index(), Some(0));
}

#[test]
fn active_pane_id_restored_after_round_trip() {
    let mut ws = workspace("/tmp");
    let second = ws.split_pane(ws.active_pane_id(), SplitDirection::Horizontal, None, false).unwrap();
    ws.set_active_pane_id(second);
    let (_, restored) = round_trip(&mut [ws], Some(0));
    assert_eq!(restored.workspaces[0].active_pane_id(), second);
}

#[test]
fn each_pane_has_its_own_tabs_after_round_trip() {
    let mut ws = workspace("/tmp");
    let first = ws.active_pane_id();
    let second = ws.split_pane(first, SplitDirection::Horizontal, Some("/tmp/two"), false).unwrap();
    ws.pane_mut(first).unwrap().add_tab("/tmp/one", None);
    let (window, restored) = round_trip(&mut [ws], Some(0));
    assert_eq!(window.workspaces[0].panes.iter().map(|pane| pane.id).collect::<Vec<_>>(), vec![first, second]);
    let ws = &restored.workspaces[0];
    let dirs =
        |id: Id| ws.pane(id).unwrap().tabs().iter().map(|tab| tab.working_directory().to_string()).collect::<Vec<_>>();
    assert_eq!(dirs(first), vec!["/tmp", "/tmp/one"]);
    assert_eq!(dirs(second), vec!["/tmp/two"]);
}

#[test]
fn restore_fallback_tab_when_pane_missing() {
    let (root, missing) = (Id::new(), Id::new());
    let mut saved = session_workspace(Id::new(), "/tmp", root, vec![terminal_tab("/tmp/root")]);
    saved.split_tree =
        SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(root), SplitTree::Leaf(missing), 0.5);
    let empty = SessionPane { id: Id::new(), tabs: vec![], active_tab_index: 0, groups: None, extra: Map::new() };
    saved.panes.push(empty);
    let restored = restore(&SessionWindow::new(0, vec![saved]));
    let ws = &restored.workspaces[0];
    assert_eq!(ws.panes().len(), 2);
    let pane = ws.pane(missing).unwrap();
    assert_eq!(pane.tabs().len(), 1);
    assert_eq!(pane.tabs()[0].working_directory(), "/tmp");
    assert_eq!(ws.pane(root).unwrap().tabs()[0].working_directory(), "/tmp/root");
}

#[test]
fn save_normalizes_empty_pane_before_snapshot() {
    let mut ws = workspace("/tmp");
    let root = ws.active_pane_id();
    ws.pane_mut(root).unwrap().extract_tab(0);
    let window = build_window(&mut [ws], Some(0), &HashMap::new());
    assert_eq!(window.workspaces[0].panes[0].tabs.len(), 1);
    assert_eq!(window.workspaces[0].panes[0].active_tab_index, 0);
}

#[test]
fn session_keeps_workspace_settings() {
    let plain = workspace("/tmp");
    let mut custom = workspace("/tmp");
    custom.settings.default_profile = Some("prod".into());
    custom.settings.status_bar_hidden_segments = Some(vec!["time".into()]);
    let expected = custom.settings.clone();
    let window = build_window(&mut [plain, custom], Some(0), &HashMap::new());
    assert!(window.workspaces[0].settings.is_none());
    assert_eq!(
        serde_json::from_value::<WorkspaceSettings>(window.workspaces[1].settings.clone().unwrap()).unwrap(),
        expected
    );
    // A workspace without overrides saves as before, so older sessions decode the same way.
    assert!(!serde_json::to_string(&window.workspaces[0]).unwrap().contains("\"settings\""));

    let restored = restore(&window);
    assert!(restored.workspaces[0].settings.is_empty());
    assert_eq!(restored.workspaces[1].settings, expected);

    let mut broken = window.clone();
    broken.workspaces[1].settings = Some(Value::from("nonsense"));
    assert!(restore(&broken).workspaces[1].settings.is_empty(), "unreadable settings fall back to none");
}

#[test]
fn terminal_extras_round_trip() {
    let mut ws = workspace("/tmp");
    let pane_id = ws.active_pane_id();
    let pane = ws.pane_mut(pane_id).unwrap();
    pane.set_profile(0, Some("prod".into()), Some("prod".into()), None);
    let tab = pane.tab_mut(0).unwrap();
    let tab_id = tab.id;
    tab.state.expanded_plugin_ids.insert("git".into());
    tab.state.user_collapsed_section_ids.insert("files".into());
    tab.state.sidebar_section_heights.insert("git".into(), 120.0);
    tab.state.sidebar_scroll_offsets.insert("git".into(), (1.0, 2.0));
    tab.state.sidebar_section_order.insert("git".into(), vec!["b".into(), "a".into()]);
    tab.state.selected_plugin_tab_id = Some("git".into());
    let agent = serde_json::json!({ "kind": "claude", "sessionId": "s1" });
    let agents = HashMap::from([(tab_id, agent.clone())]);

    let window = build_window(&mut [ws], Some(0), &agents);
    let saved = &window.workspaces[0].panes[0].tabs[0];
    assert_eq!(saved.scrollback_id, Some(tab_id));
    assert_eq!(saved.agent.as_ref(), Some(&agent));
    assert_eq!(saved.profile_override.as_deref(), Some("prod"));
    assert_eq!(saved.sidebar_scroll_offsets.as_ref().unwrap()["git"], vec![1.0, 2.0]);

    let restored = restore(&window);
    let tab = &active_pane(&restored.workspaces[0]).tabs()[0];
    assert_eq!(restored.scrollback, vec![(tab_id, tab.id)]);
    assert_eq!(restored.agents, vec![(agent, tab.id)]);
    assert_eq!(tab.state.profile_override.as_deref(), Some("prod"));
    assert_eq!(tab.state.profile, None, "rules resolve the effective profile later");
    assert!(tab.state.expanded_plugin_ids.contains("git"));
    assert!(tab.state.user_collapsed_section_ids.contains("files"));
    assert_eq!(tab.state.sidebar_section_heights["git"], 120.0);
    assert_eq!(tab.state.sidebar_scroll_offsets["git"], (1.0, 2.0));
    assert_eq!(tab.state.sidebar_section_order["git"], vec!["b", "a"]);
    assert_eq!(tab.state.selected_plugin_tab_id.as_deref(), Some("git"));
}

#[test]
fn non_terminal_tabs_drop_terminal_extras() {
    let mut ws = workspace("/tmp");
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    let browser = pane.add_tab_of(ContentType::Browser, "/tmp", None);
    pane.set_profile(browser, Some("prod".into()), None, None);
    let window = build_window(&mut [ws], Some(0), &HashMap::new());
    let saved = &window.workspaces[0].panes[0].tabs[browser];
    assert_eq!(saved.scrollback_id, None);
    assert_eq!(saved.profile_override, None);
}

#[test]
fn tab_groups_round_trip() {
    let mut ws = workspace("/tmp");
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    pane.add_tab("/tmp", None);
    let group = pane.create_group(&[0, 1]).unwrap();
    let (window, restored) = round_trip(&mut [ws], Some(0));
    let saved = window.workspaces[0].panes[0].groups.as_ref().unwrap();
    assert_eq!(saved[0].id, group);
    let pane = active_pane(&restored.workspaces[0]);
    assert_eq!(pane.groups().len(), 1);
    assert!(pane.tabs().iter().all(|tab| tab.group_id == Some(group)));

    let mut unknown = saved[0].clone();
    unknown.color = "mauve".into();
    assert_eq!(to_tab_group(&unknown).color, WorkspaceColor::Blue);
}

#[test]
fn snapshot_conversion_uses_first_window() {
    let snapshot = build_snapshot(&mut [workspace("/a")], Some(0), &HashMap::new());
    let exists = |path: &str| path == "/a";
    let restored = workspaces_from_snapshot(
        &snapshot,
        &RestoreOptions { exists: &exists, default_sidebar: SidebarWorkspaceState::default() },
    );
    assert_eq!(restored.workspaces.len(), 1);
    assert_eq!(restored.workspaces[0].folder_path, "/a");
}
