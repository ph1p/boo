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

    let place = Place { key: "box:/srv".into(), session: terminal.remote.clone().unwrap() };
    let op = |output: Option<&str>| Outcome::Op {
        place: place.clone(),
        label: "Rename",
        output: output.map(str::to_string),
        then: Then::SelectCopyOf("/srv/b.txt".into()),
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
fn an_upload_over_existing_names_asks_first() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("/srv");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    let place = here(&mut plugin, &terminal).place();
    let existing = |output: Option<&str>| Outcome::Existing {
        place: place.clone(),
        sources: vec!["/tmp/a.txt".into()],
        dest: "/srv".into(),
        output: output.map(str::to_string),
    };
    plugin.settle(existing(None), &mut cx);
    assert_eq!(plugin.toast.as_ref().unwrap().text, "Remote host unreachable");
    assert!(plugin.pending.is_none());
    plugin.settle(existing(Some("a.txt\n")), &mut cx);
    assert!(matches!(&plugin.pending, Some(Pending::Upload { dest, .. }) if dest == "/srv"));
    assert!(plugin.jobs.is_empty(), "nothing is sent before the yes");
    assert_eq!(host.calls, ["confirm file-tree-remote.confirmed"]);
}

#[test]
fn delete_asks_first_and_paste_needs_files() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("/srv");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let h = here(&mut plugin, &terminal);
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    plugin.apply(Intent::AskDelete("/srv/a.txt".into()), &h, &mut cx);
    assert!(plugin.jobs.is_empty());
    assert!(matches!(&plugin.pending, Some(Pending::Delete { path, .. }) if path == "/srv/a.txt"));
    plugin.apply(Intent::PasteFiles("/srv".into()), &h, &mut cx);
    assert_eq!(plugin.toast.as_ref().unwrap().text, "No copied files to paste");
    assert!(plugin.jobs.is_empty());
    assert_eq!(host.calls_to("confirm"), ["confirm file-tree-remote.confirmed"]);
}

#[test]
fn a_move_keeps_folders_open_and_asks_when_the_name_is_taken() {
    let mut plugin = RemoteExplorer::default();
    let terminal = ssh_terminal("/srv");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    let place = here(&mut plugin, &terminal).place();
    let mut tree = Tree::new(place.session.clone());
    tree.expanded = ["/srv/a", "/srv/a/b", "/srv/ab"].map(String::from).into();
    plugin.trees.insert(place.key.clone(), tree);
    let moved = |from: &str, to: &str, output: &str| Outcome::Op {
        place: place.clone(),
        label: "Move",
        output: Some(output.into()),
        then: Then::Moved { from: from.into(), to: to.into() },
    };
    plugin.settle(moved("/srv/a", "/srv/c/a", ""), &mut cx);
    let open: Vec<&str> = plugin.trees[&place.key].expanded.iter().map(String::as_str).collect();
    assert_eq!(open, ["/srv/ab", "/srv/c", "/srv/c/a", "/srv/c/a/b"]);
    assert_eq!(plugin.selected.as_deref(), Some("/srv/c/a"));

    let taken = format!("\u{1D}FAIL{}", model::NAME_TAKEN);
    plugin.settle(moved("/srv/a/a", "/srv/a", &taken), &mut cx);
    assert!(plugin.pending.is_none(), "it would delete the item itself");
    plugin.settle(moved("/srv/x", "/srv/c/x", &taken), &mut cx);
    assert!(matches!(&plugin.pending, Some(Pending::Replace { to, .. }) if to == "/srv/c/x"));
    assert_eq!(host.calls, ["confirm file-tree-remote.confirmed"]);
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

/// Runs a script the way the host's shell does.
#[cfg(unix)]
fn sh(script: &str) -> String {
    let out = boo_core::process::command("sh").arg("-c").arg(script).output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[cfg(unix)]
#[test]
fn replacing_swaps_the_item_and_a_failed_move_brings_it_back() {
    let dir = std::env::temp_dir().join(format!("boo it's a move {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("into/x")).unwrap();
    std::fs::write(dir.join("into/x/old"), "old").unwrap();
    std::fs::write(dir.join("x"), "new").unwrap();
    let path = |rel: &str| dir.join(rel).to_string_lossy().into_owned();

    let refused = sh(&model::move_script(&path("x"), &path("into/x")));
    assert_eq!(model::failure(&refused), Some(model::OpError::NameTaken));
    let failed = sh(&model::replace_script(&path("missing"), &path("into/x")));
    assert!(model::failure(&failed).is_some());
    assert!(dir.join("into/x/old").exists(), "the old item is back");
    assert_eq!(model::failure(&sh(&model::replace_script(&path("x"), &path("into/x")))), None);
    assert_eq!(std::fs::read_to_string(dir.join("into/x")).unwrap(), "new");
    assert_eq!(std::fs::read_dir(dir.join("into")).unwrap().count(), 1, "nothing is left behind");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_row_moves_only_to_another_folder() {
    assert!(model::can_move("/r/a/x", "/r"));
    assert!(model::can_move("/r/a", "/r/ab"));
    assert!(model::can_move("/r/a", "/"));
    assert!(!model::can_move("/a", "/"), "already there");
    assert!(!model::can_move("/r/a", "/r/a"), "itself");
    assert!(!model::can_move("/r/a", "/r/a/b"), "below itself");
}

/// Draws one frame of a listed `/srv` with `app/` and `b.txt`; returns what
/// the user asked for.
fn frame(
    ctx: &egui::Context,
    plugin: &mut RemoteExplorer,
    incoming: Option<dnd::Incoming>,
    events: Vec<egui::Event>,
) -> Vec<Intent> {
    let terminal = ssh_terminal("/srv");
    let theme = Theme::default();
    let mut host = RecordingHost::new();
    let cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    let h = here(plugin, &terminal);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 400.0))),
        events,
        ..Default::default()
    };
    let mut out = Vec::new();
    ctx.run_ui(input, |ui| {
        dnd::set_incoming(ui.ctx(), incoming.clone());
        ui.spacing_mut().item_spacing.y = 0.0;
        plugin.draw(ui, &h, &cx, &mut out);
    })
    .textures_delta
    .clear();
    out
}

fn listed() -> RemoteExplorer {
    let mut plugin = RemoteExplorer::default();
    let mut tree = Tree::new(ssh_terminal("/srv").remote.unwrap());
    let dirs = ["/srv".to_string()];
    let listing = model::parse_listing("\u{1E}\napp/\nb.txt\n", &dirs).remove(0);
    tree.listings.insert("/srv".into(), listing);
    tree.status = Status::Ready;
    plugin.trees.insert("box:/srv".into(), tree);
    plugin
}

fn press(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

#[test]
fn files_from_another_app_upload_into_the_folder_under_the_pointer() {
    use boo_plugin::tree_row::ROW;
    let ctx = boo_plugin::style::context();
    let mut plugin = listed();
    frame(&ctx, &mut plugin, None, vec![]);
    let mut drop = |y: f32, paths: &[&str]| {
        let paths = paths.iter().map(|p| p.to_string()).collect();
        let incoming = dnd::Incoming { paths, pos: Some(egui::pos2(50.0, y)) };
        frame(&ctx, &mut plugin, Some(incoming), vec![])
    };
    let upload = |dest: &str| vec![Intent::Upload { sources: vec!["/tmp/x".into()], dest: dest.into() }];
    assert_eq!(drop(ROW * 0.8, &[]), [], "still hovering");
    assert_eq!(drop(ROW * 0.8, &["/tmp/x"]), upload("/srv/app"));
    assert_eq!(drop(ROW * 1.8, &["/tmp/x"]), upload("/srv"));
    assert_eq!(drop(ROW * 6.0, &["/tmp/x"]), upload("/srv"));
}

#[test]
fn a_dragged_row_moves_into_another_folder() {
    use boo_plugin::tree_row::ROW;
    let ctx = boo_plugin::style::context();
    let mut plugin = listed();
    let (file, app) = (egui::pos2(50.0, ROW * 1.8), egui::pos2(50.0, ROW * 0.8));
    let mut step = |events| frame(&ctx, &mut plugin, None, events);
    step(vec![]);
    step(vec![egui::Event::PointerMoved(file)]);
    step(vec![press(file, true)]);
    step(vec![egui::Event::PointerMoved(app)]);
    assert_eq!(boo_plugin::dnd::payload(&ctx), None, "a terminal must not take the remote path for a local file");
    let out = step(vec![press(app, false)]);
    assert_eq!(out, [Intent::Move { path: "/srv/b.txt".into(), dest: "/srv/app".into() }]);
    assert_eq!(step(vec![]), []);
}

#[test]
fn a_paste_goes_to_the_opened_folder_once_the_tree_has_the_focus() {
    use boo_plugin::tree_row::ROW;
    let ctx = boo_plugin::style::context();
    let mut plugin = listed();
    let paste = || vec![egui::Event::Paste("x".into())];
    frame(&ctx, &mut plugin, None, vec![]);
    assert_eq!(frame(&ctx, &mut plugin, None, paste()), [], "without focus it is the terminal's");
    let app = egui::pos2(50.0, ROW * 0.8);
    frame(&ctx, &mut plugin, None, vec![egui::Event::PointerMoved(app)]);
    frame(&ctx, &mut plugin, None, vec![press(app, true)]);
    let out = frame(&ctx, &mut plugin, None, vec![press(app, false)]);
    assert_eq!(out, [Intent::Select("/srv/app".into()), Intent::Toggle("/srv/app".into())]);
    plugin.selected = Some("/srv/app".into());
    assert_eq!(frame(&ctx, &mut plugin, None, paste()), [Intent::PasteFiles("/srv/app".into())]);
}
