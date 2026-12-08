use super::*;
fn reason(text: &str) -> String {
    Recipe::parse(text).unwrap_err()
}

#[test]
fn parses_a_split_layout() {
    let recipe = Recipe::parse(
        r#"{ "name": "dev", "folder": "~/code/app",
            "layout": { "split": "right", "ratio": 0.95,
              "a": { "tabs": [{ "command": "pnpm dev" }] },
              "b": { "tabs": [{ "cwd": "./api", "env": { "PORT": "4000", "A": "1" } }] } } }"#,
    )
    .unwrap();
    assert_eq!(recipe.name.as_deref(), Some("dev"));
    let Node::Split { direction, ratio, a, b } = &recipe.layout else { panic!("split") };
    assert_eq!((*direction, *ratio), (Direction::Right, 0.9));
    assert_eq!(**a, Node::Tabs(vec![Tab { command: Some("pnpm dev".into()), ..Tab::default() }]));
    let Node::Tabs(tabs) = &**b else { panic!("tabs") };
    assert_eq!(tabs[0].env.as_ref().unwrap()[0], ("PORT".to_string(), "4000".to_string()));
}

#[test]
fn errors_name_the_place() {
    assert_eq!(reason("nope"), "not JSON");
    assert_eq!(reason("[]"), "expected Dictionary<String, Any>");
    assert_eq!(reason(r#"{"layout": {}}"#), "missing \"folder\"");
    assert_eq!(reason(r#"{"folder": 1, "layout": {}}"#), "folder: expected String");
    assert_eq!(reason(r#"{"folder": "x"}"#), "missing \"layout\"");
    assert_eq!(
        reason(r#"{"folder": "x", "layout": {"split": "right", "a": {}, "b": {"split": "up"}}}"#),
        "layout.b.split: split must be \"right\" or \"down\", not \"up\""
    );
    assert_eq!(reason(r#"{"folder": "x", "layout": {"split": "down", "a": {}}}"#), "layout: missing \"b\"");
    assert_eq!(
        reason(r#"{"folder": "x", "layout": {"split": "down", "ratio": "1"}}"#),
        "layout.ratio: expected Double"
    );
    assert_eq!(reason(r#"{"folder": "x", "layout": {"tabs": {}}}"#), "layout.tabs: expected Array<Any>");
    assert_eq!(
        reason(r#"{"folder": "x", "layout": {"tabs": [{"command": 2}]}}"#),
        "layout.tabs[0].command: expected String"
    );
    assert_eq!(
        reason(r#"{"folder": "x", "layout": {"tabs": [{}, {"env": {"A": 1}}]}}"#),
        "layout.tabs[1].env.A: expected String"
    );
    assert_eq!(
        reason(r#"{"folder": "x", "layout": {"tabs": [3]}}"#),
        "layout.tabs[0]: expected Dictionary<String, Any>"
    );
}

#[test]
fn plans_against_the_folder() {
    let folder = std::env::temp_dir().join(format!("boo-recipe-{}", Id::new()));
    std::fs::create_dir_all(&folder).unwrap();
    let folder_text = folder.to_string_lossy().into_owned();
    let recipe = Recipe {
        name: None,
        folder: folder_text.clone(),
        layout: Node::Split {
            direction: Direction::Down,
            ratio: 0.3,
            a: Box::new(Node::Tabs(vec![])),
            b: Box::new(Node::Tabs(vec![
                Tab { cwd: Some("./api".into()), command: Some(String::new()), ..Tab::default() },
                Tab { env: Some(vec![("A".into(), "1".into())]), ..Tab::default() },
            ])),
        },
        sidebar: None,
    };
    let plan = recipe.plan("/home").unwrap();
    let SplitTree::Split { direction, first, second, ratio } = &plan.tree else { panic!("split") };
    assert_eq!((*direction, *ratio), (SplitDirection::Vertical, 0.3));
    assert_eq!(**first, SplitTree::Leaf(plan.first_pane));
    let SplitTree::Leaf(second) = **second else { panic!("leaf") };
    let first_tabs = &plan.panes[&plan.first_pane];
    assert_eq!(first_tabs.len(), 1);
    assert!(!first_tabs[0].has_launch());
    let tabs = &plan.panes[&second];
    assert_eq!(tabs[0].cwd, folder.join("api").to_string_lossy());
    assert_eq!(tabs[0].command, None);
    assert!(tabs[1].has_launch());

    let missing = Recipe { folder: folder.join("gone").to_string_lossy().into_owned(), ..recipe };
    assert!(matches!(missing.plan("/home"), Err(RecipeError::MissingFolder(_))));
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn lists_and_finds_entries() {
    let dir = std::env::temp_dir().join(format!("boo-recipes-{}", Id::new()));
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["b10.json", "B2.json", "a.json", ".hidden.json", "notes.txt"] {
        std::fs::write(dir.join(file), "{}").unwrap();
    }
    let names: Vec<String> = list(&dir).into_iter().map(|entry| entry.name).collect();
    assert_eq!(names, ["a", "B2", "b10"]);
    assert_eq!(entry("b2", &dir).unwrap().name, "B2");
    let missing = entry("zzz", &dir).unwrap_err();
    assert_eq!(missing.message(None), "No recipe named \"zzz\". Recipes: a, B2, b10.");
    let empty = entry("x", &dir.join("none")).unwrap_err();
    assert_eq!(empty.message(None), "No recipe named \"x\". There are no recipes in ~/.boo/recipes.");
    let invalid = load(&entry("a", &dir).unwrap().path).unwrap_err();
    assert!(invalid.message(None).ends_with("a.json is not a valid recipe: missing \"folder\""));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn saves_a_workspace_layout_round_trip() {
    use crate::workspace::SidebarWorkspaceState;
    let mut ws = Workspace::new("/h/code/app", SidebarWorkspaceState::default());
    let a = ws.active_pane_id();
    let b = ws.split_pane(a, SplitDirection::Vertical, Some("/h/code/app/api"), false).unwrap();
    ws.pane_mut(b).unwrap().add_tab("/tmp", None);
    ws.pane_mut(b).unwrap().add_tab_of(ContentType::Browser, "/h/code/app", None);
    let api = ws.pane(b).unwrap().tabs()[0].id;
    let last = HashMap::from([(api, "cargo run".to_string())]);
    let recipe = Recipe::from_workspace(&ws, Some("dev".into()), "/h", &last);
    assert_eq!(recipe.folder, "~/code/app");
    let Node::Split { direction: Direction::Down, a: first, b: second, .. } = &recipe.layout else {
        panic!("a split: {recipe:?}")
    };
    assert_eq!(**first, Node::Tabs(vec![Tab::default()]));
    let Node::Tabs(tabs) = &**second else { panic!() };
    assert_eq!(tabs.len(), 2, "the browser tab is skipped");
    assert_eq!(tabs[0].cwd.as_deref(), Some("./api"));
    assert_eq!(tabs[0].last_command.as_deref(), Some("cargo run"));
    assert_eq!(tabs[1].cwd.as_deref(), Some("/tmp"));

    let text = serde_json::to_string(&recipe.to_json()).unwrap();
    assert!(text.starts_with(r#"{"folder":"~/code/app","layout":{"a":{"tabs":[{}]},"b":"#), "{text}");
    assert!(text.contains(r#""ratio":0.5,"split":"down""#), "{text}");
    assert_eq!(Recipe::parse(&text).unwrap(), recipe);
}

#[test]
fn ratios_round_to_two_decimals_and_names_make_safe_files() {
    let node = Node::Split {
        direction: Direction::Right,
        ratio: 0.33333,
        a: Box::new(Node::Tabs(Vec::new())),
        b: Box::new(Node::Tabs(Vec::new())),
    };
    assert_eq!(node.to_json()["ratio"], serde_json::json!(0.33));
    assert_eq!(file_name(" a/b:c "), "a-b-c.json");
    assert_eq!(file_name("..hidden"), "hidden.json");
    assert_eq!(file_name(" "), "recipe.json");
    assert_eq!(relative("/h/x", "/h/x", "/h"), None);
    assert_eq!(relative("/h/y", "/h/x", "/h"), Some("~/y".into()));
}

#[test]
fn island_tabs_round_trip_into_a_workspace() {
    use crate::workspace::SidebarWorkspaceState;
    let dir = std::env::temp_dir().join(format!("boo-layout-{}", Id::new()));
    let folder = dir.join("app");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.to_string_lossy().into_owned();
    let mut ws = Workspace::new(folder.clone(), SidebarWorkspaceState::default());
    let a = ws.active_pane_id();
    let b = ws.split_pane(a, SplitDirection::Horizontal, None, false).unwrap();
    let view = ContentState::PluginView(PluginViewContentState::panel("git-panel", "Git", "arrow.branch"));
    let tab = PaneTab::new(TabState::new(view, folder.clone(), "Git"));
    *ws.pane_mut(b).unwrap() = Pane::with_tabs(b, vec![tab], 0);

    let layouts = dir.join("layouts");
    assert!(saved_layout(&layouts, &folder, "/h").is_none(), "nothing saved yet");
    let mut global = SidebarLayout::default();
    global.insert("tasks", None);
    Recipe::save_layout(&ws, Some(global.clone()), true, &layouts, "/h").unwrap();
    let default = saved_layout(&layouts, &folder, "/h").expect("the default applies");
    assert_eq!(default.sidebar.as_ref(), Some(&global), "the sidebar saves with the layout");
    let mut own_sidebar = SidebarLayout::default();
    own_sidebar.insert("git/branches", Some(0));
    ws.sidebar_layout = Some(own_sidebar.clone());
    Recipe::save_layout(&ws, None, false, &layouts, "/h").unwrap();
    let own = saved_layout(&layouts, &folder, "/h").expect("the folder's own wins");
    assert_eq!(own.layout, default.layout, "a folder-less default has no cwd to differ in");
    assert_eq!(own.sidebar.as_ref(), Some(&own_sidebar));
    assert!(layout_path(&layouts, Some(&folder), "/h").exists());

    let (built, launches) = own.plan_at(&folder, "/h").unwrap().workspace();
    assert!(launches.is_empty());
    let panes: Vec<&Pane> = built.split_tree().leaf_ids().iter().filter_map(|id| built.pane(*id)).collect();
    assert_eq!(panes.len(), 2);
    assert_eq!(built.sidebar_layout.as_ref(), Some(&own_sidebar), "the plan carries the sidebar");
    assert_eq!(panes[0].tabs()[0].content_type(), ContentType::Terminal);
    let ContentState::PluginView(island) = &panes[1].tabs()[0].state.content_state else { panic!("an island") };
    assert_eq!(
        (island.panel.as_str(), island.title.as_str(), island.icon_symbol.as_str()),
        ("git-panel", "Git", "arrow.branch")
    );

    assert!(forget_layout(&layouts, Some(&folder), "/h"));
    assert!(forget_layout(&layouts, None, "/h"));
    assert!(!forget_layout(&layouts, None, "/h"), "already gone");
    assert!(saved_layout(&layouts, &folder, "/h").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_writes_the_file() {
    let dir = std::env::temp_dir().join(format!("boo-recipe-save-{}", Id::new()));
    let recipe = Recipe { name: Some("w".into()), folder: "/w".into(), layout: Node::Tabs(Vec::new()), sidebar: None };
    let path = recipe.save("w", &dir).unwrap();
    assert!(path.ends_with("w.json"));
    assert_eq!(load(&path).unwrap(), recipe);
    let _ = std::fs::remove_dir_all(&dir);
}
