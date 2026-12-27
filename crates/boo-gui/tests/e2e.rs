//! End to end: the window's core without a window, serving a socket in a temp
//! dir with `/bin/sh` in its terminals, driven like the `boo` CLI and boo-mcp
//! drive it. Never touches `~/.boo`.
#![cfg(unix)]

use boo_app::BooPaths;
use boo_core::{Id, Size};
use boo_gui::core::{GuiCore, Options};
use boo_ipc::{request, Message, MessageExt};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(5);
/// How long a shell gets to answer.
const SHELL_TIMEOUT: Duration = Duration::from_secs(15);

/// A temp dir removed on drop: `home/` for `~`, `s` for the socket.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("boogui-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct App {
    core: GuiCore,
    socket: PathBuf,
    _dir: TempDir,
}

impl App {
    fn start() -> App {
        let dir = TempDir::new();
        let socket = dir.0.join("s");
        let mut options = Options::new(BooPaths::new(dir.0.join("home")));
        options.socket = Some(socket.clone());
        options.shell = Some("/bin/sh".into());
        let core = GuiCore::start(options).expect("core starts");
        assert_eq!(core.socket_error, None);
        App { core, socket, _dir: dir }
    }

    fn control(&self, cmd: &str, mut args: Value) -> Message {
        args["cmd"] = json!(cmd);
        let Value::Object(message) = args else { unreachable!() };
        request(&message, &self.socket, TIMEOUT).expect("request succeeds")
    }

    fn layout(&self) -> Message {
        let layout = self.control("get_layout", json!({}));
        assert!(ok(&layout), "{layout:?}");
        layout
    }

    /// `get_screen` for `pane` until it shows `needle`.
    fn wait_for_screen(&self, pane: &str, needle: &str) -> String {
        let start = Instant::now();
        loop {
            let reply = self.control("get_screen", json!({"pane_id": pane, "lines": 50}));
            assert!(ok(&reply), "{reply:?}");
            let text = reply.str("text").unwrap_or_default().to_string();
            if text.contains(needle) {
                return text;
            }
            assert!(start.elapsed() < SHELL_TIMEOUT, "{needle:?} never showed in {pane}:\n{text}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn ok(reply: &Message) -> bool {
    reply.bool("ok") == Some(true)
}

/// A connection kept open, for subscriptions.
struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Client {
    fn connect(path: &Path) -> Client {
        let stream = UnixStream::connect(path).expect("connects");
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        Client { writer: stream.try_clone().unwrap(), reader: BufReader::new(stream) }
    }

    fn line(&mut self) -> Message {
        let mut line = String::new();
        self.reader.read_line(&mut line).expect("reads a line");
        serde_json::from_str(&line).expect("line is a JSON object")
    }

    fn call(&mut self, message: Value) -> Message {
        self.writer.write_all(format!("{message}\n").as_bytes()).unwrap();
        self.line()
    }
}

#[test]
fn socket_splits_types_and_reads_panes() {
    let app = App::start();
    let first = app.layout().str("active_pane").unwrap().to_string();

    let reply = app.control("split_pane", json!({"direction": "right"}));
    assert!(ok(&reply), "{reply:?}");
    assert_eq!(reply.bool("started"), Some(true));
    let pane = reply.str("pane_id").unwrap().to_string();
    assert_ne!(pane, first);

    // The window draws what the socket made: two panes, each with a shell.
    let snapshot = app.core.snapshot();
    let workspace = snapshot.workspace.expect("a workspace");
    assert_eq!(workspace.split_tree().leaf_count(), 2);
    assert_eq!(workspace.active_pane_id().to_string(), pane);
    assert_eq!(snapshot.sessions.len(), 2);

    let reply = app.control("send_text", json!({"pane_id": pane, "text": "echo boo-$((6*7))", "submit": true}));
    assert!(ok(&reply), "{reply:?}");
    app.wait_for_screen(&pane, "boo-42");
    let other = app.control("get_screen", json!({"pane_id": first}));
    assert!(!other.str("text").unwrap_or_default().contains("boo-42"), "{other:?}");

    // The shell knows where it runs.
    app.control("send_text", json!({"pane_id": pane, "text": "echo \"pane=$BOO_PANE_ID\"", "submit": true}));
    app.wait_for_screen(&pane, &format!("pane={pane}"));

    let reply = app.control("close_pane", json!({"pane_id": pane}));
    assert!(ok(&reply), "{reply:?}");
    let snapshot = app.core.snapshot();
    assert_eq!(snapshot.workspace.unwrap().split_tree().leaf_count(), 1);
    assert_eq!(snapshot.sessions.len(), 1);
}

#[test]
fn window_actions_reach_the_socket() {
    let app = App::start();
    app.core.set_container_size(Size::new(800.0, 400.0));
    let mut subscriber = Client::connect(&app.socket);
    assert!(ok(&subscriber.call(json!({"cmd": "subscribe", "events": ["focus_changed"]}))));
    let first = app.layout().str("active_pane").unwrap().to_string();

    // A split from the keyboard takes the socket's path: same reply, same event.
    let reply = app.core.control("split_pane", json!({"direction": "down"}));
    assert!(ok(&reply), "{reply:?}");
    let pane = reply.str("pane_id").unwrap().to_string();
    let event = subscriber.line();
    assert_eq!(event.str("event"), Some("focus_changed"));
    assert_eq!(event.object("data").unwrap().str("pane_id"), Some(pane.as_str()));

    // A click on the first pane's tab focuses it.
    app.core.select_tab(first.parse::<Id>().unwrap(), 0);
    let event = subscriber.line();
    assert_eq!(event.object("data").unwrap().str("pane_id"), Some(first.as_str()));
    let layout = app.layout();
    assert_eq!(layout.str("active_pane"), Some(first.as_str()));
    assert_eq!(layout.get("container"), Some(&json!({"width": 800.0, "height": 400.0})));
    assert_eq!(layout.get("panes").and_then(Value::as_array).map(Vec::len), Some(2));

    // Closing the second pane's tab from the window closes the pane for the socket too.
    let tab = app
        .core
        .snapshot()
        .workspace
        .unwrap()
        .pane(pane.parse::<Id>().unwrap())
        .and_then(|p| p.active_tab())
        .map(|t| t.id)
        .unwrap();
    app.core.close_tab(tab);
    let layout = app.layout();
    assert_eq!(layout.get("panes").and_then(Value::as_array).map(Vec::len), Some(1));
    assert_eq!(app.core.snapshot().sessions.len(), 1);
}

#[test]
fn socket_changes_repaint_the_window() {
    let app = App::start();
    let repaints = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&repaints);
    app.core.set_repaint(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let before = repaints.load(Ordering::SeqCst);
    assert!(ok(&app.control("split_pane", json!({"direction": "right"}))));
    // The handler tells the observer after the reply is sent, so wait for it.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while repaints.load(Ordering::SeqCst) == before && std::time::Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert!(repaints.load(Ordering::SeqCst) > before);
}

#[test]
fn a_served_socket_is_not_taken_over() {
    let app = App::start();
    let mut options = Options::new(BooPaths::new(app._dir.0.join("home")));
    options.socket = Some(app.socket.clone());
    let error = GuiCore::start(options).err().expect("second core refused");
    assert!(error.contains("another Boo"), "{error}");
    assert!(ok(&app.layout()));
}

#[test]
fn the_last_shell_exiting_quits() {
    let app = App::start();
    assert!(!app.core.should_quit());
    let pane = app.layout().str("active_pane").unwrap().to_string();
    assert!(ok(&app.control("send_text", json!({"pane_id": pane, "text": "exit", "submit": true}))));
    let start = Instant::now();
    while !app.core.should_quit() {
        assert!(start.elapsed() < SHELL_TIMEOUT, "the exit never reached the core");
        app.core.tick();
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `get_workspaces` as (name, is_active) pairs.
fn workspaces(app: &App) -> Vec<(String, bool)> {
    let reply = app.control("get_workspaces", json!({}));
    assert!(ok(&reply), "{reply:?}");
    reply
        .objects("workspaces")
        .unwrap()
        .iter()
        .map(|ws| (ws.str("name").unwrap().to_string(), ws.bool("is_active").unwrap()))
        .collect()
}

#[test]
fn workspace_bar_actions_reach_the_socket() {
    let app = App::start();
    let home = app._dir.0.join("home");
    let folder = home.join("api");
    std::fs::create_dir_all(&folder).unwrap();
    let mut subscriber = Client::connect(&app.socket);
    assert!(ok(&subscriber.call(json!({"cmd": "subscribe", "events": ["workspace_switched"]}))));

    // The bar's `+` opens a workspace and shows it, with its own shell.
    let reply = app.core.control("new_workspace", json!({ "path": folder }));
    assert!(ok(&reply), "{reply:?}");
    let snapshot = app.core.snapshot();
    assert_eq!(snapshot.workspaces.len(), 2);
    assert_eq!(snapshot.active, Some(1));
    let (first, second) = (snapshot.workspaces[0].id, snapshot.workspaces[1].id);
    let event = subscriber.line();
    assert_eq!(event.str("event"), Some("workspace_switched"));
    assert_eq!(event.object("data").unwrap().str("workspace_id"), Some(second.to_string().as_str()));
    assert_eq!(snapshot.sessions.len(), 1);
    assert_eq!(workspaces(&app), [("home".to_string(), false), ("api".to_string(), true)]);

    // A click on the first pill (or Ctrl+1) switches back.
    assert!(ok(&app.core.control("switch_workspace", json!({ "index": 0 }))));
    let event = subscriber.line();
    assert_eq!(event.object("data").unwrap().str("workspace_id"), Some(first.to_string().as_str()));
    assert_eq!(app.core.snapshot().active, Some(0));

    // A double click renames; an empty name goes back to the folder's.
    assert!(app.core.rename_workspace(second, "  backend "));
    assert_eq!(workspaces(&app)[1].0, "backend");
    assert!(app.core.rename_workspace(second, ""));
    assert_eq!(workspaces(&app)[1].0, "api");

    // Closing the shown workspace shows the other one and tells subscribers.
    assert_eq!(app.core.close_workspace(first), Ok(()));
    let event = subscriber.line();
    assert_eq!(event.object("data").unwrap().str("workspace_id"), Some(second.to_string().as_str()));
    assert_eq!(workspaces(&app), [("api".to_string(), true)]);
    assert_eq!(app.core.close_workspace(second), Err(boo_gui::workspaces::CloseRefusal::Last));

    // The sidebar toggle is the socket's.
    assert!(app.core.snapshot().sidebar_visible);
    let reply = app.core.control("toggle_sidebar", json!({}));
    assert_eq!(reply.bool("visible"), Some(false));
    assert!(!app.core.snapshot().sidebar_visible);
}

#[test]
fn the_sidebar_lists_agents_by_workspace() {
    let app = App::start();
    let pane = app.layout().str("active_pane").unwrap().to_string();
    assert!(app.core.agent_rows().is_empty());
    let reply = app.control("agent_event", json!({"event": "prompt", "pane_id": pane}));
    assert!(ok(&reply), "{reply:?}");

    let rows = app.core.agent_rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].state, boo_core::agents::State::Working);
    assert!(rows[0].handle.starts_with('t'), "{rows:?}");
    let snapshot = app.core.snapshot();
    assert_eq!(boo_gui::workspaces::rows_for(&snapshot.workspaces[0], &rows).len(), 1);

    // A question from the agent badges its workspace.
    let reply = app.control("agent_event", json!({"event": "permission", "pane_id": pane, "message": "Run ls?"}));
    assert!(ok(&reply), "{reply:?}");
    let rows = app.core.agent_rows();
    assert_eq!(rows[0].state, boo_core::agents::State::NeedsInput);
    assert_eq!(rows[0].detail, "Run ls?");
    assert_eq!(boo_gui::workspaces::attention_counts(&snapshot.workspaces, &rows), [1]);

    // A click on the row jumps to the agent's tab.
    let tab = rows[0].tab.to_string();
    assert!(ok(&app.core.control("agent_jump", json!({ "tab_id": tab }))));
}

/// Each core window is an OS window: the key window follows activation,
/// frames are kept per window, and closing one closes its terminals but
/// never the last window.
#[test]
fn every_window_keeps_its_place_and_closes_its_terminals() {
    let app = App::start();
    let first = app.core.windows().active.expect("a window");
    assert!(app.core.snapshot_of(Some(first)).key);

    assert!(ok(&app.core.control("new_window", json!({}))));
    let list = app.core.windows();
    assert_eq!(list.windows.len(), 2);
    let second = list.active.expect("the new window is key");
    assert_ne!(second, first);
    assert!(!app.core.snapshot_of(Some(first)).key);
    assert!(app.core.snapshot_of(Some(second)).key);
    assert_eq!(app.core.tab_count(), 2);
    assert_eq!(app.core.window_tab_count(second), 1);
    let session = app.core.snapshot_of(Some(second)).sessions.into_values().next().expect("a terminal");

    // Clicking the first window makes it key again; a second time changes nothing.
    assert!(app.core.activate_window(first));
    assert!(!app.core.activate_window(first));
    assert_eq!(app.core.windows().active, Some(first));

    // Frames are per window; a missing frame (full screen) keeps the last one.
    app.core.set_window_frame(second, Some([10.0, 20.0, 800.0, 600.0]), false);
    app.core.set_window_frame(second, None, true);
    let info = app.core.windows().windows.into_iter().find(|window| window.id == second).unwrap();
    assert_eq!(info.frame, Some([10.0, 20.0, 800.0, 600.0]));
    assert!(info.full_screen);

    // Closing a window takes its terminals; the last window stays.
    assert!(app.core.close_window(second));
    assert_eq!(app.core.windows().windows.len(), 1);
    assert_eq!(app.core.window_tab_count(second), 0);
    assert_eq!(app.core.tab_count(), 1);
    // Only the closed window's handle keeps its terminal alive now.
    assert_eq!(Arc::strong_count(&session), 1);
    assert!(!app.core.close_window(first));
    assert_eq!(app.core.windows().active, Some(first));
}

#[test]
fn a_closed_workspace_reopens_in_its_place() {
    let app = App::start();
    let folder = app._dir.0.join("home").join("api");
    std::fs::create_dir_all(&folder).unwrap();
    assert!(ok(&app.core.control("new_workspace", json!({ "path": folder }))));
    let first = app.core.snapshot().workspaces[0].id;
    assert!(app.core.recently_closed().is_empty());

    // Closing lists it under Recently Closed, newest first.
    assert_eq!(app.core.close_workspace(first), Ok(()));
    let closed = app.core.recently_closed();
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].0, boo_core::closed::ClosedKind::Workspace);
    assert_eq!(closed[0].1, "home");
    assert_eq!(workspaces(&app), [("api".to_string(), true)]);

    // Reopening puts it back first, shows it, and empties the list.
    assert!(app.core.reopen_closed(0));
    assert_eq!(workspaces(&app), [("home".to_string(), true), ("api".to_string(), false)]);
    assert_eq!(app.core.snapshot().workspaces[0].id, first);
    assert!(app.core.recently_closed().is_empty());
    assert!(!app.core.reopen_closed(0));
}

#[test]
fn a_closed_workspace_stays_in_open_recent() {
    let app = App::start();
    let folder = app._dir.0.join("home").join("api");
    std::fs::create_dir_all(&folder).unwrap();
    assert!(ok(&app.core.control("new_workspace", json!({ "path": folder }))));
    let first = app.core.snapshot().workspaces[0].id;
    assert!(app.core.recent_workspaces().is_empty());

    // Closing lists it under Open Recent by its folder.
    assert_eq!(app.core.close_workspace(first), Ok(()));
    let recent = app.core.recent_workspaces();
    assert_eq!(recent.len(), 1);
    assert_eq!((recent[0].0.as_str(), recent[0].1.as_str()), ("home", "~"));

    // Opening it shows it after the shown workspace and leaves the list.
    assert!(app.core.reopen_recent(0));
    assert_eq!(workspaces(&app), [("api".to_string(), false), ("home".to_string(), true)]);
    assert!(app.core.recent_workspaces().is_empty());
    assert!(!app.core.reopen_recent(0));

    // Clear empties it.
    let home = app.core.snapshot().workspaces[1].id;
    assert_eq!(app.core.close_workspace(home), Ok(()));
    assert_eq!(app.core.recent_workspaces().len(), 1);
    app.core.clear_recent();
    assert!(app.core.recent_workspaces().is_empty());
}

#[test]
fn a_reopened_workspace_keeps_a_group_together() {
    let app = App::start();
    let home = app._dir.0.join("home");
    for name in ["api", "web", "docs"] {
        let folder = home.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        assert!(ok(&app.core.control("new_workspace", json!({ "path": folder }))));
    }
    // home, api, web, docs: group api and web, close docs.
    let ids: Vec<String> = app.core.snapshot().workspaces.iter().map(|ws| ws.id.to_string()).collect();
    app.core.write_settings(|s| s.create_workspace_group("Tools", &[ids[1].clone(), ids[2].clone()]));
    assert_eq!(app.core.close_workspace(ids[3].parse().unwrap()), Ok(()));

    // Reopening it while api is shown must not land between api and web.
    assert!(ok(&app.core.control("switch_workspace", json!({ "index": 1 }))));
    assert!(app.core.reopen_recent(0));
    let names: Vec<String> = workspaces(&app).into_iter().map(|(name, _)| name).collect();
    let api = names.iter().position(|n| n == "api").unwrap();
    assert_eq!(names[api + 1], "web", "{names:?}");
    assert!(names.contains(&"docs".to_string()));
}

/// A server started in one workspace is found from another, and its tab leads
/// back to the pane.
#[test]
fn a_server_leads_back_to_its_pane() {
    let app = App::start();
    let pane = app.layout().str("active_pane").unwrap().to_string();
    // Only the output has the colon, not the typed command. The output may
    // follow a prompt on its line: a slow shell prints that after the typing.
    app.control("send_text", json!({"pane_id": pane, "text": "echo \"shell=$$.\" | tr = :", "submit": true}));
    let screen = app.wait_for_screen(&pane, "shell:");
    let shell = screen.split("shell:").nth(1).and_then(|rest| rest.split('.').next()).unwrap().to_string();
    assert!(ok(&app.control("new_workspace", json!({"path": "/"}))));
    assert_ne!(app.layout().str("active_pane"), Some(pane.as_str()));

    let shells = app.core.terminal_shells();
    let started = shells.iter().find(|s| s.pid.to_string() == shell).expect("the shell of the first workspace");

    // macOS always has nc; other systems may not.
    #[cfg(target_os = "macos")]
    {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let text = format!("/usr/bin/nc -l 127.0.0.1 {port}");
        app.control("send_text", json!({"pane_id": pane, "text": text, "submit": true}));
        let start = Instant::now();
        let roots: Vec<i32> = shells.iter().map(|s| s.pid).collect();
        let server = loop {
            if let Some(server) = boo_gui::port_scan::scan(&roots).into_iter().find(|s| s.port == port) {
                break server;
            }
            assert!(start.elapsed() < SHELL_TIMEOUT, "port {port} was never found");
            std::thread::sleep(Duration::from_millis(100));
        };
        assert_eq!(server.shell, started.pid);
    }

    app.core.focus_tab(started.tab);
    assert_eq!(app.layout().str("active_pane"), Some(pane.as_str()));
}
