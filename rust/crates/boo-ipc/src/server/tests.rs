use super::*;
use crate::command::{StatusBarPosition, TmuxMode};
use crate::transport::{connect, Stream};
use crate::{msg, request, DecodeError, MessageExt};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::AtomicUsize;

static NEXT_SOCKET: AtomicUsize = AtomicUsize::new(0);

/// A short, unique socket path: sun_path holds only ~104 bytes.
fn socket_path() -> PathBuf {
    let n = NEXT_SOCKET.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("boo-srv-{}-{n}.sock", std::process::id()))
}

#[derive(Default)]
struct Mock {
    closed: Mutex<Vec<ClientId>>,
}

impl Handler for Mock {
    fn handle(&self, client: ClientId, command: Command, reply: Responder) {
        assert_eq!(reply.client(), client);
        match command {
            Command::GetTheme => {
                let mut answer = ok_reply();
                answer.insert("theme".into(), serde_json::json!({"name": "Mock", "is_dark": true}));
                reply.send(answer);
            }
            Command::SetStatus { pid, name, .. } => {
                reply.send(msg! {"ok" => true, "pid" => pid, "name" => name, "client" => client});
            }
            // Answered from another thread after the handler returned.
            Command::Control { cmd, .. } if cmd == "wait_for_events" => {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(50));
                    reply.send(msg! {"ok" => true, "late" => true});
                });
            }
            Command::Control { cmd, message } => {
                reply.send(msg! {"ok" => true, "cmd" => cmd, "args" => message});
            }
            Command::Debug { cmd, .. } => {
                reply.send(msg! {"ok" => true, "debug" => cmd});
            }
            other => {
                reply.send(msg! {"ok" => true, "name" => other.name()});
            }
        }
    }

    fn client_closed(&self, client: ClientId) {
        lock(&self.closed).push(client);
    }
}

fn start_with(config: Config) -> (Server, Arc<Mock>) {
    let mock = Arc::new(Mock::default());
    let server = Server::start(socket_path(), mock.clone(), config).expect("server starts");
    (server, mock)
}

fn start() -> (Server, Arc<Mock>) {
    start_with(Config::default())
}

/// A raw line-oriented client, for tests that keep one connection open.
struct Client {
    reader: BufReader<Stream>,
    writer: Stream,
}

impl Client {
    fn connect(path: &Path) -> Client {
        let stream = connect(path).expect("connects");
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        Client { writer: stream.try_clone().unwrap(), reader: BufReader::new(stream) }
    }

    fn send_raw(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).unwrap();
    }

    fn send(&mut self, message: serde_json::Value) {
        self.send_raw(format!("{message}\n").as_bytes());
    }

    fn line(&mut self) -> Message {
        let mut line = String::new();
        self.reader.read_line(&mut line).expect("reads a line");
        assert!(line.ends_with('\n'), "line is newline-terminated: {line:?}");
        serde_json::from_str(&line).expect("line is a JSON object")
    }

    fn call(&mut self, message: serde_json::Value) -> Message {
        self.send(message);
        self.line()
    }

    /// True when the server closed the connection.
    fn is_closed(&mut self) -> bool {
        let mut byte = [0u8; 1];
        matches!(self.reader.read(&mut byte), Ok(0) | Err(_))
    }
}

fn wait_until(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

const TIMEOUT: Duration = Duration::from_secs(5);

// MARK: - End to end with the boo-ipc client

#[test]
fn client_round_trips_commands_through_the_handler() {
    let (server, _) = start();
    let reply = request(&msg! {"cmd" => "get_theme"}, server.path(), TIMEOUT).unwrap();
    assert_eq!(reply.bool("ok"), Some(true));
    assert_eq!(reply.object("theme").and_then(|t| t.str("name")), Some("Mock"));

    let reply = request(&msg! {"cmd" => "set_status", "pid" => 42, "name" => "claude"}, server.path(), TIMEOUT);
    let reply = reply.unwrap();
    assert_eq!((reply.int("pid"), reply.str("name")), (Some(42), Some("claude")));

    let reply = request(&msg! {"cmd" => "split_pane", "direction" => "right"}, server.path(), TIMEOUT).unwrap();
    assert_eq!(reply.str("cmd"), Some("split_pane"));
    assert_eq!(reply.object("args").and_then(|a| a.str("direction")), Some("right"));

    let reply = request(&msg! {"cmd" => "browser_open"}, server.path(), TIMEOUT).unwrap();
    assert_eq!(reply.str("cmd"), Some("browser_open"));
}

#[test]
fn refusals_carry_swift_error_strings() {
    let (server, _) = start();
    let ask = |message: Message| request(&message, server.path(), TIMEOUT).unwrap();
    let reply = ask(msg! {"cmd" => "nope"});
    assert_eq!((reply.bool("ok"), reply.str("error")), (Some(false), Some("unknown command: nope")));
    let reply = ask(msg! {"cmd" => "set_status", "pid" => 1});
    assert_eq!(reply.str("error"), Some("missing pid or name"));
    let reply = ask(msg! {"cmd" => "statusbar.nope"});
    assert_eq!(reply.str("error"), Some("unknown statusbar command: statusbar.nope"));
}

#[test]
fn deferred_reply_reaches_its_client() {
    let (server, _) = start();
    let reply = request(&msg! {"cmd" => "wait_for_events"}, server.path(), TIMEOUT).unwrap();
    assert_eq!(reply.bool("late"), Some(true));
}

#[test]
fn several_requests_share_one_connection_in_order() {
    let (server, _) = start();
    let mut client = Client::connect(server.path());
    client.send_raw(b"{\"cmd\":\"get_theme\"}\n{\"cmd\":\"list_themes\"}\n{\"cmd\":\"get_sett");
    assert!(client.line().object("theme").is_some());
    assert_eq!(client.line().str("name"), Some("list_themes"));
    client.send_raw(b"ings\"}\n");
    assert_eq!(client.line().str("name"), Some("get_settings"));
}

// MARK: - Subscriptions

#[test]
fn subscribers_receive_only_their_events() {
    let (server, mock) = start();
    let mut client = Client::connect(server.path());
    let reply = client.call(serde_json::json!({"cmd": "subscribe", "events": ["cwd_changed", "bogus"]}));
    assert_eq!(reply.bool("ok"), Some(true));
    assert_eq!(reply.get("subscribed"), Some(&serde_json::json!(["cwd_changed"])));

    server.emit("title_changed", msg! {"title" => "x"});
    server.events().emit("cwd_changed", msg! {"path" => "/tmp", "pane_id" => "P"});
    let event = client.line();
    assert_eq!(event.str("event"), Some("cwd_changed"));
    assert_eq!(event.object("data").and_then(|d| d.str("path")), Some("/tmp"));

    // Subscriptions accumulate and are reported sorted.
    let reply = client.call(serde_json::json!({"cmd": "subscribe", "events": ["title_changed"]}));
    assert_eq!(reply.get("subscribed"), Some(&serde_json::json!(["cwd_changed", "title_changed"])));
    let id = client.call(serde_json::json!({"cmd": "set_status", "pid": 7, "name": "x"})).int("client").unwrap();
    assert_eq!(server.subscriptions(id as ClientId), vec!["cwd_changed", "title_changed"]);

    let reply = client.call(serde_json::json!({"cmd": "unsubscribe", "events": ["*"]}));
    assert_eq!(reply.bool("ok"), Some(true));
    assert!(server.subscriptions(id as ClientId).is_empty());
    server.emit("cwd_changed", msg! {"path" => "/"});
    std::thread::sleep(Duration::from_millis(100));
    // The next line is the reply, not a stray event.
    assert!(client.call(serde_json::json!({"cmd": "get_theme"})).object("theme").is_some());

    drop(client);
    wait_until("client teardown", || lock(&mock.closed).contains(&(id as ClientId)));
    assert_eq!(server.client_count(), 0);
}

#[test]
fn subscribe_star_expands_and_bad_requests_are_refused() {
    let (server, _) = start();
    let mut client = Client::connect(server.path());
    let reply = client.call(serde_json::json!({"cmd": "subscribe", "events": ["*"]}));
    let mut all: Vec<&str> = AVAILABLE_EVENTS.to_vec();
    all.sort();
    assert_eq!(reply.get("subscribed"), Some(&serde_json::json!(all)));

    let error = |reply: Message| reply.str("error").map(str::to_string);
    let missing = Some("missing events array".to_string());
    assert_eq!(error(client.call(serde_json::json!({"cmd": "subscribe", "events": []}))), missing);
    assert_eq!(error(client.call(serde_json::json!({"cmd": "subscribe", "events": [1]}))), missing);
    assert_eq!(error(client.call(serde_json::json!({"cmd": "unsubscribe"}))), missing);
    let reply = client.call(serde_json::json!({"cmd": "subscribe", "events": ["bogus"]}));
    assert_eq!(error(reply), Some("no valid events".to_string()));

    // Partial unsubscribe keeps the rest.
    client.call(serde_json::json!({"cmd": "unsubscribe", "events": ["cwd_changed"]}));
    server.emit("cwd_changed", msg! {});
    server.emit("focus_changed", msg! {"pane_id" => "P"});
    assert_eq!(client.line().str("event"), Some("focus_changed"));
}

#[test]
fn failed_event_write_drops_the_subscriber() {
    let config = Config { write_timeout: Duration::from_millis(200), ..Config::default() };
    let (server, mock) = start_with(config);
    let mut client = Client::connect(server.path());
    client.call(serde_json::json!({"cmd": "subscribe", "events": ["title_changed"]}));
    // Never read again: events fill the socket buffer until a write times out.
    let big = "x".repeat(64 * 1024);
    for _ in 0..64 {
        server.emit("title_changed", msg! {"title" => big.clone()});
    }
    wait_until("slow subscriber dropped", || !lock(&mock.closed).is_empty());
}

// MARK: - Malformed input

#[test]
fn malformed_lines_get_invalid_json_and_keep_the_connection() {
    let (server, _) = start();
    let mut client = Client::connect(server.path());
    for bad in ["not json", "[1,2]", "{\"cmd\":5}", "{}", "", "{\"cmd\":\"get_theme\""] {
        client.send_raw(format!("{bad}\n").as_bytes());
        let reply = client.line();
        assert_eq!(reply.bool("ok"), Some(false), "{bad:?}");
        assert_eq!(reply.str("error"), Some("invalid json"), "{bad:?}");
    }
    client.send_raw(b"{\"cmd\":\"get_theme\"}\r\n");
    assert!(client.line().object("theme").is_some());
}

#[test]
fn oversized_line_drops_the_client() {
    let (server, mock) = start_with(Config { max_buffer_bytes: 1024, ..Config::default() });
    let mut client = Client::connect(server.path());
    client.send_raw(&[b'a'; 2048]);
    assert!(client.is_closed());
    wait_until("teardown", || lock(&mock.closed).len() == 1);
}

#[test]
fn debug_commands_follow_the_config() {
    let (server, _) = start_with(Config { debug_commands: false, ..Config::default() });
    let reply = request(&msg! {"cmd" => "debug_dump"}, server.path(), TIMEOUT).unwrap();
    assert_eq!(reply.str("error"), Some("unknown command: debug_dump"));
    let (server, _) = start_with(Config { debug_commands: true, ..Config::default() });
    let reply = request(&msg! {"cmd" => "debug_dump"}, server.path(), TIMEOUT).unwrap();
    assert_eq!(reply.str("debug"), Some("debug_dump"));
}

// MARK: - Limits and lifecycle

#[test]
fn connections_past_the_limit_are_closed() {
    let (server, _) = start_with(Config { max_clients: 1, ..Config::default() });
    let _first = Client::connect(server.path());
    wait_until("first client admitted", || server.client_count() == 1);
    let mut second = Client::connect(server.path());
    assert!(second.is_closed());
}

#[test]
fn drop_client_closes_the_connection() {
    let (server, _) = start();
    let mut client = Client::connect(server.path());
    let id = client.call(serde_json::json!({"cmd": "set_status", "pid": 7, "name": "x"})).int("client").unwrap();
    assert!(server.drop_client(id as ClientId));
    assert!(client.is_closed());
    wait_until("teardown", || server.client_count() == 0);
    assert!(!server.drop_client(id as ClientId));
}

#[test]
#[cfg(unix)]
fn socket_file_is_private_replaces_stale_files_and_is_removed_on_stop() {
    use std::os::unix::fs::PermissionsExt;

    let path = socket_path();
    std::fs::write(&path, b"stale").unwrap();
    let mut server = Server::start(&path, Arc::new(Mock::default()), Config::default()).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let mut client = Client::connect(&path);
    server.stop();
    assert!(!path.exists());
    assert!(client.is_closed());
    server.stop();
}

#[test]
#[cfg(unix)]
fn stop_leaves_a_socket_another_server_bound() {
    let path = socket_path();
    let mut first = Server::start(&path, Arc::new(Mock::default()), Config::default()).unwrap();
    let second = Server::start(&path, Arc::new(Mock::default()), Config::default()).unwrap();
    first.stop();
    assert!(path.exists());
    let reply = request(&msg! {"cmd" => "get_theme"}, &path, TIMEOUT).unwrap();
    assert_eq!(reply.bool("ok"), Some(true));
    drop(second);
    assert!(!path.exists());
}

#[test]
#[cfg(unix)]
fn too_long_path_is_refused() {
    let path = PathBuf::from(format!("/tmp/{}.sock", "x".repeat(120)));
    let error = Server::start(&path, Arc::new(Mock::default()), Config::default()).err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

/// A pipe name has one owner: a second server must not squat on it.
#[cfg(windows)]
#[test]
fn second_server_on_the_same_pipe_is_refused() {
    let path = socket_path();
    let mut first = Server::start(&path, Arc::new(Mock::default()), Config::default()).unwrap();
    let error = Server::start(&path, Arc::new(Mock::default()), Config::default()).err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
    let reply = request(&msg! {"cmd" => "get_theme"}, &path, TIMEOUT).unwrap();
    assert_eq!(reply.bool("ok"), Some(true));
    first.stop();
    assert!(request(&msg! {"cmd" => "get_theme"}, &path, TIMEOUT).is_err());
}

/// Stopping ends every pipe instance, so nothing answers afterwards.
#[test]
fn nothing_answers_after_stop() {
    let (mut server, _) = start();
    let path = server.path().to_path_buf();
    assert!(request(&msg! {"cmd" => "get_theme"}, &path, TIMEOUT).is_ok());
    server.stop();
    let error = request(&msg! {"cmd" => "get_theme"}, &path, TIMEOUT).unwrap_err();
    assert!(error.0.starts_with("Boo is not running"), "{error}");
}

// MARK: - Command decoding

fn decode(value: serde_json::Value) -> Result<Command, DecodeError> {
    Command::decode(value.as_object().unwrap())
}

fn error_of(value: serde_json::Value) -> String {
    decode(value).unwrap_err().0
}

#[test]
fn set_status_decodes_like_swift() {
    use serde_json::json;
    let command = decode(json!({"cmd": "set_status", "pid": 12.0, "name": "n", "metadata": {"a": "b"}})).unwrap();
    let metadata = BTreeMap::from([("a".to_string(), "b".to_string())]);
    assert_eq!(command, Command::SetStatus { pid: 12, name: "n".into(), category: "unknown".into(), metadata });
    // A non-string metadata value drops the whole map, as `as? [String: String]` does.
    let command = decode(json!({"cmd": "set_status", "pid": 1, "name": "n", "metadata": {"a": 1}})).unwrap();
    assert!(matches!(command, Command::SetStatus { metadata, .. } if metadata.is_empty()));
    assert_eq!(error_of(json!({"cmd": "set_status", "pid": 1, "name": ""})), "missing pid or name");
    assert_eq!(error_of(json!({"cmd": "set_status", "pid": "1", "name": "n"})), "missing pid or name");
    assert_eq!(error_of(json!({"cmd": "set_status", "pid": 1.5, "name": "n"})), "missing pid or name");
    assert_eq!(error_of(json!({"cmd": "set_status", "pid": 0, "name": "n"})), "invalid pid");
    assert_eq!(error_of(json!({"cmd": "set_status", "pid": 1_i64 << 40, "name": "n"})), "invalid pid");
}

#[test]
fn other_commands_decode_like_swift() {
    use serde_json::json;
    assert_eq!(decode(json!({"cmd": "clear_status", "pid": -3})).unwrap(), Command::ClearStatus { pid: -3 });
    assert_eq!(error_of(json!({"cmd": "clear_status"})), "missing pid");
    assert_eq!(error_of(json!({"cmd": "clear_status", "pid": 1_i64 << 40})), "invalid pid");
    assert_eq!(decode(json!({"cmd": "tmux_mode"})).unwrap(), Command::TmuxMode { mode: None });
    assert_eq!(decode(json!({"cmd": "tmux_mode", "mode": 3})).unwrap(), Command::TmuxMode { mode: None });
    assert_eq!(
        decode(json!({"cmd": "tmux_mode", "mode": "never"})).unwrap(),
        Command::TmuxMode { mode: Some(TmuxMode::Never) }
    );
    assert_eq!(error_of(json!({"cmd": "tmux_mode", "mode": "x"})), "mode is always, ask or never");
    assert_eq!(
        decode(json!({"cmd": "statusbar.set", "id": "s", "text": "t"})).unwrap(),
        Command::StatusBarSet {
            id: "s".into(),
            text: "t".into(),
            icon: None,
            tint: None,
            position: StatusBarPosition::Right,
            priority: 50
        }
    );
    assert_eq!(error_of(json!({"cmd": "statusbar.set", "id": "", "text": "t"})), "missing id or text");
    assert_eq!(error_of(json!({"cmd": "statusbar.clear"})), "missing id");
    assert_eq!(decode(json!({"cmd": "statusbar.list"})).unwrap(), Command::StatusBarList);
    assert_eq!(decode(json!({"cmd": "get_workspaces"})).unwrap().name(), "get_workspaces");
    assert_eq!(error_of(json!({"cmd": "Get_theme"})), "unknown command: Get_theme");
    assert_eq!(Command::decode_line(b"{\"cmd\":\"list_status\"}").unwrap(), Command::ListStatus);
    assert_eq!(Command::decode_line(b"nope").unwrap_err().0, "invalid json");
}

#[test]
fn commands_round_trip_through_their_messages() {
    let commands = [
        Command::SetStatus {
            pid: 9,
            name: "n".into(),
            category: "ai".into(),
            metadata: BTreeMap::from([("k".to_string(), "v".to_string())]),
        },
        Command::ClearStatus { pid: 9 },
        Command::ListStatus,
        Command::GetContext,
        Command::GetTheme,
        Command::GetSettings,
        Command::ListThemes,
        Command::TmuxMode { mode: Some(TmuxMode::Ask) },
        Command::TmuxMode { mode: None },
        Command::Subscribe { events: vec!["*".into()] },
        Command::Unsubscribe { events: vec![] },
        Command::StatusBarSet {
            id: "i".into(),
            text: "t".into(),
            icon: Some("bolt".into()),
            tint: Some("red".into()),
            position: StatusBarPosition::Left,
            priority: 7,
        },
        Command::StatusBarClear { id: "i".into() },
        Command::StatusBarList,
        Command::Control { cmd: "send_text".into(), message: msg! {"cmd" => "send_text", "text" => "hi"} },
        Command::Debug { cmd: "debug_x".into(), message: msg! {"cmd" => "debug_x"} },
    ];
    for command in commands {
        assert_eq!(Command::decode(&command.to_message()).as_ref(), Ok(&command), "{}", command.name());
    }
}
