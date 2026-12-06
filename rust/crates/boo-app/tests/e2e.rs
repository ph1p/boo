//! End to end: an `AppHandler` behind a real socket in a temp dir, driven
//! with the boo-ipc client. Never touches `~/.boo`.
#![cfg(unix)]

use boo_app::{AppHandler, AppState, BooPaths, HeadlessFrontend, LoadOptions, ProcessStatus};
use boo_ipc::server::{Config, Handler, Server};
use boo_ipc::{request, Message, MessageExt};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);
const FIXTURE_PANE_A: &str = "AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA";
const FIXTURE_PANE_B: &str = "BBBBBBBB-BBBB-4BBB-8BBB-BBBBBBBBBBBB";
const UNKNOWN_TAB: &str = "EEEEEEEE-EEEE-4EEE-8EEE-EEEEEEEEEEEE";

/// A temp dir removed on drop: `home/` for `~`, `s` for the socket.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("booapp-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        TempDir(dir)
    }

    fn home(&self) -> PathBuf {
        self.0.join("home")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct App {
    _dir: TempDir,
    server: Server,
    handler: Arc<AppHandler>,
}

impl App {
    fn start(options: LoadOptions) -> App {
        Self::start_in(TempDir::new(), options)
    }

    fn start_in(dir: TempDir, options: LoadOptions) -> App {
        Self::start_with(dir, options, HeadlessFrontend::new())
    }

    fn start_with(dir: TempDir, options: LoadOptions, frontend: HeadlessFrontend) -> App {
        let state = AppState::load(BooPaths::new(dir.home()), &options);
        let handler = AppHandler::new(state, Box::new(frontend));
        let server = Server::start(dir.0.join("s"), Arc::clone(&handler) as Arc<dyn Handler>, Config::default())
            .expect("server starts");
        handler.attach(server.events());
        App { _dir: dir, server, handler }
    }

    fn fixture() -> App {
        Self::start(LoadOptions { save: false, session_file: Some(fixture_path()) })
    }

    fn socket(&self) -> &Path {
        self.server.path()
    }

    fn call(&self, message: Value) -> Message {
        let Value::Object(message) = message else { panic!("not an object") };
        request(&message, self.socket(), TIMEOUT).expect("request succeeds")
    }

    fn control(&self, cmd: &str, mut args: Value) -> Message {
        args["cmd"] = json!(cmd);
        self.call(args)
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.server.stop();
    }
}

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/session.json")
}

fn ok(reply: &Message) -> bool {
    reply.bool("ok") == Some(true)
}

fn error(reply: &Message) -> &str {
    assert!(!ok(reply), "expected an error: {reply:?}");
    reply.str("error").unwrap_or_default()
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

// MARK: Status registry

#[test]
fn set_and_list_status() {
    let app = App::start(LoadOptions::default());
    let pid = std::process::id() as i32;
    let reply = app
        .call(json!({"cmd": "set_status", "pid": pid, "name": "claude", "category": "agent", "metadata": {"k": "v"}}));
    assert!(ok(&reply), "{reply:?}");
    let reply = app.call(json!({"cmd": "list_status"}));
    assert_eq!(
        reply.get("processes"),
        Some(&json!([{"pid": pid, "name": "claude", "category": "agent", "metadata": {"k": "v"}}]))
    );

    let dead = i32::MAX - 7;
    let reply = app.call(json!({"cmd": "set_status", "pid": dead, "name": "x"}));
    assert_eq!(error(&reply), format!("process {dead} not found"));

    assert!(ok(&app.call(json!({"cmd": "clear_status", "pid": pid}))));
    assert!(ok(&app.call(json!({"cmd": "clear_status", "pid": pid}))), "clearing twice is fine");
    assert_eq!(app.call(json!({"cmd": "list_status"})).get("processes"), Some(&json!([])));
}

#[test]
fn sweep_drops_dead_processes() {
    let app = App::start(LoadOptions::default());
    let pid = std::process::id() as i32;
    app.handler.with_state(|state| {
        for pid in [pid, i32::MAX - 7] {
            let name = "p".to_string();
            state.status.set(ProcessStatus { pid, name, category: "unknown".into(), metadata: BTreeMap::new() });
        }
    });
    assert!(app.handler.sweep());
    let processes = app.call(json!({"cmd": "list_status"}));
    assert_eq!(processes.objects("processes").unwrap().len(), 1);
    assert!(!app.handler.sweep());
}

#[test]
fn statusbar_segments_leave_with_their_client() {
    let app = App::start(LoadOptions::default());
    let mut client = Client::connect(app.socket());
    let reply = client.call(json!({"cmd": "statusbar.set", "id": "build", "text": "ok", "icon": "hammer"}));
    assert!(ok(&reply), "{reply:?}");
    let list = app.call(json!({"cmd": "statusbar.list"}));
    assert_eq!(
        list.get("segments"),
        Some(&json!([{"id": "build", "text": "ok", "icon": "hammer", "position": "right", "priority": 50}]))
    );
    drop(client);
    for _ in 0..50 {
        if app.call(json!({"cmd": "statusbar.list"})).get("segments") == Some(&json!([])) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("segment outlived its client");
}

// MARK: Context, theme, settings

#[test]
fn get_context_reports_the_focused_terminal() {
    let app = App::fixture();
    let reply = app.call(json!({"cmd": "get_context"}));
    let context = reply.object("context").expect("context");
    assert_eq!(context.str("cwd"), Some("/tmp"));
    assert_eq!(context.int("pane_count"), Some(2));
    assert_eq!(context.int("tab_count"), Some(1));
    assert_eq!(context.bool("is_remote"), Some(false));
    assert_eq!(context.str("environment"), Some("local"));
    assert_eq!(context.str("terminal_id"), context.str("pane_id"));
    assert!(context.get("process_pid").is_none());
}

#[test]
fn theme_settings_and_tmux_mode() {
    let app = App::start(LoadOptions::default());
    let theme = app.call(json!({"cmd": "get_theme"}));
    assert!(theme.object("theme").unwrap().str("name").is_some());
    let themes = app.call(json!({"cmd": "list_themes"}));
    assert!(themes.get("themes").and_then(Value::as_array).is_some_and(|list| !list.is_empty()));
    let settings = app.call(json!({"cmd": "get_settings"}));
    let settings = settings.object("settings").unwrap();
    assert_eq!(settings.str("cursor_style"), Some("block"));
    assert_eq!(settings.bool("agent_browser_mcp"), Some(false));
    assert_eq!(settings.bool("auto_theme"), Some(true), "nothing stored: follow the system");
    assert!(ok(&app.control("set_theme", json!({"name": "Tokyo Night"}))));
    let settings = app.call(json!({"cmd": "get_settings"}));
    let settings = settings.object("settings").unwrap();
    assert_eq!(settings.bool("auto_theme"), Some(false), "a picked theme stays");
    assert_eq!(settings.str("theme_name"), Some("Tokyo Night"));

    assert!(ok(&app.call(json!({"cmd": "tmux_mode", "mode": "never"}))));
    assert_eq!(app.call(json!({"cmd": "tmux_mode"})).str("mode"), Some("never"));
    assert_eq!(error(&app.call(json!({"cmd": "tmux_mode", "mode": "bogus"}))), "mode is always, ask or never");
}

// MARK: Events

#[test]
fn subscribers_get_focus_workspace_and_theme_events() {
    let app = App::fixture();
    let mut subscriber = Client::connect(app.socket());
    let reply = subscriber.call(json!({"cmd": "subscribe", "events": ["*"]}));
    assert!(ok(&reply), "{reply:?}");

    assert!(ok(&app.control("focus_pane", json!({"direction": "right"}))));
    let event = subscriber.line();
    assert_eq!(event.str("event"), Some("focus_changed"));
    assert_eq!(event.object("data").unwrap().str("pane_id"), Some(FIXTURE_PANE_B));

    assert!(ok(&app.control("switch_workspace", json!({"index": 1}))));
    let event = subscriber.line();
    assert_eq!(event.str("event"), Some("workspace_switched"));
    assert_eq!(event.object("data").unwrap().str("workspace_id"), Some("33333333-3333-4333-8333-333333333333"));

    let names: Vec<String> = boo_app::themes::names().iter().map(|name| name.to_string()).collect();
    let current = app.call(json!({"cmd": "get_theme"})).object("theme").unwrap().str("name").unwrap().to_string();
    let other = names.iter().find(|name| **name != current).unwrap();
    assert_eq!(app.control("set_theme", json!({"name": other})).str("theme"), Some(other.as_str()));
    let first = subscriber.line();
    assert_eq!(first.str("event"), Some("settings_changed"));
    assert_eq!(first.object("data").unwrap().str("topic"), Some("theme"));
    let second = subscriber.line();
    assert_eq!(second.str("event"), Some("theme_changed"));
    assert_eq!(second.object("data").unwrap().str("name"), Some(other.as_str()));
}

// MARK: Control commands

#[test]
fn session_fixture_loads_and_skips_missing_folders() {
    let app = App::fixture();
    let reply = app.control("get_workspaces", json!({}));
    let workspaces = reply.objects("workspaces").unwrap();
    let names: Vec<&str> = workspaces.iter().map(|workspace| workspace.str("name").unwrap()).collect();
    assert_eq!(names, ["fixture", "root"]);
    assert_eq!(workspaces[0].bool("is_active"), Some(true));
    assert_eq!(workspaces[0].int("pane_count"), Some(2));

    let state = app.control("get_state", json!({}));
    let panes = state.objects("panes").unwrap();
    assert_eq!(panes.iter().map(|pane| pane.str("id").unwrap()).collect::<Vec<_>>(), [FIXTURE_PANE_A, FIXTURE_PANE_B]);
    assert_eq!(panes[1].objects("tabs").unwrap()[1].bool("active"), Some(true));
    assert_eq!(state.get("agents"), Some(&json!([])));
}

#[test]
fn layout_commands_split_focus_zoom_close() {
    let app = App::fixture();
    let layout = app.control("get_layout", json!({}));
    assert_eq!(layout.str("active_pane"), Some(FIXTURE_PANE_A));
    assert_eq!(layout.get("zoomed_pane"), Some(&Value::Null));
    assert_eq!(layout.object("tree").unwrap().str("direction"), Some("horizontal"));
    let frame = layout.objects("panes").unwrap()[0].object("frame").unwrap();
    assert_eq!(frame.get("width"), Some(&json!(500.0)));

    let split = app.control("split_pane", json!({"direction": "down", "command": "htop"}));
    assert_eq!(split.bool("started"), Some(true));
    let new_pane = split.str("pane_id").unwrap().to_string();
    assert_eq!(app.control("get_layout", json!({})).str("active_pane"), Some(new_pane.as_str()));
    let screen = app.control("get_screen", json!({"pane_id": new_pane}));
    assert_eq!(screen.str("text"), Some("htop\n"));

    assert_eq!(app.control("zoom_pane", json!({})).bool("zoomed"), Some(true));
    assert_eq!(app.control("get_layout", json!({})).str("zoomed_pane"), Some(new_pane.as_str()));
    assert_eq!(app.control("zoom_pane", json!({})).bool("zoomed"), Some(false));

    let focus = app.control("focus_pane", json!({"direction": "next"}));
    assert_eq!(focus.str("active_pane"), Some(FIXTURE_PANE_B));
    assert_eq!(
        error(&app.control("focus_pane", json!({"direction": "sideways"}))),
        "direction must be left, right, up or down"
    );

    let closed = app.control("close_pane", json!({"pane_id": new_pane}));
    assert!(ok(&closed), "{closed:?}");
    assert_eq!(error(&app.control("close_pane", json!({"pane_id": new_pane}))), "pane not found");
    assert!(ok(&app.control("close_pane", json!({"pane_id": FIXTURE_PANE_B}))));
    assert_eq!(error(&app.control("close_pane", json!({}))), "cannot close the only pane");
}

#[test]
fn tabs_text_and_keys() {
    let app = App::fixture();
    let tab = app.control("new_tab", json!({"command": "make test"}));
    let tab_id = tab.str("tab_id").unwrap().to_string();
    let screen = app.control("get_screen", json!({"tab_id": tab_id}));
    assert_eq!(screen.str("text"), Some("make test\n"));
    assert_eq!(screen.str("cwd"), Some("/tmp"));

    assert!(ok(&app.control("send_text", json!({"text": "ls", "submit": true, "pane_id": FIXTURE_PANE_A}))));
    assert!(ok(&app.control("send_key", json!({"key": "ctrl_c"}))));
    let screen = app.control("get_screen", json!({}));
    assert_eq!(screen.str("text"), Some("make test\nls\n\u{3}"));
    assert_eq!(error(&app.control("send_key", json!({"key": "f13"}))), "unknown key: f13");
    assert_eq!(error(&app.control("send_text", json!({}))), "missing text");

    assert!(ok(&app.control("select_tab", json!({"index": 0}))));
    assert_eq!(error(&app.control("select_tab", json!({"index": 9}))), "tab index out of range");
    assert_eq!(
        error(&app.control("get_screen", json!({"tab_id": UNKNOWN_TAB}))),
        "no open terminal tab with that tab_id"
    );
}

#[test]
fn workspaces_windows_and_unknown_commands() {
    let app = App::fixture();
    assert_eq!(error(&app.control("switch_workspace", json!({"index": 5}))), "index out of range");
    assert_eq!(error(&app.control("switch_workspace", json!({}))), "missing index or id");
    assert!(ok(&app.control("new_workspace", json!({"path": "/"}))));
    assert_eq!(app.control("get_workspaces", json!({})).objects("workspaces").unwrap().len(), 3);

    let moved = app.control("move_workspace_to_new_window", json!({"index": 0}));
    assert_eq!(moved.int("windows"), Some(2));
    let pinned = app.control("move_workspace_to_new_window", json!({}));
    assert_eq!(error(&pinned), "workspace cannot move (pinned, last, or out of range)");
    assert_eq!(app.control("merge_all_windows", json!({})).int("workspaces"), Some(3));
    assert_eq!(app.control("new_window", json!({})).int("windows"), Some(2));

    let app_layout = app.control("get_layout", json!({"scope": "app"}));
    assert_eq!(app_layout.str("scope"), Some("app"));
    assert_eq!(app_layout.objects("windows").unwrap().len(), 2);

    assert_eq!(app.control("toggle_sidebar", json!({})).bool("visible"), Some(false));
    assert_eq!(error(&app.control("set_theme", json!({"name": "Nope"}))), "unknown theme: Nope");
    assert_eq!(error(&app.control("frobnicate", json!({}))), "unknown command: frobnicate");
    assert_eq!(error(&app.control("task_status", json!({}))), "missing tab_id");
}

// MARK: Session files

#[test]
fn read_only_never_writes_and_save_round_trips() {
    let dir = TempDir::new();
    let session = dir.0.join("session.json");
    std::fs::copy(fixture_path(), &session).unwrap();
    let before = std::fs::read(&session).unwrap();
    let home = dir.home();
    {
        let app = App::start_in(dir, LoadOptions { save: false, session_file: Some(session.clone()) });
        assert!(ok(&app.control("new_workspace", json!({"path": "/"}))));
        assert!(ok(&app.call(json!({"cmd": "tmux_mode", "mode": "never"}))));
        assert!(!app.handler.save().unwrap());
        assert_eq!(std::fs::read(&session).unwrap(), before);
        assert!(!home.join(".boo").exists(), "read-only mode wrote under ~/.boo");
    }

    let dir = TempDir::new();
    let session = dir.0.join("session.json");
    std::fs::copy(fixture_path(), &session).unwrap();
    let options = LoadOptions { save: true, session_file: Some(session.clone()) };
    let paths = BooPaths::new(dir.home());
    let app = App::start_in(dir, options.clone());
    assert!(ok(&app.control("new_workspace", json!({"path": "/"}))));
    assert!(app.handler.save().unwrap());
    let reloaded = AppState::load(paths, &options);
    assert_eq!(reloaded.windows[0].workspaces.len(), 3);
}

// MARK: Agents

/// The active tab of a fixture pane.
#[test]
fn open_panel_splits_once_then_focuses_the_island() {
    let app = App::fixture();
    let opened = app.control("open_panel", json!({"panel": "git", "title": "Git", "direction": "down"}));
    assert_eq!(opened.bool("created"), Some(true));
    let pane = opened.str("pane_id").unwrap().to_string();
    let layout = app.control("get_layout", json!({}));
    assert_eq!(layout.str("active_pane"), Some(pane.as_str()));
    let entry = layout.objects("panes").unwrap().into_iter().find(|p| p.str("id") == Some(pane.as_str())).unwrap();
    let tabs = entry.objects("tabs").unwrap();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].str("panel"), Some("git"));
    assert_eq!(tabs[0].str("title"), Some("Git"));
    assert_eq!(tabs[0].str("type"), Some("pluginView"));

    app.control("focus_pane", json!({"pane_id": FIXTURE_PANE_A}));
    let again = app.control("open_panel", json!({"panel": "git"}));
    assert_eq!(again.bool("created"), Some(false));
    assert_eq!(again.str("pane_id"), Some(pane.as_str()));
    assert_eq!(app.control("get_layout", json!({})).str("active_pane"), Some(pane.as_str()));
    assert!(!ok(&app.control("open_panel", json!({}))));
}

fn active_tab(app: &App, pane: &str) -> String {
    let layout = app.control("get_layout", json!({}));
    let panes = layout.objects("panes").unwrap();
    let pane = panes.iter().find(|entry| entry.str("id") == Some(pane)).unwrap();
    let tabs = pane.objects("tabs").unwrap();
    let tab = tabs.iter().find(|tab| tab.bool("active") == Some(true)).unwrap_or(&tabs[0]);
    tab.str("id").unwrap().to_string()
}

#[test]
fn agent_events_fill_the_inbox() {
    let app = App::fixture();
    let reply = app.control("agent_event", json!({"event": "prompt", "pane_id": FIXTURE_PANE_A}));
    assert!(ok(&reply), "{reply:?}");
    assert_eq!(reply.str("state"), Some("working"));
    assert_eq!(error(&app.control("agent_event", json!({"event": "prompt", "tab_id": UNKNOWN_TAB}))), "tab not found");

    let inbox = app.control("agent_inbox", json!({}));
    assert!(ok(&inbox), "{inbox:?}");
    let items = inbox.objects("items").unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].str("tab_id"), Some(active_tab(&app, FIXTURE_PANE_A).as_str()));
    assert_eq!(items[0].str("agent"), Some("claude"));
    assert_eq!(items[0].str("state"), Some("working"));
    assert!(items[0].str("handle").is_some_and(|handle| handle.starts_with('t')), "{items:?}");

    let reply = app.control("agent_event", json!({"event": "stop", "pane_id": FIXTURE_PANE_A}));
    assert_eq!(reply.str("state"), Some("done"));
    assert!(app.control("agent_jump", json!({"tab_id": active_tab(&app, FIXTURE_PANE_A)})).bool("ok").is_some());
    assert_eq!(
        error(
            &app.control("agent_respond", json!({"tab_id": active_tab(&app, FIXTURE_PANE_A), "response": "approve"}))
        ),
        "the agent is not waiting for an answer"
    );
}

#[test]
fn agents_message_each_other_by_handle() {
    let app = App::fixture();
    let receiver = active_tab(&app, FIXTURE_PANE_A);
    assert!(ok(&app.control("agent_event", json!({"event": "stop", "pane_id": FIXTURE_PANE_A}))));
    assert!(ok(&app.control("agent_event", json!({"event": "prompt", "pane_id": FIXTURE_PANE_B}))));
    let items = app.control("agent_inbox", json!({}));
    let handle = items
        .objects("items")
        .unwrap()
        .into_iter()
        .find(|item| item.str("tab_id") == Some(receiver.as_str()))
        .and_then(|item| item.str("handle").map(str::to_string))
        .unwrap();

    assert_eq!(
        error(&app.control("agent_send", json!({"to": "t99", "text": "hi", "pane_id": FIXTURE_PANE_B}))),
        "no agent t99 (list_agents shows handles)"
    );
    let empty = app.control("agent_send", json!({"to": handle, "text": "", "pane_id": FIXTURE_PANE_B}));
    assert_eq!(error(&empty), "text is empty");
    let sent = app.control("agent_send", json!({"to": handle, "text": "look at this", "pane_id": FIXTURE_PANE_B}));
    assert!(ok(&sent), "{sent:?}");
    assert_eq!(sent.str("status"), Some("delivered"));
    let screen = app.control("get_screen", json!({"tab_id": receiver}));
    assert!(screen.str("text").unwrap().contains("look at this"), "{screen:?}");

    let messages = app.control("agent_messages", json!({"pane_id": FIXTURE_PANE_B}));
    assert!(ok(&messages), "{messages:?}");
    assert!(messages.get("messages").is_some_and(Value::is_array));

    let own =
        app.control("agent_close", json!({"tab_id": active_tab(&app, FIXTURE_PANE_B), "pane_id": FIXTURE_PANE_B}));
    assert_eq!(error(&own), "that is your own tab");
    let unknown = app.control("agent_close", json!({"tab_id": UNKNOWN_TAB, "pane_id": FIXTURE_PANE_B}));
    assert_eq!(error(&unknown), format!("no open tab {UNKNOWN_TAB}"));
}

#[test]
fn send_to_agent_pastes_into_the_nearest_agent() {
    let app = App::fixture();
    let handoff = |args: Value| match args {
        Value::Object(map) => app.handler.control("agent_handoff", &map),
        _ => unreachable!(),
    };
    let source = active_tab(&app, FIXTURE_PANE_A);
    assert_eq!(error(&handoff(json!({"text": "boom", "tab_id": source}))), "no coding agent to send to");
    assert!(ok(&app.control("agent_event", json!({"event": "stop", "pane_id": FIXTURE_PANE_B}))));
    let agent = active_tab(&app, FIXTURE_PANE_B);
    let before = app.control("get_screen", json!({"tab_id": agent})).str("text").unwrap_or_default().to_string();
    assert!(!error(&handoff(json!({"text": "  ", "tab_id": source}))).is_empty());

    let sent =
        handoff(json!({"text": "error: boom", "command": "make", "exit_code": 2, "tab_id": source, "cwd": "/srv/app"}));
    assert!(ok(&sent), "{sent:?}");
    assert_eq!(sent.str("tab_id"), Some(agent.as_str()));
    let screen = app.control("get_screen", json!({"tab_id": agent})).str("text").unwrap().to_string();
    let pasted = &screen[before.len()..];
    assert_eq!(pasted, "Output of `make` (exit code 2) in /srv/app:\n```\nerror: boom\n```\n");
    assert_eq!(app.control("get_layout", json!({})).str("active_pane"), Some(FIXTURE_PANE_B));
}

#[test]
fn handoff_targets_list_the_agents_and_to_picks_one() {
    let app = App::fixture();
    let call = |cmd: &str, args: Value| match args {
        Value::Object(map) => app.handler.control(cmd, &map),
        _ => unreachable!(),
    };
    let source = active_tab(&app, FIXTURE_PANE_A);
    let none = call("agent_handoff_targets", json!({"tab_id": source}));
    assert!(ok(&none), "{none:?}");
    assert_eq!(none.get("targets"), Some(&json!([])));
    assert_eq!(none.get("source_known"), Some(&json!(true)));
    assert!(ok(&app.control("agent_event", json!({"event": "stop", "pane_id": FIXTURE_PANE_B}))));
    let agent = active_tab(&app, FIXTURE_PANE_B);
    let listed = call("agent_handoff_targets", json!({"tab_id": source}));
    let targets = listed.objects("targets").unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].str("tab_id"), Some(agent.as_str()));
    assert!(!targets[0].str("label").unwrap_or_default().is_empty());
    let stranger = call("agent_handoff_targets", json!({"tab_id": UNKNOWN_TAB}));
    assert_eq!(stranger.get("source_known"), Some(&json!(false)));
    assert_eq!(stranger.objects("targets").unwrap().len(), 1);

    let wrong = call("agent_handoff", json!({"text": "boom", "tab_id": source, "to": source}));
    assert!(error(&wrong).starts_with("that agent cannot receive this"), "{wrong:?}");
    let sent = call("agent_handoff", json!({"text": "boom", "tab_id": source, "to": agent}));
    assert!(ok(&sent), "{sent:?}");
    assert_eq!(sent.str("tab_id"), Some(agent.as_str()));
}

#[test]
fn agent_state_changes_reach_subscribers_and_closed_tabs_leave() {
    let app = App::fixture();
    let mut subscriber = Client::connect(app.socket());
    assert!(ok(&subscriber.call(json!({"cmd": "subscribe", "events": ["agent_state_changed"]}))));
    let pane = app.control("split_pane", json!({"direction": "down"})).str("pane_id").unwrap().to_string();
    let tab = active_tab(&app, &pane);

    assert!(ok(&app.control("agent_event", json!({"event": "prompt", "tab_id": tab}))));
    let event = subscriber.line();
    assert_eq!(event.str("event"), Some("agent_state_changed"));
    let data = event.object("data").unwrap();
    assert_eq!(data.str("tab_id"), Some(tab.as_str()));
    assert_eq!(data.str("state"), Some("working"));
    assert_eq!(data.get("previous"), Some(&Value::Null));
    assert_eq!(data.bool("owned"), Some(false));

    assert!(ok(&app.control("close_pane", json!({"pane_id": pane}))));
    let event = subscriber.line();
    let data = event.object("data").unwrap();
    assert_eq!(data.str("state"), Some("ended"));
    assert_eq!(data.str("previous"), Some("working"));
    assert!(app.control("agent_inbox", json!({})).objects("items").unwrap().is_empty());
}

// MARK: Agent tasks, recipes and the orchestrator's reads

/// An app on an empty session whose frontend answers approvals with `approve`.
fn task_app(approve: bool) -> (App, Arc<std::sync::Mutex<Vec<String>>>) {
    let frontend = HeadlessFrontend::new().confirming(approve);
    let prompts = frontend.prompts();
    let app = App::start_with(TempDir::new(), LoadOptions { save: false, session_file: None }, frontend);
    (app, prompts)
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().expect("git runs");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A git repo on `main` with one commit, inside the app's temp home.
fn temp_repo(app: &App) -> PathBuf {
    let repo = app._dir.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(&repo, &["config", key, value]);
    }
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    repo
}

/// Starts a worktree task in `repo` and commits a file in it.
fn start_task(app: &App, repo: &Path) -> (String, PathBuf) {
    let reply = app.control("new_agent_task", json!({"name": "Fix bug", "prompt": "fix it", "repo": repo}));
    assert!(ok(&reply), "{reply:?}");
    assert_eq!(reply.str("branch"), Some("boo/fix-bug"));
    assert_eq!(reply.str("name"), Some("Fix bug"));
    assert_eq!(reply.str("agent"), Some("claude"));
    let path = PathBuf::from(reply.str("path").unwrap());
    assert_eq!(path.file_name().and_then(|name| name.to_str()), Some("fix-bug"));
    std::fs::write(path.join("b.txt"), "two\n").unwrap();
    git(&path, &["add", "."]);
    git(&path, &["commit", "-q", "-m", "second"]);
    (reply.str("tab_id").unwrap().to_string(), path)
}

#[test]
fn new_agent_task_opens_a_worktree_and_reports_its_status_and_diff() {
    let (app, prompts) = task_app(false);
    let repo = temp_repo(&app);
    let (tab, path) = start_task(&app, &repo);
    assert!(path.starts_with(app._dir.home()), "worktree under the temp home: {path:?}");
    let screen = app.control("get_screen", json!({"tab_id": tab}));
    assert!(screen.str("text").unwrap().contains("claude"), "{screen:?}");
    let workspaces = app.control("get_workspaces", json!({}));
    assert!(format!("{workspaces:?}").contains("Fix bug"));

    let status = app.control("task_status", json!({"tab_id": tab}));
    assert!(ok(&status), "{status:?}");
    assert_eq!(status.str("branch"), Some("boo/fix-bug"));
    assert_eq!(status.str("target"), Some("main"));
    assert_eq!(status.int("ahead"), Some(1));
    assert_eq!(status.int("behind"), Some(0));
    assert_eq!(status.bool("dirty"), Some(false));
    assert_eq!(status.bool("mergeable"), Some(true));
    assert_eq!(status.get("blocker"), Some(&Value::Null));
    assert_eq!(status.str("tab_id"), Some(tab.as_str()));
    assert!(status.str("workspace_id").is_some());

    let diff = app.control("task_diff", json!({"tab_id": tab}));
    assert!(ok(&diff), "{diff:?}");
    assert_eq!(diff.str("base"), Some("main"));
    let files = diff.objects("files").unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(
        (files[0].str("path"), files[0].str("status"), files[0].int("additions")),
        (Some("b.txt"), Some("added"), Some(1))
    );
    assert!(diff.str("diff").unwrap().contains("+two"));
    assert_eq!(diff.bool("truncated"), Some(false));
    let stat = app.control("task_diff", json!({"tab_id": tab, "stat_only": true}));
    assert!(stat.get("diff").is_none() && stat.int("additions") == Some(1));

    // The default frontend can't ask, so a merge is refused and nothing changes.
    let merge = app.control("merge_task", json!({"tab_id": tab, "summary": "done"}));
    assert_eq!(error(&merge), "The user denied merge_task");
    assert_eq!(merge.str("tab_id"), Some(tab.as_str()));
    let asked = prompts.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].contains("boo/fix-bug") && asked[0].ends_with("\n\nAgent: done"), "{asked:?}");
    assert!(path.exists());
    assert!(!repo.join("b.txt").exists());

    let events = app.control("wait_for_events", json!({"since": 0, "timeout": 0}));
    let kinds: Vec<&str> = events.objects("events").unwrap().iter().filter_map(|event| event.str("type")).collect();
    assert_eq!(kinds, ["task_spawned", "approval_resolved"]);
    let resolved = events.objects("events").unwrap()[1].clone();
    assert_eq!((resolved.str("cmd"), resolved.str("outcome")), (Some("merge_task"), Some("denied")));
}

#[test]
fn approved_merge_lands_the_branch_and_closes_the_task() {
    let (app, prompts) = task_app(true);
    let repo = temp_repo(&app);
    let (tab, path) = start_task(&app, &repo);
    let merge = app.control("merge_task", json!({"tab_id": tab}));
    assert!(ok(&merge), "{merge:?}");
    assert_eq!(merge.int("merged"), Some(1));
    assert_eq!(merge.str("target"), Some("main"));
    assert_eq!(prompts.lock().unwrap().len(), 1);
    assert_eq!(std::fs::read_to_string(repo.join("b.txt")).unwrap(), "two\n");
    assert!(!path.exists(), "the merged worktree is removed");
    assert_eq!(error(&app.control("task_status", json!({"tab_id": tab}))), "no tab with that tab_id");
    let events = app.control("wait_for_events", json!({"since": 0, "timeout": 0}));
    let events = events.objects("events").unwrap();
    let resolved = events.iter().find(|event| event.str("type") == Some("approval_resolved")).unwrap();
    assert_eq!((resolved.str("outcome"), resolved.str("result")), (Some("allowed"), Some("ok")));
}

#[test]
fn approved_discard_removes_the_worktree() {
    let (app, _) = task_app(true);
    let repo = temp_repo(&app);
    let (tab, path) = start_task(&app, &repo);
    let discard = app.control("discard_task", json!({"tab_id": tab}));
    assert!(ok(&discard), "{discard:?}");
    assert!(discard.contains_key("restore"));
    assert!(!path.exists());
    assert!(!repo.join("b.txt").exists());
}

#[test]
fn task_commands_need_a_task_tab() {
    let (app, prompts) = task_app(true);
    assert_eq!(error(&app.control("task_status", json!({}))), "missing tab_id");
    assert_eq!(error(&app.control("task_diff", json!({"tab_id": UNKNOWN_TAB}))), "no tab with that tab_id");
    assert_eq!(error(&app.control("merge_task", json!({"tab_id": "t9"}))), "no agent t9 (list_agents shows handles)");
    let repo = temp_repo(&app);
    let opened = app.control("new_workspace", json!({"path": repo}));
    assert!(ok(&opened), "{opened:?}");
    let layout = app.control("get_layout", json!({}));
    let pane = layout.objects("panes").unwrap()[0].str("id").unwrap().to_string();
    let tab = active_tab(&app, &pane);
    let reply = app.control("discard_task", json!({"tab_id": tab}));
    assert!(error(&reply).ends_with("is not an agent task worktree"), "{reply:?}");
    assert!(prompts.lock().unwrap().is_empty(), "a plain checkout is never offered for approval");
    assert_eq!(error(&app.control("new_agent_task", json!({}))), "missing name or prompt");
    assert_eq!(
        error(&app.control("new_agent_task", json!({"prompt": "x", "agent": "nope"}))),
        "agent must be one of claude, codex, opencode, copilot, pi, hermes"
    );
}

#[test]
fn helper_agents_open_beside_their_caller() {
    let app = App::fixture();
    let shown = active_tab(&app, FIXTURE_PANE_A);
    let helper = app
        .control("new_agent_task", json!({"prompt": "review the diff", "worktree": false, "pane_id": FIXTURE_PANE_A}));
    assert!(ok(&helper), "{helper:?}");
    assert_eq!(helper.str("pane_id"), Some(FIXTURE_PANE_A));
    assert_eq!(helper.str("path"), Some("/tmp"));
    assert_eq!(active_tab(&app, FIXTURE_PANE_A), shown, "the caller's tab stays in front");
    let screen = app.control("get_screen", json!({"tab_id": helper.str("tab_id").unwrap()}));
    assert!(screen.str("text").unwrap().contains("'review the diff'"), "{screen:?}");

    let split = app.control("new_agent_task", json!({"prompt": "run tests", "worktree": false}));
    assert!(ok(&split), "{split:?}");
    let pane = split.str("pane_id").unwrap();
    assert!(pane != FIXTURE_PANE_A && pane != FIXTURE_PANE_B);
}

#[test]
fn get_view_describes_the_shown_panes() {
    let app = App::fixture();
    // Like Swift's, the socket doesn't take get_view: the web remote does.
    assert_eq!(error(&app.control("get_view", json!({}))), "unknown command: get_view");
    let view = app.handler.control("get_view", &Message::new());
    assert!(ok(&view), "{view:?}");
    assert_eq!(view.str("active"), Some(FIXTURE_PANE_A));
    assert_eq!(view.bool("zoomed"), Some(false));
    let layout = view.object("layout").unwrap();
    assert_eq!(layout.str("dir"), Some("h"));
    assert_eq!(layout.object("a").unwrap().str("id"), Some(FIXTURE_PANE_A));
    let pane = view.object("panes").unwrap().object(FIXTURE_PANE_B).unwrap();
    assert_eq!((pane.int("tabs"), pane.str("kind"), pane.str("cwd")), (Some(2), Some("terminal"), Some("/")));
}

#[test]
fn recipes_list_and_run() {
    let app = App::start(LoadOptions { save: false, session_file: None });
    let recipes = app._dir.home().join(".boo").join("recipes");
    std::fs::create_dir_all(&recipes).unwrap();
    let folder = app._dir.home();
    let recipe = json!({"name": "Dev", "folder": folder, "layout": {"split": "right",
        "a": {"tabs": [{"command": "echo hi"}]}, "b": {"tabs": [{"env": {"PORT": "4000"}}, {}]}}});
    std::fs::write(recipes.join("dev.json"), recipe.to_string()).unwrap();

    let list = app.control("list_recipes", json!({}));
    assert!(ok(&list), "{list:?}");
    let entries = list.objects("recipes").unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].str("name"), Some("dev"));
    assert_eq!(entries[0].str("folder"), folder.to_str());

    let run = app.control("run_recipe", json!({"name": "dev"}));
    assert!(ok(&run), "{run:?}");
    assert_eq!(run.str("name"), Some("Dev"));
    let view = app.handler.control("get_view", &Message::new());
    let panes = view.object("panes").unwrap();
    assert_eq!(panes.len(), 2);
    let texts: Vec<&str> = panes.values().filter_map(|pane| pane.get("text").and_then(Value::as_str)).collect();
    assert!(texts.iter().any(|text| text.contains("echo hi")), "{texts:?}");
    assert!(texts.iter().any(|text| text.contains("export PORT='4000'")), "{texts:?}");

    assert_eq!(error(&app.control("run_recipe", json!({}))), "run_recipe needs name or path");
    assert!(!ok(&app.control("run_recipe", json!({"name": "missing"}))));
}

#[test]
fn wait_for_events_holds_until_an_event_or_the_timeout() {
    let app = App::fixture();
    let started = std::time::Instant::now();
    let empty = app.control("wait_for_events", json!({"timeout": 0.3}));
    assert!(started.elapsed() >= Duration::from_millis(250));
    assert_eq!((empty.int("seq"), empty.objects("events").unwrap().len()), (Some(0), 0));

    let socket = app.socket().to_path_buf();
    let waiting = std::thread::spawn(move || {
        let message = json!({"cmd": "wait_for_events", "since": 0, "timeout": 5}).as_object().cloned().unwrap();
        request(&message, &socket, TIMEOUT).unwrap()
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(ok(&app.control("new_agent_task", json!({"prompt": "x", "worktree": false}))));
    let woke = waiting.join().unwrap();
    assert_eq!(woke.int("seq"), Some(1));
    assert_eq!(woke.objects("events").unwrap()[0].str("type"), Some("task_spawned"));
}

#[test]
fn agent_timeline_needs_a_session() {
    let app = App::fixture();
    assert_eq!(error(&app.control("agent_timeline", json!({}))), "missing tab_id or session_id");
    let tab = active_tab(&app, FIXTURE_PANE_A);
    assert_eq!(error(&app.control("agent_timeline", json!({"tab_id": tab}))), "no session for this tab");
    assert_eq!(
        error(&app.control("agent_timeline", json!({"session_id": "no-such-session"}))),
        "no transcript for session no-such-session"
    );
}

#[test]
fn agent_timeline_reads_the_transcript() {
    if std::env::var_os("CLAUDE_CONFIG_DIR").is_some() {
        return; // The transcript is looked up there, not in the test's home.
    }
    let app = App::fixture();
    let project = app._dir.home().join(".claude/projects/-repo");
    std::fs::create_dir_all(&project).unwrap();
    let lines = [
        json!({"type": "user", "sessionId": "s1", "timestamp": "2026-01-01T10:00:00Z",
            "message": {"content": "first"}}),
        json!({"type": "user", "timestamp": "2026-01-01T10:01:00Z", "message": {"content": "second"}}),
        json!({"type": "assistant", "timestamp": "2026-01-01T10:01:30Z", "message": {"id": "m1",
            "model": "claude-sonnet-4-5", "usage": {"input_tokens": 10, "output_tokens": 2},
            "content": [{"type": "tool_use", "id": "t", "name": "Bash", "input": {"command": "ls"}}]}}),
    ];
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(project.join("s1.jsonl"), text).unwrap();
    let reply = app.control("agent_timeline", json!({"session_id": "s1", "turns": 1}));
    assert!(ok(&reply), "{reply:?}");
    assert_eq!(reply["prompts"], json!(2));
    assert_eq!(reply["tool_calls"], json!(1));
    assert_eq!(reply["session_id"], json!("s1"));
    assert_eq!(reply["turns"].as_array().map(Vec::len), Some(1));
    assert_eq!(reply["turns"][0]["prompt"], json!("second"));
    assert_eq!(reply["turns"][0]["duration"], json!(30.0));
}

/// Swift's `returnToCaller`: a task that opens its own workspace shows it,
/// then the window goes back to the caller's workspace on a later tick.
#[test]
fn a_task_in_its_own_workspace_returns_to_the_caller() {
    let (app, _) = task_app(true);
    let repo = temp_repo(&app);
    assert!(ok(&app.control("new_workspace", json!({"path": repo}))));
    let shown = || app.handler.with_state(|state| state.active_workspace().map(|space| space.id));
    let caller_workspace = shown().unwrap();
    // A tmux workspace takes no helper tabs, so the task gets its own workspace.
    app.handler.with_state(|state| {
        state.window_mut().unwrap().workspaces.iter_mut().for_each(|space| space.tmux_window_id = Some("@1".into()))
    });
    let pane = app.control("get_layout", json!({})).objects("panes").unwrap()[0].str("id").unwrap().to_string();
    let reply = app.control("new_agent_task", json!({"name": "Fix bug", "prompt": "fix it", "pane_id": pane}));
    assert!(ok(&reply), "{reply:?}");
    let task_workspace = reply.str("workspace_id").unwrap().to_string();
    assert_eq!(shown().map(|id| id.to_string()).as_deref(), Some(task_workspace.as_str()));
    app.handler.tick();
    assert_eq!(shown().map(|id| id.to_string()).as_deref(), Some(task_workspace.as_str()), "not before the delay");
    std::thread::sleep(boo_app::agents::RETURN_TO_CALLER_DELAY + Duration::from_millis(50));
    assert!(app.handler.tick());
    assert_eq!(shown(), Some(caller_workspace));

    // The task workspace sits on a linked worktree: its layout says agent_task.
    let layout = app.control("get_layout", json!({"scope": "app"}));
    let workspaces = layout.objects("windows").unwrap()[0].objects("workspaces").unwrap();
    let flags: Vec<(bool, bool)> = workspaces
        .iter()
        .map(|space| (space.str("id") == Some(task_workspace.as_str()), space.bool("agent_task") == Some(true)))
        .collect();
    assert!(flags.iter().all(|(task, flagged)| task == flagged), "{flags:?}");
}

/// With a known grid `get_view` sends a hash per pane and leaves out a
/// screen the caller already has (`known`) or streams (`streamed`).
#[test]
fn get_view_skips_known_and_streamed_screens() {
    let options = LoadOptions { save: false, session_file: Some(fixture_path()) };
    let app = App::start_with(TempDir::new(), options, HeadlessFrontend::new().with_grid(80, 24));
    let tab = app.control("new_tab", json!({"command": "make test"}));
    let tab_id = tab.str("tab_id").unwrap().to_string();

    let view = app.handler.control("get_view", &msg(json!({})));
    let panes = view.get("panes").and_then(Value::as_object).expect("panes");
    let (key, pane) = panes.iter().find(|(_, pane)| pane["text"] == "make test\n").expect("the new tab's pane");
    assert_eq!((pane["cols"].as_u64(), pane["rows"].as_u64()), (Some(80), Some(24)));
    let hash = pane["hash"].as_str().expect("hash").to_string();

    let again = app.handler.control("get_view", &msg(json!({"known": {key.as_str(): hash}})));
    let pane = &again.get("panes").unwrap()[key.as_str()];
    assert_eq!(pane["hash"], hash.as_str());
    assert!(pane.get("text").is_none());

    let streamed = app.handler.control("get_view", &msg(json!({"streamed": [key]})));
    let pane = &streamed.get("panes").unwrap()[key.as_str()];
    assert_eq!(pane["live"], true);
    assert!(pane.get("hash").is_none());

    let screen = app.control("get_screen", json!({"tab_id": tab_id}));
    assert_eq!(screen.str("text"), Some("make test\n"));
}

fn msg(value: Value) -> Message {
    let Value::Object(message) = value else { panic!("not an object") };
    message
}

/// Like Swift's layout reply, tabs an agent runs in carry its `agent` state,
/// here also its `handle`; `attention` counts the agents that wait.
#[test]
fn layout_tabs_carry_their_agent() {
    let app = App::fixture();
    app.control("agent_event", json!({"event": "permission", "message": "Bash?", "pane_id": FIXTURE_PANE_A}));
    let tab = active_tab(&app, FIXTURE_PANE_A);

    let layout = app.control("get_layout", json!({"scope": "app"}));
    assert_eq!(layout.get("attention"), Some(&json!(1)));
    let tabs: Vec<Value> = layout.objects("windows").unwrap()[0].objects("workspaces").unwrap()[0]
        .objects("panes")
        .unwrap()
        .iter()
        .flat_map(|pane| pane.objects("tabs").unwrap())
        .map(|tab| Value::Object(tab.clone()))
        .collect();
    let entry = tabs.iter().find(|entry| entry["id"] == tab.as_str()).expect("the agent's tab");
    assert!(entry["handle"].as_str().is_some_and(|handle| handle.starts_with('t')), "{entry}");
    let agent = &entry["agent"];
    assert_eq!(
        (&agent["agent"], &agent["state"], &agent["owned"]),
        (&json!("claude"), &json!("needs-input"), &json!(false))
    );
    assert!(agent["updated_at"].as_f64().is_some_and(|at| at > 0.0));
    assert!(agent.get("message").is_some() && agent.get("tool").is_some());
    assert!(tabs.iter().filter(|entry| entry["id"] != tab.as_str()).all(|entry| entry.get("agent").is_none()));

    let pane_layout = app.control("get_layout", json!({"pane_id": FIXTURE_PANE_A}));
    let panes = pane_layout.objects("panes").unwrap();
    let pane = panes.iter().find(|pane| pane.str("id") == Some(FIXTURE_PANE_A)).unwrap();
    let entry = pane.objects("tabs").unwrap().into_iter().find(|entry| entry.str("id") == Some(tab.as_str())).unwrap();
    assert_eq!(entry.get("handle"), Some(&entry_handle(&tabs, &tab)));
}

fn entry_handle(tabs: &[Value], tab: &str) -> Value {
    tabs.iter().find(|entry| entry["id"] == tab).unwrap()["handle"].clone()
}

#[test]
fn saved_layouts_shape_new_workspaces() {
    let app = App::fixture();
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    assert_eq!(app.control("new_workspace", json!({"path": folder})).bool("layout"), Some(false));
    assert_eq!(app.control("open_panel", json!({"panel": "git", "title": "Git"})).bool("created"), Some(true));
    let saved = app.control("save_layout", json!({"scope": "global"}));
    assert!(saved.str("path").is_some_and(|path| path.ends_with("layouts/default.json")), "{saved:?}");
    assert!(!ok(&app.control("save_layout", json!({"scope": "everywhere"}))));

    assert_eq!(app.control("new_workspace", json!({"path": folder})).bool("layout"), Some(true));
    let panels: Vec<String> = app
        .control("get_layout", json!({}))
        .objects("panes")
        .unwrap()
        .into_iter()
        .flat_map(|pane| pane.objects("tabs").unwrap_or_default())
        .filter_map(|tab| tab.str("panel").map(str::to_string))
        .collect();
    assert_eq!(panels, ["git"], "the island comes back in the new workspace");
    let skipped = app.control("new_workspace", json!({"path": folder, "layout": false}));
    assert_eq!(skipped.bool("layout"), Some(false));

    assert_eq!(app.control("forget_layout", json!({"scope": "global"})).bool("forgot"), Some(true));
    assert_eq!(app.control("forget_layout", json!({"scope": "global"})).bool("forgot"), Some(false));
    assert_eq!(app.control("new_workspace", json!({"path": folder})).bool("layout"), Some(false));
}
