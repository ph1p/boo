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
    let window = build_window(workspaces, active, &TabExtras::default());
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
        floating_panes: Vec::new(),
        minimised_panes: Vec::new(),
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
    let folder = dir.to_string_lossy().trim_end_matches(['/', '\\']).to_string();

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

    let window = build_window(&mut [ws], Some(0), &TabExtras::default());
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
    let window = build_window(&mut list, Some(2), &TabExtras::default());
    assert_eq!(window.workspaces.len(), 2);
    assert_eq!(window.active_workspace_index, 1, "follows the active workspace");

    let window = build_window(&mut list, Some(0), &TabExtras::default());
    assert_eq!(window.active_workspace_index, 0, "active tmux workspace: clamped index");
    let mut only_tmux = [list[0].clone()];
    assert_eq!(build_window(&mut only_tmux, Some(0), &TabExtras::default()).active_workspace_index, -1);
    assert_eq!(build_window(&mut [], None, &TabExtras::default()).active_workspace_index, -1);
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
    let window = build_window(&mut [ws], Some(0), &TabExtras::default());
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
    let window = build_window(&mut [plain, custom], Some(0), &TabExtras::default());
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

    let window = build_window(&mut [ws], Some(0), &TabExtras { agents, ..TabExtras::default() });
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
fn helpers_come_back_nested_under_their_parent() {
    let mut ws = workspace("/tmp");
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    pane.add_tab("/tmp", Some("helper"));
    let ids: Vec<Id> = pane.tabs().iter().map(|tab| tab.id).collect();
    assert!(pane.nest_helper(ids[1], ids[0]));
    let link = SessionCrewLink { parent: ids[0], name: "tests".into() };
    let crews = HashMap::from([(ids[1], link.clone())]);

    let window = build_window(&mut [ws], Some(0), &TabExtras { crews, ..TabExtras::default() });
    let saved = &window.workspaces[0].panes[0].tabs;
    assert_eq!((saved[0].crew_parent, saved[1].crew_parent), (None, Some(ids[0])));
    assert_eq!(saved[1].crew.as_ref(), Some(&link));

    let restored = restore(&window);
    let tabs = active_pane(&restored.workspaces[0]).tabs();
    assert_eq!(tabs[1].crew_parent, Some(tabs[0].id), "nested under the new id");
    assert_eq!(restored.crews, vec![(ids[0], "tests".to_string(), tabs[1].id)]);
}

#[test]
fn non_terminal_tabs_drop_terminal_extras() {
    let mut ws = workspace("/tmp");
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    let browser = pane.add_tab_of(ContentType::Browser, "/tmp", None);
    pane.set_profile(browser, Some("prod".into()), None, None);
    let window = build_window(&mut [ws], Some(0), &TabExtras::default());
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
    let snapshot = build_snapshot(&mut [workspace("/a")], Some(0), &TabExtras::default());
    let exists = |path: &str| path == "/a";
    let restored = workspaces_from_snapshot(
        &snapshot,
        &RestoreOptions { exists: &exists, default_sidebar: SidebarWorkspaceState::default() },
    );
    assert_eq!(restored.workspaces.len(), 1);
    assert_eq!(restored.workspaces[0].folder_path, "/a");
}

#[test]
fn terminal_ids_round_trip_and_old_files_load() {
    let mut ws = workspace("/tmp");
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    let browser = pane.add_tab_of(ContentType::Browser, "/tmp", None);
    let (terminal_tab, browser_tab) = (pane.tabs()[0].id, pane.tabs()[browser].id);
    let terminals = HashMap::from([(terminal_tab, "term-1".to_string()), (browser_tab, "stray".to_string())]);

    let window = build_window(&mut [ws], Some(0), &TabExtras { terminals, ..TabExtras::default() });
    let tabs = &window.workspaces[0].panes[0].tabs;
    assert_eq!(tabs[0].terminal_id.as_deref(), Some("term-1"));
    assert_eq!(tabs[browser].terminal_id, None, "only terminal tabs record one");

    let json = serde_json::to_string(&window).unwrap();
    assert!(json.contains("\"terminalID\":\"term-1\""));
    let window: SessionWindow = serde_json::from_str(&json).unwrap();
    let restored = restore(&window);
    let new_tab = active_pane(&restored.workspaces[0]).tabs()[0].id;
    assert_eq!(restored.terminals, vec![("term-1".to_string(), new_tab)]);

    // Files from before the field, and tabs without a terminal, carry none.
    assert!(!serde_json::to_string(&build_window(&mut [workspace("/tmp")], Some(0), &TabExtras::default()))
        .unwrap()
        .contains("terminalID"));
    assert!(restore(&build_window(&mut [workspace("/tmp")], Some(0), &TabExtras::default())).terminals.is_empty());
}

#[test]
fn remote_hosts_round_trip_and_old_files_load() {
    let mut ws = workspace("/tmp");
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    let remote = pane.add_tab_of(ContentType::Terminal, "/tmp", None);
    let (local_tab, remote_tab) = (pane.tabs()[0].id, pane.tabs()[remote].id);
    let terminals = HashMap::from([(local_tab, "term-1".to_string()), (remote_tab, "term-2".to_string())]);
    let remotes = HashMap::from([(remote_tab, "web".to_string())]);

    let window = build_window(&mut [ws], Some(0), &TabExtras { terminals, remotes, ..TabExtras::default() });
    let tabs = &window.workspaces[0].panes[0].tabs;
    assert_eq!(tabs[0].remote_host, None);
    assert_eq!(tabs[remote].remote_host.as_deref(), Some("web"));

    let json = serde_json::to_string(&window).unwrap();
    assert!(json.contains("\"remoteHost\":\"web\""));
    let window: SessionWindow = serde_json::from_str(&json).unwrap();
    let restored = restore(&window);
    let tabs: Vec<Id> = active_pane(&restored.workspaces[0]).tabs().iter().map(|tab| tab.id).collect();
    // A remote terminal is not one of the local daemon's.
    assert_eq!(restored.terminals, vec![("term-1".to_string(), tabs[0])]);
    assert_eq!(restored.remotes, vec![("web".to_string(), "term-2".to_string(), tabs[remote])]);

    // Files from before the field load, and write no key.
    let old = json.replace(",\"remoteHost\":\"web\"", "");
    assert!(!old.contains("remoteHost"));
    let window: SessionWindow = serde_json::from_str(&old).unwrap();
    assert!(restore(&window).remotes.is_empty());
}

/// `a | b | c` with `b` floating at a known rect (two tabs) and `c` minimised.
fn workspace_with_hidden_panes() -> (Workspace, Id, Id, Id) {
    let mut ws = workspace("/tmp");
    let a = ws.active_pane_id();
    let b = ws.split_pane(a, SplitDirection::Horizontal, None, false).unwrap();
    let c = ws.split_pane(a, SplitDirection::Vertical, None, false).unwrap();
    ws.pane_mut(b).unwrap().add_tab_of(ContentType::Terminal, "/a", None);
    assert!(ws.float_pane(b));
    ws.set_floating_rect(b, FloatRect { x: 0.1, y: 0.2, width: 0.5, height: 0.4 });
    assert!(ws.minimise_pane(c));
    (ws, a, b, c)
}

#[test]
fn floating_and_minimised_panes_round_trip_with_their_tabs() {
    let (mut ws, a, b, c) = workspace_with_hidden_panes();
    let tabs: Vec<Id> = ws.pane(b).unwrap().tabs().iter().map(|tab| tab.id).collect();
    let terminals = HashMap::from([(tabs[1], "term-f".to_string())]);
    let window = build_window(std::slice::from_mut(&mut ws), Some(0), &TabExtras { terminals, ..TabExtras::default() });

    let saved = &window.workspaces[0];
    assert_eq!(saved.panes.len(), 1, "tiled panes only in `panes`");
    assert_eq!(saved.panes[0].id, a);
    assert_eq!(saved.floating_panes.len(), 1);
    assert_eq!(saved.floating_panes[0].pane.id, b);
    assert_eq!(saved.floating_panes[0].pane.tabs.len(), 2);
    assert_eq!(saved.floating_panes[0].rect, SessionFloatRect { x: 0.1, y: 0.2, w: 0.5, h: 0.4 });
    assert_eq!(saved.minimised_panes.len(), 1);
    assert_eq!(saved.minimised_panes[0].pane.id, c);
    assert!(saved.pane(b).is_some() && saved.pane(c).is_some());

    let json = serde_json::to_string(&window).unwrap();
    assert!(json.contains("\"floatingPanes\"") && json.contains("\"minimisedPanes\""));
    let window: SessionWindow = serde_json::from_str(&json).unwrap();
    let restored = restore(&window);
    let ws = &restored.workspaces[0];
    assert_eq!(ws.split_tree().leaf_ids(), vec![a]);
    assert!(ws.is_floating(b) && ws.is_minimised(c));
    assert_eq!(ws.floating_panes()[0].rect, FloatRect { x: 0.1, y: 0.2, width: 0.5, height: 0.4 });
    assert_eq!(ws.pane(b).unwrap().tabs().len(), 2);
    assert_eq!(ws.pane(c).unwrap().tabs().len(), 1);
    let new_tab = ws.pane(b).unwrap().tabs()[1].id;
    assert_eq!(restored.terminals, vec![("term-f".to_string(), new_tab)], "daemon terminal reattaches");
}

#[test]
fn floating_z_order_survives_a_round_trip() {
    let (mut ws, _, b, _) = workspace_with_hidden_panes();
    let a = ws.split_tree().leaf_ids()[0];
    let d = ws.split_pane(a, SplitDirection::Horizontal, None, false).unwrap();
    assert!(ws.float_pane(d));
    ws.raise_floating(b);
    let order: Vec<Id> = ws.floating_panes().iter().map(|f| f.id).collect();
    assert_eq!(order, vec![d, b]);
    let (_, restored) = round_trip(std::slice::from_mut(&mut ws), Some(0));
    let order: Vec<Id> = restored.workspaces[0].floating_panes().iter().map(|f| f.id).collect();
    assert_eq!(order, vec![d, b]);
}

#[test]
fn files_without_hidden_panes_load_and_write_no_keys() {
    let (id, pane) = (Id::new(), Id::new());
    let saved = session_workspace(id, "/tmp", pane, vec![terminal_tab("/tmp")]);
    let json = serde_json::to_string(&saved).unwrap();
    assert!(!json.contains("floatingPanes") && !json.contains("minimisedPanes"));
    let loaded: SessionWorkspace = serde_json::from_str(&json).unwrap();
    assert!(loaded.floating_panes.is_empty() && loaded.minimised_panes.is_empty());
    let window = SessionWindow::new(0, vec![loaded]);
    let restored = restore(&window);
    assert!(restored.workspaces[0].floating_panes().is_empty());
    assert!(restored.workspaces[0].minimised_panes().is_empty());
}

#[test]
fn hidden_pane_reusing_a_tiled_id_is_dropped() {
    let (id, pane) = (Id::new(), Id::new());
    let mut saved = session_workspace(id, "/tmp", pane, vec![terminal_tab("/tmp")]);
    saved.minimised_panes = vec![SessionMinimisedPane {
        pane: SessionPane {
            id: pane,
            tabs: vec![terminal_tab("/tmp")],
            active_tab_index: 0,
            groups: None,
            extra: Map::new(),
        },
        slot: None,
    }];
    let restored = restore(&SessionWindow::new(0, vec![saved]));
    assert!(restored.workspaces[0].minimised_panes().is_empty());
}

/// `a | (b / c)` with `b` floating and `c` minimised, each from its own slot.
fn hidden_from_nested_layout() -> (Workspace, Id, Id, Id) {
    let mut ws = Workspace::new("/tmp", SidebarWorkspaceState::default());
    let a = ws.active_pane_id();
    let b = ws.split_pane(a, SplitDirection::Horizontal, None, false).unwrap();
    let c = ws.split_pane(b, SplitDirection::Vertical, None, false).unwrap();
    for id in [a, b, c] {
        ws.pane_mut(id).unwrap().add_tab_of(ContentType::Terminal, "/a", None);
    }
    (ws, a, b, c)
}

#[test]
fn dock_slots_survive_a_round_trip() {
    let (mut ws, a, b, c) = hidden_from_nested_layout();
    let before = ws.split_tree().clone();
    assert!(ws.float_pane(b));
    assert!(ws.minimise_pane(c));
    let (window, restored) = round_trip(std::slice::from_mut(&mut ws), Some(0));
    let saved = &window.workspaces[0];
    assert!(saved.floating_panes[0].slot.is_some() && saved.minimised_panes[0].slot.is_some());
    let json = serde_json::to_string(&window).unwrap();
    assert!(json.contains("\"slot\"") && json.contains("\"siblings\"") && json.contains("\"before\""));
    let mut ws = restored.workspaces.into_iter().next().unwrap();
    assert_eq!(ws.split_tree().leaf_ids(), vec![a]);
    // Restore in reverse so the original tree comes back exactly.
    assert!(ws.restore_minimised(c));
    assert!(ws.dock_pane(b));
    assert_eq!(*ws.split_tree(), before);
}

#[test]
fn slots_load_from_files_without_them_and_are_not_written_when_absent() {
    let (mut ws, _, b, c) = workspace_with_hidden_panes();
    let window = build_window(std::slice::from_mut(&mut ws), Some(0), &TabExtras::default());
    let mut json: Value = serde_json::to_value(&window).unwrap();
    let workspace = &mut json["workspaces"][0];
    workspace["floatingPanes"][0].as_object_mut().unwrap().remove("slot");
    workspace["minimisedPanes"][0].as_object_mut().unwrap().remove("slot");
    let old: SessionWindow = serde_json::from_value(json).unwrap();
    assert!(old.workspaces[0].floating_panes[0].slot.is_none());
    assert!(old.workspaces[0].minimised_panes[0].slot.is_none());
    let restored = restore(&old);
    assert!(restored.workspaces[0].is_floating(b) && restored.workspaces[0].is_minimised(c));
    let again = serde_json::to_string(&old).unwrap();
    assert!(!again.contains("\"slot\""));
}

#[test]
fn dock_falls_back_beside_the_focused_pane_when_the_sibling_is_gone() {
    let (mut ws, a, b, _) = hidden_from_nested_layout();
    assert!(ws.float_pane(b));
    let (mut window, _) = round_trip(std::slice::from_mut(&mut ws), Some(0));
    let gone = Id::new();
    window.workspaces[0].floating_panes[0].slot.as_mut().unwrap().siblings = vec![gone];
    let mut restored = restore(&window).workspaces.remove(0);
    assert!(restored.dock_pane(b));
    assert!(restored.split_tree().contains(b));
    assert!(restored.split_tree().contains(a));
    assert_eq!(restored.active_pane_id(), b);
}

#[test]
fn panel_tabs_come_back() {
    let mut ws = workspace("/tmp");
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    let panel = pane.add_tab_of(ContentType::PluginView, "/tmp", Some("Git"));
    let state = PluginViewContentState::panel("git", "Git", "branch");
    pane.update_content_state(panel, ContentState::PluginView(state.clone()), |_| None);
    let (_, restored) = round_trip(&mut [ws], Some(0));
    let tab = &active_pane(&restored.workspaces[0]).tabs()[panel];
    assert_eq!(tab.state.content_state, ContentState::PluginView(state));
    assert_eq!(tab.title(), "Git");
}

#[test]
fn program_resumes_round_trip() {
    use crate::program_resume::{ProgramResume, ResumeRecord};
    let mut ws = workspace("/tmp");
    let tab = ws.pane_mut(ws.active_pane_id()).unwrap().tabs()[0].id;
    let record = ResumeRecord {
        pid: 42,
        argv: vec!["nvim".into(), "notes.md".into()],
        cwd: Some("/tmp".into()),
        cwd_reported: true,
        started: 1_700_000_000,
        uid: 501,
        exited: None,
    };
    let resume = ProgramResume { token: "t".repeat(32), record: Some(record) };
    let resumes = HashMap::from([(tab, resume.clone())]);

    let window = build_window(&mut [ws], Some(0), &TabExtras { resumes, ..TabExtras::default() });
    let json = serde_json::to_string(&window).unwrap();
    assert!(json.contains("\"programResume\":{\"token\":"), "{json}");
    let window: SessionWindow = serde_json::from_str(&json).unwrap();
    let restored = restore(&window);
    let new_tab = active_pane(&restored.workspaces[0]).tabs()[0].id;
    assert_eq!(restored.resumes, vec![(resume, new_tab)]);
}

#[test]
fn a_tab_keeps_its_card_weight() {
    let mut ws = workspace("/tmp");
    let pane = ws.pane_mut(ws.active_pane_id()).unwrap();
    pane.tab_mut(0).unwrap().state.card_weight = Some(240.0);
    let (window, restored) = round_trip(&mut [ws], Some(0));
    assert_eq!(window.workspaces[0].panes[0].tabs[0].card_weight, Some(240.0));
    assert_eq!(active_pane(&restored.workspaces[0]).tabs()[0].state.card_weight, Some(240.0));
}
