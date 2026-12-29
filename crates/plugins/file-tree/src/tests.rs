use super::*;
use boo_plugin::serde_json::Value;
use boo_plugin::{RecordingHost, Theme};

fn run(plugin: &mut FileTreePlugin, terminal: &TerminalContext, host: &mut RecordingHost, actions: Vec<Action>) {
    let theme = Theme::default();
    let mut cx = PluginContext::new(ID, terminal, &theme, host);
    for action in actions {
        plugin.apply(action, &mut cx);
    }
}

fn set(host: &mut RecordingHost, key: &str, value: impl Into<Value>) {
    host.plugin_settings.insert((ID.into(), key.into()), value.into());
}

#[test]
fn manifest_keeps_swift_ids_and_defaults() {
    let m = FileTreePlugin::default().manifest();
    assert_eq!(m.id, ID);
    let field = |key: &str| SETTINGS.iter().find(|f| f.key == key).unwrap().default_value();
    assert_eq!(field(HTML_OPEN_IN_BROWSER), Value::Bool(false));
    assert_eq!(field(PDF_OPEN_IN_BROWSER), Value::Bool(true));
    assert_eq!(field(IMAGE_OPEN_MODE), Value::from("imageViewer"));
    assert_eq!(field(TEXT_OPEN_MODE), Value::from("editor"));
    assert_eq!(field(MARKDOWN_OPEN_MODE), Value::from("preview"));
    assert_eq!(field(NAVIGATION_MODE), Value::from("browse"));
    assert_eq!(field(SHOW_HIDDEN), Value::Bool(false));
    assert_eq!(SETTINGS.len(), 17);
}

#[test]
fn hidden_in_remote_sessions() {
    let plugin = FileTreePlugin::default();
    let mut remote = TerminalContext::local("/r");
    assert!(plugin.is_available(&remote));
    remote.remote = Some(boo_core::remote::RemoteSessionType::Mosh { host: "h".into() });
    assert!(!plugin.is_available(&remote));
}

#[test]
fn opens_files_by_policy() {
    let mut plugin = FileTreePlugin::default();
    let terminal = TerminalContext::local("/r");
    let mut host = RecordingHost::default();
    run(
        &mut plugin,
        &terminal,
        &mut host,
        vec![
            Action::Open("/r/a.pdf".into()),
            Action::Open("/r/a.png".into()),
            Action::Open("/r/a.rs".into()),
            Action::Open("/r/a.md".into()),
            Action::OpenInBrowser("/r/a.html".into()),
        ],
    );
    assert_eq!(
        host.calls,
        [
            "open_tab pdfViewer /r/a.pdf",
            "open_tab imageViewer /r/a.png",
            "open_tab editor /r/a.rs",
            "open_tab markdownPreview /r/a.md",
            "open_tab browser file:///r/a.html",
        ]
    );
}

#[test]
fn terminal_editor_uses_the_configured_command() {
    let mut plugin = FileTreePlugin::default();
    let terminal = TerminalContext::local("/r");
    let mut host = RecordingHost::default();
    set(&mut host, TEXT_OPEN_MODE, "terminalEditor");
    run(&mut plugin, &terminal, &mut host, vec![Action::Open("/r/a.rs".into())]);
    assert_eq!(host.calls, ["open_in_editor /r/a.rs"]);
    host.calls.clear();
    host.app_settings.insert(FILE_EDITOR_COMMAND.into(), "nvim".into());
    run(&mut plugin, &terminal, &mut host, vec![Action::Open("/r/my file.rs".into())]);
    assert_eq!(host.calls.len(), 1);
    assert!(host.calls[0].starts_with("control new_tab"), "{}", host.calls[0]);
    assert!(host.calls[0].contains("nvim '/r/my file.rs'"), "{}", host.calls[0]);
}

#[test]
fn terminal_actions() {
    let mut plugin = FileTreePlugin::default();
    let terminal = TerminalContext::local("/r");
    let mut host = RecordingHost::default();
    run(
        &mut plugin,
        &terminal,
        &mut host,
        vec![
            Action::Cd("/r/src".into()),
            Action::Cat("/r/a b.txt".into()),
            Action::CopyRelativePath("/r/src/x.rs".into()),
            Action::CopyPath("/r/src/x.rs".into()),
            Action::Reveal("/r/src".into()),
        ],
    );
    let sends = host.calls_to("control send_text");
    assert!(sends[0].contains("cd /r/src\\r"), "{}", sends[0]);
    assert!(sends[1].contains("cat 'a b.txt'") || sends[1].contains("cat '/r/a b.txt'"), "{}", sends[1]);
    assert_eq!(host.calls_to("copy"), ["copy src/x.rs", "copy /r/src/x.rs"]);
    assert_eq!(host.calls_to("reveal"), ["reveal /r/src"]);
}

#[test]
fn browsing_and_navigation_mode() {
    let mut plugin = FileTreePlugin::default();
    let terminal = TerminalContext::local("/r");
    let mut host = RecordingHost::default();
    run(&mut plugin, &terminal, &mut host, vec![Action::Activate("/r/src".into())]);
    assert_eq!(plugin.root(&terminal), "/r/src");
    run(&mut plugin, &terminal, &mut host, vec![Action::Up]);
    assert_eq!(plugin.root(&terminal), "/r");
    run(&mut plugin, &terminal, &mut host, vec![Action::Back]);
    assert_eq!(plugin.root(&terminal), "/r/src");
    run(&mut plugin, &terminal, &mut host, vec![Action::Attach]);
    assert_eq!(plugin.root(&terminal), "/r");
    assert!(host.calls.is_empty());

    set(&mut host, NAVIGATION_MODE, "terminal");
    run(&mut plugin, &terminal, &mut host, vec![Action::Activate("/r/src".into()), Action::Up]);
    assert_eq!(plugin.root(&terminal), "/r");
    let sends = host.calls_to("control send_text");
    assert!(sends[0].contains("cd /r/src") && sends[1].contains("cd /\\r"), "{sends:?}");
}

#[test]
fn commands_toggle_hidden_files() {
    let mut plugin = FileTreePlugin::default();
    let terminal = TerminalContext::local("/r");
    let theme = Theme::default();
    let mut host = RecordingHost::default();
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    assert!(plugin.run_command(TOGGLE_HIDDEN, &mut cx));
    assert!(cx.setting_bool(SHOW_HIDDEN, false));
    assert!(plugin.run_command(TOGGLE_HIDDEN, &mut cx));
    assert!(!cx.setting_bool(SHOW_HIDDEN, true));
    assert!(!plugin.run_command("other.command", &mut cx));
    assert!(plugin.commands().iter().all(|c| c.id.starts_with("file-tree-local.")));
}

#[test]
fn creates_and_renames_inline() {
    let dir = fetch::tests::temp_dir("plugin");
    let mut plugin = FileTreePlugin::default();
    let terminal = TerminalContext::local(dir.clone());
    let mut host = RecordingHost::default();
    run(&mut plugin, &terminal, &mut host, vec![Action::StartCreate { dir: dir.clone(), folder: false }]);
    plugin.edit.as_mut().unwrap().text = "sub/new.txt".into();
    run(&mut plugin, &terminal, &mut host, vec![Action::CommitEdit]);
    let created = format!("{dir}/sub/new.txt");
    assert!(std::path::Path::new(&created).is_file());
    assert_eq!(plugin.selected.as_deref(), Some(created.as_str()));
    assert!(plugin.trees[&dir].is_expanded(&format!("{dir}/sub")));

    run(&mut plugin, &terminal, &mut host, vec![Action::StartRename(created.clone())]);
    assert_eq!(plugin.edit.as_ref().unwrap().text, "new.txt");
    plugin.edit.as_mut().unwrap().text = "a/b".into();
    run(&mut plugin, &terminal, &mut host, vec![Action::CommitEdit]);
    assert!(plugin.notice.as_ref().is_some_and(|n| n.error));
    assert!(plugin.edit.is_some(), "a bad name keeps the field open");
    plugin.edit.as_mut().unwrap().text = "renamed.txt".into();
    run(&mut plugin, &terminal, &mut host, vec![Action::CommitEdit]);
    assert!(std::path::Path::new(&format!("{dir}/sub/renamed.txt")).is_file());
    assert!(plugin.edit.is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn delete_asks_first() {
    let mut plugin = FileTreePlugin::default();
    let terminal = TerminalContext::local("/r");
    let mut host = RecordingHost::default();
    run(&mut plugin, &terminal, &mut host, vec![Action::AskDelete("/r/x".into())]);
    assert_eq!(host.calls, ["confirm file-tree-local.confirmed"]);
    assert_eq!(plugin.pending, Some(Pending::Delete("/r/x".into())));
    assert!(plugin.trash.is_none(), "nothing is deleted before the answer");
}

/// Draws nothing, but waits for the copies and moves in flight.
fn finish_transfers(plugin: &mut FileTreePlugin) {
    let start = Instant::now();
    while !plugin.transfers.is_empty() {
        assert!(start.elapsed() < Duration::from_secs(10), "the transfer never finished");
        std::thread::sleep(Duration::from_millis(5));
        plugin.drain();
    }
}

#[test]
fn pasted_files_are_copied_and_a_clash_asks() {
    let dir = fetch::tests::temp_dir("paste");
    let (from, root) = (format!("{dir}/from"), format!("{dir}/root"));
    std::fs::create_dir(&from).unwrap();
    std::fs::create_dir(&root).unwrap();
    std::fs::write(format!("{from}/f"), "one").unwrap();
    let mut plugin = FileTreePlugin::default();
    let terminal = TerminalContext::local(&root);
    let mut host = RecordingHost::default();
    run(&mut plugin, &terminal, &mut host, vec![Action::PasteFiles(root.clone())]);
    assert!(plugin.notice.is_some() && plugin.transfers.is_empty(), "an empty clipboard");

    host.clipboard_files = vec![format!("{from}/f")];
    run(&mut plugin, &terminal, &mut host, vec![Action::PasteFiles(root.clone())]);
    finish_transfers(&mut plugin);
    assert_eq!(std::fs::read_to_string(format!("{root}/f")).unwrap(), "one");
    assert_eq!(plugin.selected, Some(format!("{root}/f")));
    assert!(host.calls.is_empty());

    std::fs::write(format!("{from}/f"), "two").unwrap();
    run(&mut plugin, &terminal, &mut host, vec![Action::PasteFiles(root.clone())]);
    assert_eq!(host.calls, ["confirm file-tree-local.confirmed"]);
    assert!(plugin.transfers.is_empty(), "waits for the answer");
    let theme = Theme::default();
    let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    assert!(plugin.run_command(CONFIRMED, &mut cx));
    finish_transfers(&mut plugin);
    assert_eq!(std::fs::read_to_string(format!("{root}/f")).unwrap(), "two");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn filter_pick_reveals_and_opens() {
    let mut plugin = FileTreePlugin::default();
    let terminal = TerminalContext::local("/r");
    let mut host = RecordingHost::default();
    plugin.filter.query = "x".into();
    run(&mut plugin, &terminal, &mut host, vec![Action::FilterPick { rel: "a/b/x.rs".into(), is_dir: false }]);
    assert!(plugin.filter.query.is_empty());
    assert!(plugin.trees["/r"].is_expanded("/r/a/b"));
    assert_eq!(host.calls, ["open_tab editor /r/a/b/x.rs"]);
}

#[test]
fn caches_a_bounded_number_of_trees() {
    let mut plugin = FileTreePlugin::default();
    plugin.tree("/first").expand("/first/a");
    for i in 0..MAX_TREES {
        plugin.tree(&format!("/other{i}"));
    }
    assert!(!plugin.trees.contains_key("/first"));
    assert!(plugin.tree("/first").is_expanded("/first/a"), "open folders survive eviction");
    assert!(plugin.trees.len() <= MAX_TREES);
}

#[test]
fn header_shows_path_and_process() {
    let plugin = FileTreePlugin::default();
    let mut terminal = TerminalContext::local("/r/proj");
    terminal.process = "vim".into();
    let theme = Theme::default();
    let mut host = RecordingHost::default();
    let cx = PluginContext::new(ID, &terminal, &theme, &mut host);
    assert_eq!(plugin.sidebar_title(&cx).as_deref(), Some("Files \u{00B7} proj \u{00B7} vim"));
}
