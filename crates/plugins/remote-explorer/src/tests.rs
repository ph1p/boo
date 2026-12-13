use super::*;
use boo_plugin::{serde_json::json, RecordingHost, Theme};

fn ssh_terminal(cwd: &str) -> TerminalContext {
    TerminalContext {
        remote: Some(RemoteSessionType::Ssh { host: "box".into(), alias: None }),
        remote_cwd: Some(cwd.into()),
        ..TerminalContext::local(cwd)
    }
}

fn here(plugin: &mut RemoteExplorer, terminal: &TerminalContext) -> Here {
    plugin.here(terminal, true).expect("remote")
}

#[test]
fn available_only_for_remote_sessions() {
    let plugin = RemoteExplorer::default();
    assert!(!plugin.is_available(&TerminalContext::local("/tmp")));
    assert!(plugin.is_available(&ssh_terminal("/srv")));
    assert_eq!(plugin.manifest().id, "file-tree-remote");
}

#[test]
fn terminal_actions() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("/srv");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let h = here(&mut plugin, &terminal);
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    plugin.apply(Intent::Copy("/srv/a b".into()), &h, &mut cx);
    plugin.apply(Intent::Cd("/srv/my dir".into()), &h, &mut cx);
    plugin.apply(Intent::Reference("/srv/x.rs".into()), &h, &mut cx);
    plugin.apply(Intent::PastePath("/srv/x".into()), &h, &mut cx);
    assert_eq!(host.calls[0], "copy /srv/a b");
    let sent: Vec<&str> = host.calls_to("control send_text");
    assert_eq!(sent.len(), 3);
    assert!(sent[0].contains(r#"" cd '/srv/my dir'\r""#), "{}", sent[0]);
    assert!(sent[1].contains(r#""@/srv/x.rs ""#), "{}", sent[1]);
}

#[test]
fn navigation_mode_picks_browse_or_cd() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("/srv");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let h = here(&mut plugin, &terminal);
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    plugin.apply(Intent::Navigate("/srv/app".into()), &h, &mut cx);
    assert_eq!(here(&mut plugin, &terminal).root, "/srv/app");
    plugin.apply(Intent::Attach, &h, &mut cx);
    assert_eq!(here(&mut plugin, &terminal).root, "/srv");
    assert!(host.calls.is_empty());

    host.plugin_settings.insert((SETTINGS.into(), "navigationMode".into()), json!("terminal"));
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    plugin.apply(Intent::Navigate("/srv/app".into()), &h, &mut cx);
    assert_eq!(here(&mut plugin, &terminal).root, "/srv");
    assert_eq!(host.calls_to("control send_text").len(), 1);
}

#[test]
fn up_detaches_to_the_parent() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("/srv/app");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let h = here(&mut plugin, &terminal);
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    plugin.apply(Intent::Up, &h, &mut cx);
    let h = here(&mut plugin, &terminal);
    assert_eq!(h.root, "/srv");
    assert_eq!(h.key, "box:/srv");
    plugin.apply(Intent::Back, &h, &mut cx);
    assert_eq!(here(&mut plugin, &terminal).root, "/srv/app");
}

#[test]
fn terminal_editor_for_text_files() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("/srv");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    host.plugin_settings.insert((SETTINGS.into(), "textOpenMode".into()), json!("terminalEditor"));
    host.app_settings.insert("fileEditorCommand".into(), json!("nvim"));
    let h = here(&mut plugin, &terminal);
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    plugin.apply(Intent::Open("/srv/main.rs".into()), &h, &mut cx);
    let sent = host.calls_to("control send_text");
    assert!(sent[0].contains(r#"" nvim /srv/main.rs\r""#), "{}", sent[0]);
    assert!(plugin.jobs.is_empty());
}

#[test]
fn invalid_names_are_refused_without_a_job() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("/srv");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let h = here(&mut plugin, &terminal);
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    plugin.apply(Intent::StartRename("/srv/a.txt".into()), &h, &mut cx);
    assert_eq!(plugin.prompt.as_ref().map(|p| p.text.as_str()), Some("a.txt"));
    plugin.prompt.as_mut().unwrap().text = "../x".into();
    plugin.apply(Intent::SubmitPrompt, &h, &mut cx);
    assert_eq!(plugin.toast.as_ref().map(|t| t.text.as_str()), Some("Invalid name"));
    assert!(plugin.prompt.is_none() && plugin.jobs.is_empty());
    // Same name: nothing to do.
    plugin.apply(Intent::StartRename("/srv/a.txt".into()), &h, &mut cx);
    plugin.apply(Intent::SubmitPrompt, &h, &mut cx);
    assert!(plugin.jobs.is_empty());
}

#[test]
fn listing_and_op_results_settle_into_the_tree() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("/srv");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    let session = terminal.remote.clone().unwrap();
    plugin.trees.insert("box:/srv".into(), Tree::new(session));
    let dirs = vec!["/srv".to_string()];
    let output = "motd\n\u{1E}\nb.txt\napp/\n".to_string();
    plugin.settle(Outcome::Listed { key: "box:/srv".into(), dirs, output: Some(output), full: true }, &mut cx);
    let tree = &plugin.trees["box:/srv"];
    assert_eq!(tree.status, Status::Ready);
    let names: Vec<&str> = tree.listings["/srv"].as_ref().unwrap().iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["app", "b.txt"]);

    let op = |output: Option<&str>| Outcome::Op {
        key: "box:/srv".into(),
        label: "Rename",
        output: output.map(str::to_string),
        duplicated: Some("/srv/b.txt".into()),
    };
    plugin.settle(op(Some("\u{1D}FAILmv: denied")), &mut cx);
    assert_eq!(plugin.toast.as_ref().unwrap().text, "Rename failed: mv: denied");
    plugin.settle(op(None), &mut cx);
    assert_eq!(plugin.toast.as_ref().unwrap().text, "Remote host unreachable");
    plugin.settle(op(Some("\u{1E}b copy.txt")), &mut cx);
    assert_eq!(plugin.selected.as_deref(), Some("/srv/b copy.txt"));
    assert!(plugin.trees["box:/srv"].stale);
}

#[test]
fn failed_first_listing_and_home_resolution() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("~");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    let session = terminal.remote.clone().unwrap();
    plugin.trees.insert("box:~".into(), Tree::new(session));
    let listed = Outcome::Listed { key: "box:~".into(), dirs: vec!["~".into()], output: None, full: true };
    plugin.settle(listed, &mut cx);
    assert_eq!(plugin.trees["box:~"].status, Status::Failed);
    plugin.settle(Outcome::Home { target: "box".into(), home: Some("/home/me".into()) }, &mut cx);
    assert!(plugin.trees.is_empty());
    assert_eq!(here(&mut plugin, &terminal).key, "box:/home/me");
    assert_eq!(plugin.sidebar_title(&cx).as_deref(), Some("me"));
}

#[test]
fn replace_prompt_when_names_exist() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("/srv");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    let existing = Outcome::Existing {
        key: "box:/srv".into(),
        sources: vec!["/tmp/a.txt".into()],
        dest: "/srv".into(),
        output: Some("a.txt\n".into()),
    };
    plugin.settle(existing, &mut cx);
    let prompt = plugin.prompt.as_ref().unwrap();
    assert_eq!(prompt.title(), "\u{201C}a.txt\u{201D} already exists on the remote host. Replace it?");
    let unreachable = Outcome::Existing { key: "box:/srv".into(), sources: vec![], dest: "/srv".into(), output: None };
    plugin.settle(unreachable, &mut cx);
    assert_eq!(plugin.toast.as_ref().unwrap().text, "Remote host unreachable");
}

#[test]
fn downloads_toast_with_reveal() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("/srv");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    plugin.settle(Outcome::Downloaded(Ok(vec!["/Users/me/Downloads/a 2.txt".into()])), &mut cx);
    let toast = plugin.toast.clone().unwrap();
    assert_eq!(toast.text, "Downloaded a 2.txt");
    plugin.settle(Outcome::Downloaded(Ok(vec!["/d/a".into(), "/d/b".into()])), &mut cx);
    assert_eq!(plugin.toast.as_ref().unwrap().text, "Downloaded 2 items");
    let h = here(&mut plugin, &terminal);
    plugin.apply(Intent::Reveal(toast.reveal), &h, &mut cx);
    plugin.settle(Outcome::Fetched { result: Ok("/tmp/x.png".into()), external: true }, &mut cx);
    assert_eq!(host.calls, ["reveal /Users/me/Downloads/a 2.txt", "open_external /tmp/x.png"]);
}

#[test]
fn cache_evicts_least_recently_used() {
    let mut plugin = RemoteExplorer::default();
    let session = RemoteSessionType::Ssh { host: "box".into(), alias: None };
    for (i, key) in ["a", "b", "c", "d", "e", "f"].iter().enumerate() {
        let mut tree = Tree::new(session.clone());
        tree.used = i as u64;
        tree.loading = true;
        plugin.trees.insert(key.to_string(), tree);
    }
    plugin.evict("a");
    assert_eq!(plugin.trees.len(), MAX_CACHED_ROOTS);
    assert!(plugin.trees.contains_key("a") && !plugin.trees.contains_key("b"));
}

#[test]
fn sidebar_draws_without_a_session_and_while_connecting() {
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let ctx = boo_plugin::style::context();
    let mut plugin = RemoteExplorer::default();
    let local = TerminalContext::local("/tmp");
    let mut cx = PluginContext::new(ID, &local, &theme, &mut host);
    ctx.run_ui(egui::RawInput::default(), |ui| plugin.sidebar(ui, &mut cx)).textures_delta.clear();
    assert!(plugin.trees.is_empty());

    // A container session nobody runs: drawing must not block on it.
    let terminal = TerminalContext {
        remote: Some(RemoteSessionType::Container {
            target: "boo-test-nonexistent".into(),
            tool: boo_core::remote::ContainerTool::Adb,
        }),
        ..TerminalContext::local("/data")
    };
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    let mut tree = Tree::new(terminal.remote.clone().unwrap());
    tree.stale = false;
    plugin.trees.insert("boo-test-nonexistent:/data".into(), tree);
    plugin.home_pending.insert("boo-test-nonexistent".into());
    let started = Instant::now();
    ctx.run_ui(egui::RawInput::default(), |ui| plugin.sidebar(ui, &mut cx)).textures_delta.clear();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(plugin.trees["boo-test-nonexistent:/data"].status, Status::Connecting);
}

#[test]
fn the_local_folder_is_not_listed_before_the_remote_one_is_known() {
    let mut plugin = RemoteExplorer::default();
    // Just after ssh starts: the tab still reports the local folder.
    let terminal = TerminalContext { remote_cwd: None, ..ssh_terminal("/Users/me/dev") };
    assert_eq!(here(&mut plugin, &terminal).root, "~");
}
