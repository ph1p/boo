use super::*;

fn ids(n: u64) -> Vec<Id> {
    (0..n).map(|_| Id::new()).collect()
}

#[test]
fn mru_puts_the_last_shown_first_and_the_unseen_last() {
    let ws = ids(4);
    let mut mru = Mru::default();
    assert_eq!(mru.order(&ws), vec![0, 1, 2, 3]);
    assert!(mru.touch(ws[2]));
    assert!(!mru.touch(ws[2]));
    mru.touch(ws[0]);
    assert_eq!(mru.order(&ws), vec![0, 2, 1, 3]);
    mru.touch(ws[2]);
    assert_eq!(mru.order(&ws), vec![2, 0, 1, 3]);
}

#[test]
fn mru_follows_moves_and_forgets_closed_workspaces() {
    let ws = ids(3);
    let mut mru = Mru::default();
    mru.touch(ws[0]);
    mru.touch(ws[1]);
    // Reordered: ids keep their recency at their new places.
    let moved = vec![ws[1], ws[2], ws[0]];
    assert_eq!(mru.order(&moved), vec![0, 2, 1]);
    // Closed: gone from the order.
    let left = vec![ws[0], ws[2]];
    assert_eq!(mru.order(&left), vec![0, 1]);
    mru.retain(&left);
    assert_eq!(mru.recent, vec![ws[0]]);
    assert_eq!(mru.previous(), None);
    mru.touch(ws[2]);
    assert_eq!(mru.previous(), Some(ws[0]));
}

#[test]
fn move_target_inserts_one_place_over() {
    assert_eq!(move_target(Some(1), 3, true), Some((1, 3)));
    assert_eq!(move_target(Some(1), 3, false), Some((1, 0)));
    assert_eq!(move_target(Some(2), 3, true), None);
    assert_eq!(move_target(Some(0), 3, false), None);
    assert_eq!(move_target(None, 3, true), None);
    assert_eq!(move_target(Some(5), 3, false), None);
}

#[test]
fn search_sections_put_attention_then_recent_then_groups_then_the_rest() {
    use Status::*;
    // MRU: 3, 0, 6, 1, 2, 4, 5, 7, 8. 3 is active and waits (stays in
    // Recent); 5 errs; 7 and 8 are in group "api".
    let order = [3, 0, 6, 1, 2, 4, 5, 7, 8];
    let statuses = [Idle, Running, Done, NeedsInput, Idle, Error, Idle, Idle, Idle];
    let mut group_of = vec![None; 9];
    group_of[7] = Some(0);
    group_of[8] = Some(0);
    group_of[0] = Some(0);
    let got = workspace_sections(&order, &statuses, Some(3), &group_of, &["api"]);
    let want: Vec<(String, usize)> = [
        (ATTENTION, 5),
        (RECENT_WORKSPACES_SECTION, 3),
        (RECENT_WORKSPACES_SECTION, 0),
        (RECENT_WORKSPACES_SECTION, 6),
        (RECENT_WORKSPACES_SECTION, 1),
        (RECENT_WORKSPACES_SECTION, 2),
        ("api", 7),
        ("api", 8),
        (OTHER_WORKSPACES, 4),
    ]
    .into_iter()
    .map(|(s, i)| (s.to_string(), i))
    .collect();
    assert_eq!(got, want);
}

#[test]
fn few_workspaces_are_all_recent() {
    let got = workspace_sections(&[1, 0], &[Status::Idle; 2], Some(1), &[None, None], &[]);
    let sections: Vec<&str> = got.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(sections, [RECENT_WORKSPACES_SECTION; 2]);
}

#[test]
fn agent_summary_takes_the_most_urgent_state() {
    let row = |state| AgentRow {
        tab: Id::new(),
        handle: String::new(),
        name: String::new(),
        state,
        attention: false,
        detail: String::new(),
    };
    assert_eq!(agent_summary(&[]), None);
    let rows = [row(State::Working), row(State::Done), row(State::Working)];
    assert_eq!(agent_summary(&rows), Some((State::Working, 2)));
    let rows = [row(State::Working), row(State::NeedsInput)];
    assert_eq!(agent_summary(&rows), Some((State::NeedsInput, 1)));
    assert_eq!(agent_label(State::Working, 2), "2 working");
    assert_eq!(agent_label(State::NeedsInput, 1), "needs input");
}

fn listing() -> Listing {
    Listing {
        root: PathBuf::from("/src/boo"),
        files: vec!["Cargo.toml".into(), "README.md".into(), "src/main.rs".into(), "src/app/view.rs".into()],
        truncated: false,
    }
}

#[test]
fn recent_files_lead_and_are_not_listed_twice() {
    let recent = vec!["/src/boo/src/main.rs".to_string(), "/elsewhere/notes.md".to_string()];
    let items = file_items(Some(&listing()), &recent, Some("/home/me"));
    let titles: Vec<&str> = items.iter().map(|(_, i)| i.title.as_str()).collect();
    assert_eq!(titles, ["main.rs", "notes.md", "Cargo.toml", "README.md", "view.rs"]);
    assert_eq!(items[0].1.section, RECENT_SECTION);
    // Under the root: the folder relative to it; elsewhere the full one.
    assert_eq!(items[0].1.subtitle, "src");
    assert_eq!(items[1].1.subtitle, "/elsewhere");
    assert_eq!(items[4].1.subtitle, "src/app");
    assert_eq!(items[2].0, Target::File("/src/boo/Cargo.toml".into()));
}

#[test]
fn file_queries_match_name_and_folder() {
    let items: Vec<Item> = file_items(Some(&listing()), &[], None).into_iter().map(|(_, i)| i).collect();
    let hits = picker::filter(&items, "appview", None);
    assert_eq!(hits.len(), 1);
    assert_eq!(items[hits[0].item].title, "view.rs");
    let hits = picker::filter(&items, "main", None);
    assert_eq!(items[hits[0].item].title, "main.rs");
}

#[test]
fn recent_files_win_equal_matches() {
    let recent = vec!["/src/boo/src/app/view.rs".to_string()];
    let mut l = listing();
    l.files.push("lib/view.rs".into());
    let items: Vec<Item> = file_items(Some(&l), &recent, None).into_iter().map(|(_, i)| i).collect();
    let hits = picker::filter(&items, "view", None);
    assert_eq!(items[hits[0].item].subtitle, "src/app");
}

#[test]
fn remember_moves_to_front_and_caps() {
    let mut recent = Vec::new();
    for i in 0..RECENT_FILES + 5 {
        remember(&mut recent, &format!("/f{i}"));
    }
    remember(&mut recent, "/f10");
    assert_eq!(recent.len(), RECENT_FILES);
    assert_eq!(recent[0], "/f10");
    assert_eq!(recent.iter().filter(|p| *p == "/f10").count(), 1);
}

#[test]
fn icons_follow_extensions() {
    assert_eq!(file_icon("main.RS"), Icon::FileCode);
    assert_eq!(file_icon("shot.png"), Icon::FileImage);
    assert_eq!(file_icon("README.md"), Icon::FileText);
    assert_eq!(file_icon("Makefile"), Icon::File);
}

#[test]
fn tilde_shortens_home_only() {
    assert_eq!(tilde("/home/me/src", Some("/home/me")), "~/src");
    assert_eq!(tilde("/home/meow", Some("/home/me")), "/home/meow");
    assert_eq!(tilde("/x", None), "/x");
}

fn tab(ws: &str, title: &str, pane_number: Option<usize>) -> TabEntry {
    TabEntry {
        workspace: Id::new(),
        workspace_name: ws.into(),
        pane: Id::new(),
        pane_number,
        hidden: None,
        index: 0,
        title: title.into(),
        kind: ContentType::Terminal,
    }
}

fn agent(name: &str, handle: &str, state: State, attention: bool) -> AgentRow {
    AgentRow { tab: Id::new(), handle: handle.into(), name: name.into(), state, attention, detail: String::new() }
}

fn items_of(rows: Vec<(Target, Item)>) -> Vec<Item> {
    rows.into_iter().map(|(_, item)| item).collect()
}

fn titles(items: &[Item], query: &str) -> Vec<String> {
    picker::filter(items, query, None).iter().map(|hit| items[hit.item].title.clone()).collect()
}

#[test]
fn tabs_show_their_workspace_and_pane() {
    let rows = tab_items(&[tab("boo", "zsh", None), tab("boo", "tests", Some(2))]);
    assert_eq!(rows[0].1.subtitle, "boo");
    assert_eq!(rows[1].1.subtitle, "boo \u{00B7} pane 2");
    assert_eq!(rows[1].1.section, TABS);
}

#[test]
fn agents_needing_attention_lead() {
    let ws = WorkspaceInfo {
        id: Id::new(),
        name: "boo".into(),
        color: None,
        pinned: false,
        branch: None,
        panes: 1,
        tabs: Vec::new(),
        folder: String::new(),
        branch_folder: String::new(),
    };
    let agents = [agent("calm", "t1", State::Working, false), agent("stuck", "t2", State::NeedsInput, true)];
    let rows = agent_items(&agents, &[ws], |_| Color32::WHITE);
    assert_eq!(rows[0].1.title, "stuck");
    assert_eq!(rows[0].1.detail, "needs input");
    assert_eq!(rows[0].0, Target::Agent(agents[1].tab));
}

#[test]
fn commands_carry_menu_and_shortcut() {
    let commands = [
        Command::new("app.new_tab", "New Tab").menu("File").shortcut("Ctrl+T"),
        Command::new("app.quick_switcher", "Go to Anything..."),
    ];
    let rows = command_items(&commands, false);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1.subtitle, "File");
    assert_eq!(rows[0].1.keys, ["Ctrl", "T"]);
    assert_eq!(rows[0].0, Target::Command("app.new_tab".into()));
}

#[test]
fn prefixes_narrow_to_one_kind() {
    let mut rows = tab_items(&[tab("boo", "build", None)]);
    rows.extend(agent_items(&[agent("builder", "t1", State::Working, false)], &[], |_| Color32::WHITE));
    rows.extend(command_items(&[Command::new("app.build", "Build").menu("Run")], false));
    rows.extend(file_items(Some(&listing()), &[], None));
    let items = items_of(rows);
    // Nothing but its own kind matches a prefix.
    assert_eq!(titles(&items, "#"), ["build"]);
    assert_eq!(titles(&items, "@"), ["builder"]);
    assert_eq!(titles(&items, ">"), ["Build"]);
    assert_eq!(titles(&items, "#bu"), ["build"]);
    assert_eq!(titles(&items, "@bu"), ["builder"]);
    assert_eq!(titles(&items, ">bu"), ["Build"]);
    assert_eq!(titles(&items, "/main"), ["main.rs"]);
    assert_eq!(titles(&items, "/Cargo"), ["Cargo.toml"]);
    // Without a prefix the kinds mix.
    assert!(titles(&items, "bu").len() >= 3);
}

#[test]
fn closed_items_reopen_by_place_under_the_tab_prefix() {
    let closed = [
        (ClosedKind::Tab(ContentType::Browser), "docs".to_string(), 1_000),
        (ClosedKind::Workspace, "api".to_string(), 700),
    ];
    let items = closed_items(&closed, 1_000 + 240);
    assert_eq!(items.len(), 2);
    assert!(matches!(items[1].0, Target::Closed { place: 1, closed_at: 700 }));
    assert_eq!(items[0].1.subtitle, "Tab \u{00B7} closed 4 min ago");
    assert_eq!(items[1].1.section, CLOSED);
    assert!(items.iter().all(|(_, item)| item.keywords.starts_with(TAB_PREFIX)));
}

#[test]
fn recent_items_reopen_by_folder() {
    let recent = [("api".to_string(), "~/dev/api".to_string(), 1_000)];
    let items = recent_items(&recent, 1_000 + 7_200);
    assert_eq!(items.len(), 1);
    assert!(matches!(&items[0].0, Target::Recent(folder) if folder == "~/dev/api"));
    assert_eq!(items[0].1.subtitle, "~/dev/api \u{00B7} closed 2 h ago");
    assert_eq!(items[0].1.section, OPEN_RECENT);
}
