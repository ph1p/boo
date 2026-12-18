//! Port of BooMCPServerTests and BooMCPDispatcherTests.

use super::*;
use boo_ipc::{msg, Cancel};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const OWN: &str = "11111111-1111-1111-1111-111111111111";
const OTHER: &str = "22222222-2222-2222-2222-222222222222";

type Reply = Box<dyn FnMut(&Message) -> Result<Message, Failure>>;

/// A server whose socket replies come from `reply`; every sent command is recorded.
struct Harness {
    server: Server,
    reply: Reply,
    sent: Vec<Message>,
}

impl Harness {
    fn new(reply: impl FnMut(&Message) -> Result<Message, Failure> + 'static) -> Self {
        Harness { server: Server::new(Some(OWN.into()), "/work/repo"), reply: Box::new(reply), sent: Vec::new() }
    }

    fn ok() -> Self {
        Self::new(|_| Ok(msg! {"ok" => true}))
    }

    fn handle(&mut self, message: Value) -> Option<Message> {
        let Value::Object(message) = message else { panic!("not an object") };
        let (sent, reply) = (&mut self.sent, &mut self.reply);
        let mut send = |message: &Message| {
            sent.push(message.clone());
            reply(message)
        };
        self.server.handle(&message, &mut send)
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Message {
        let response = self.handle(json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": tool, "arguments": arguments}
        }));
        response.and_then(|r| r.object("result").cloned()).unwrap_or_default()
    }

    fn last(&self) -> Message {
        self.sent.last().cloned().unwrap_or_default()
    }
}

fn text(result: &Message) -> String {
    result
        .objects("content")
        .and_then(|content| content.first().and_then(|item| item.str("text")).map(str::to_string))
        .unwrap_or_default()
}

fn is_error(result: &Message) -> bool {
    result.bool("isError") == Some(true)
}

fn names(list: &Message) -> Vec<String> {
    list.object("result")
        .and_then(|result| result.objects("tools"))
        .unwrap_or_default()
        .iter()
        .filter_map(|tool| tool.str("name").map(str::to_string))
        .collect()
}

#[test]
fn initialize_and_tool_list() {
    let mut h = Harness::ok();
    let initialize = h
        .handle(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}))
        .unwrap();
    assert_eq!(initialize.int("id"), Some(1));
    let result = initialize.object("result").unwrap();
    assert_eq!(result.str("protocolVersion"), Some("2025-03-26"), "echoes the client's version");
    assert_eq!(result.object("serverInfo").unwrap().str("name"), Some("boo"));
    assert!(result.object("capabilities").unwrap().get("tools").is_some());

    let list = h.handle(json!({"jsonrpc": "2.0", "id": "a", "method": "tools/list"})).unwrap();
    assert_eq!(
        names(&list),
        [
            "get_layout",
            "split_pane",
            "open_panel",
            "read_pane",
            "send_text",
            "close_pane",
            "close_agent",
            "list_agents",
            "new_agent_task",
            "send_message",
            "card",
            "read_messages",
            "run_recipe",
            "open_review",
            "wait_for_events",
            "agent_respond",
            "focus_pane"
        ],
        "browser tools are opt-in"
    );
    assert!(!result.str("instructions").unwrap_or("").contains("browser_open"));
    for tool in list.object("result").unwrap().objects("tools").unwrap() {
        assert_eq!(tool.object("inputSchema").unwrap().str("type"), Some("object"));
    }
    assert!(h.sent.is_empty(), "no socket traffic for protocol messages");
}

#[test]
fn browser_tools_are_opt_in() {
    let mut off = Harness::ok();
    off.server.cwd = "/work".into();
    let refused = off.call("browser_open", json!({"url": "http://localhost:3000"}));
    assert!(is_error(&refused));
    assert_eq!(text(&refused), BROWSER_OFF);
    assert!(off.sent.is_empty());

    let mut on = Harness::new(|_| Ok(msg! {"ok" => true, "tab_id" => "t"}));
    on.server.browser = true;
    let list = on.handle(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
    let browser: Vec<String> = names(&list).into_iter().skip_while(|name| !name.starts_with("browser_")).collect();
    assert_eq!(
        browser,
        [
            "browser_open",
            "browser_viewport",
            "browser_navigate",
            "browser_read",
            "browser_screenshot",
            "browser_console",
            "browser_click",
            "browser_type",
            "browser_eval",
            "browser_list",
            "browser_close"
        ]
    );
    let initialize = on.handle(json!({"jsonrpc": "2.0", "id": 2, "method": "initialize"})).unwrap();
    assert!(initialize.object("result").unwrap().str("instructions").unwrap().contains("browser_open"));

    on.call("browser_viewport", json!({"tab_id": "t", "viewport": "mobile", "width": 400}));
    let last = on.last();
    assert_eq!(last.str("cmd"), Some("browser_viewport"));
    assert_eq!(last.str("via"), Some("mcp"));
    assert_eq!(last.str("viewport"), Some("mobile"));
    assert_eq!(last.int("width"), Some(400));
}

#[test]
fn sends_token_with_every_command() {
    let mut h = Harness::ok();
    h.server.token = Some("secret".into());
    h.call("send_text", json!({"pane_id": OTHER, "text": "q"}));
    h.call("get_layout", json!({}));
    let tokens: Vec<Option<&str>> = h.sent.iter().map(|m| m.str("token")).collect();
    assert_eq!(tokens, [Some("secret"), Some("secret")]);
    let mut tokenless = Harness::ok();
    tokenless.call("get_layout", json!({}));
    assert!(tokenless.sent[0].get("token").is_none());
}

#[test]
fn notifications_and_errors() {
    let mut h = Harness::ok();
    assert!(h.handle(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());
    assert!(h.handle(json!({"jsonrpc": "2.0", "id": 3, "result": {}})).is_none(), "client responses get no reply");
    let ping = h.handle(json!({"jsonrpc": "2.0", "id": 2, "method": "ping"})).unwrap();
    assert_eq!(ping.get("result"), Some(&json!({})));

    let unknown = h.handle(json!({"jsonrpc": "2.0", "id": 4, "method": "resources/list"})).unwrap();
    assert_eq!(unknown.object("error").unwrap().int("code"), Some(-32601));
    let bad =
        h.handle(json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "rm_rf"}})).unwrap();
    assert_eq!(bad.object("error").unwrap().int("code"), Some(-32602));
}

#[test]
fn split_pane_defaults_to_own_pane_unfocused_in_agent_cwd() {
    let mut h = Harness::new(|_| Ok(msg! {"ok" => true, "pane_id" => "33333333-3333-3333-3333-333333333333"}));
    let result = h.call("split_pane", json!({"command": "pnpm dev"}));
    assert!(result.get("isError").is_none());
    assert!(text(&result).contains("33333333-3333-3333-3333-333333333333"));
    let message = &h.sent[0];
    assert_eq!(message.str("cmd"), Some("split_pane"));
    assert_eq!(message.str("pane_id"), Some(OWN));
    assert_eq!(message.str("direction"), Some("right"));
    assert_eq!(message.bool("focus"), Some(false));
    assert_eq!(message.str("cwd"), Some("/work/repo"));
    assert_eq!(message.str("command"), Some("pnpm dev"));
}

#[test]
fn read_and_send_target_other_panes() {
    let mut h = Harness::new(|message| {
        Ok(if message.str("cmd") == Some("get_screen") {
            msg! {"ok" => true, "text" => "ready on :3000"}
        } else {
            msg! {"ok" => true}
        })
    });
    assert_eq!(text(&h.call("read_pane", json!({"pane_id": OTHER, "lines": 20}))), "ready on :3000");
    assert_eq!(h.last().int("lines"), Some(20));
    assert_eq!(h.last().str("pane_id"), Some(OTHER));

    assert_eq!(text(&h.call("send_text", json!({"pane_id": OTHER, "text": "q"}))), "sent");
    assert_eq!(h.last().bool("submit"), Some(true));
    assert!(is_error(&h.call("read_pane", json!({}))), "pane_id is required");

    assert_eq!(text(&h.call("read_pane", json!({"tab_id": "t1"}))), "ready on :3000");
    assert_eq!(h.last().str("tab_id"), Some("t1"));
    assert!(h.last().get("pane_id").is_none(), "a tab is found in any window");
}

#[test]
fn app_scope_and_task_spawn_arguments() {
    let mut h = Harness::new(|_| Ok(msg! {"ok" => true, "tab_id" => "t1", "workspace_id" => "w", "path" => "/other"}));
    h.call("get_layout", json!({"scope": "app"}));
    assert_eq!(h.last().str("scope"), Some("app"));

    let spawned =
        text(&h.call("new_agent_task", json!({"prompt": "p", "cwd": "/other", "model": "opus", "agent": "codex"})));
    let message = h.last();
    assert_eq!(message.str("cwd"), Some("/other"));
    assert_eq!(message.str("model"), Some("opus"));
    assert_eq!(message.str("agent"), Some("codex"));
    assert!(spawned.contains("\"tab_id\" : \"t1\""), "{spawned}");
    assert!(spawned.contains("\"path\" : \"/other\""));
}

#[test]
fn orchestrator_tools_forward_by_tab() {
    let mut h = Harness::ok();
    h.call("wait_for_events", json!({"since": 4, "timeout": 30}));
    assert_eq!(h.last().str("cmd"), Some("wait_for_events"));
    assert_eq!(h.last().int("since"), Some(4));

    h.call("agent_respond", json!({"tab_id": "t", "response": "approve", "updated_at": 12.5}));
    assert_eq!(h.last().str("response"), Some("approve"));
    assert_eq!(h.last().get("updated_at").and_then(Value::as_f64), Some(12.5));
    let sent = h.sent.len();
    assert!(is_error(&h.call("agent_respond", json!({"tab_id": "t", "text": "also add tests"}))));
    assert!(is_error(&h.call("agent_respond", json!({"tab_id": "t"}))));
    assert_eq!(h.sent.len(), sent, "nothing reaches Boo without a response");

    h.call("focus_pane", json!({"tab_id": "t"}));
    assert_eq!(h.last().str("cmd"), Some("agent_jump"));

    let count = h.sent.len();
    for tool in ["focus_pane", "close_agent"] {
        assert!(is_error(&h.call(tool, json!({}))), "{tool} needs tab_id");
    }
    assert_eq!(h.sent.len(), count);
}

#[test]
fn pending_approval_is_explained() {
    let mut h = Harness::new(|_| Ok(msg! {"ok" => true, "status" => "pending", "approval_id" => "A1"}));
    let result = text(&h.call("close_pane", json!({"pane_id": OTHER})));
    assert!(result.contains("approval_id A1"));
    assert!(result.contains("approval_resolved"));
    assert!(text(&h.call("send_text", json!({"pane_id": OTHER, "text": "y"}))).contains("A1"));
}

#[test]
fn refuses_to_type_into_or_close_own_pane() {
    let mut h = Harness::ok();
    assert!(is_error(&h.call("send_text", json!({"pane_id": OWN.to_uppercase(), "text": "rm -rf ."}))));
    assert!(is_error(&h.call("close_pane", json!({"pane_id": OWN}))));
    assert!(h.sent.is_empty());
}

#[test]
fn outside_boo_lists_no_tools_and_says_so() {
    let mut h = Harness::ok();
    h.server.own_pane = None;
    h.server.inside_boo = false;
    let initialize = h.handle(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"})).unwrap();
    assert!(initialize.object("result").unwrap().str("instructions").unwrap().contains("not running inside Boo"));
    let list = h.handle(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).unwrap();
    assert!(names(&list).is_empty());
    assert!(is_error(&h.call("browser_open", json!({"url": "http://localhost:3000"}))));
    assert!(h.sent.is_empty(), "nothing reaches the Boo socket");
}

#[test]
fn boo_errors_and_missing_socket_become_tool_errors() {
    let mut refusing = Harness::new(|_| Ok(msg! {"ok" => false, "error" => "pane not found"}));
    let refused = refusing.call("close_pane", json!({"pane_id": OTHER}));
    assert!(is_error(&refused));
    assert_eq!(text(&refused), "pane not found");

    let mut offline = Harness::new(|_| Err(Failure::new("Boo is not running")));
    let result = offline.call("get_layout", json!({}));
    assert!(is_error(&result));
    assert_eq!(text(&result), "Boo is not running");
}

#[test]
fn layout_names_your_pane_and_helper_uses_cwd() {
    let mut h = Harness::new(|_| Ok(msg! {"ok" => true, "path" => "/wt/x", "workspace_id" => "w"}));
    assert!(text(&h.call("get_layout", json!({}))).contains(&format!("\"your_pane\" : \"{OWN}\"")));
    h.call("new_agent_task", json!({"prompt": "fix the flaky test", "name": "flaky"}));
    let task = h.last();
    assert_eq!(task.str("cwd"), Some("/work/repo"));
    assert_eq!(task.str("prompt"), Some("fix the flaky test"));
    assert!(task.get("pane_id").is_none());

    h.call("new_agent_task", json!({"prompt": "add a filter", "crew": "app"}));
    assert_eq!(h.last().str("crew"), Some("app"));
}

#[test]
fn card_sends_its_op_from_this_agent() {
    let mut h = Harness::new(|_| Ok(msg! {"ok" => true, "id" => 3}));
    let reply = text(&h.call("card", json!({"op": "add", "title": "docs", "owner": "writer", "after": [1, 2]})));
    let message = h.last();
    assert_eq!(message.str("cmd"), Some("card"));
    assert_eq!(message.str("op"), Some("add"));
    assert_eq!(message.get("after"), Some(&json!([1, 2])));
    assert_eq!(message.str("pane_id"), Some(OWN), "the board is this agent's");
    assert!(reply.contains("\"id\" : 3"), "{reply}");
    h.call("card", json!({}));
    assert_eq!(h.last().str("op"), Some("list"));
}

#[test]
fn card_passes_on_every_schema_property() {
    let tool = tools::tools(false).into_iter().find(|tool| tool["name"] == "card").expect("card tool");
    let mut schema: Vec<&str> = tool["inputSchema"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .filter(|key| *key != "op")
        .collect();
    let mut keys = tools::CARD_KEYS.to_vec();
    schema.sort_unstable();
    keys.sort_unstable();
    assert_eq!(schema, keys);
}

#[test]
fn send_message_reports_queued_or_delivered() {
    let status = Arc::new(Mutex::new("queued"));
    let shared = status.clone();
    let mut h =
        Harness::new(move |_| Ok(msg! {"ok" => true, "status" => *shared.lock().unwrap(), "to" => "t3 fix-tests"}));
    let queued = text(&h.call("send_message", json!({"to": "t3", "text": "also run lint"})));
    let message = h.last();
    assert_eq!(message.str("cmd"), Some("agent_send"));
    assert_eq!(message.str("to"), Some("t3"));
    assert_eq!(message.str("text"), Some("also run lint"));
    assert_eq!(message.str("pane_id"), Some(OWN), "the sender is this agent's tab");
    assert!(queued.starts_with("queued for t3 fix-tests"));
    *status.lock().unwrap() = "delivered";
    assert_eq!(text(&h.call("send_message", json!({"to": "parent", "text": "done"}))), "delivered to t3 fix-tests");
    assert!(is_error(&h.call("send_message", json!({"text": "x"}))), "to is required");
}

#[test]
fn helper_agent_ignores_old_worktree_argument() {
    let mut h = Harness::new(|_| Ok(msg! {"ok" => true, "tab_id" => "u", "handle" => "t4"}));
    let output = text(&h.call("new_agent_task", json!({"prompt": "check the docs", "worktree": false})));
    let message = h.last();
    assert!(message.get("worktree").is_none());
    assert_eq!(message.str("cwd"), Some("/work/repo"));
    assert!(output.contains("\"handle\" : \"t4\""));
    assert!(output.contains("<boo from"));
}

#[test]
fn client_timeouts() {
    assert_eq!(client_timeout(&msg! {"cmd" => "get_layout"}), 10);
    assert_eq!(client_timeout(&msg! {"cmd" => "browser_open"}), 30);
    assert_eq!(client_timeout(&msg! {"cmd" => "wait_for_events"}), 315);
    assert_eq!(client_timeout(&msg! {"cmd" => "wait_for_events", "timeout" => 30}), 45);
    assert_eq!(client_timeout(&msg! {"cmd" => "wait_for_events", "timeout" => 9999}), 555);
}

#[test]
fn pretty_matches_foundation() {
    let value = json!({"b": [1, "x/y"], "a": {}, "c": {"z": null, "y": true}});
    assert_eq!(
        tools::pretty(&value),
        "{\n  \"a\" : {},\n  \"b\" : [\n    1,\n    \"x/y\"\n  ],\n  \"c\" : {\n    \"y\" : true,\n    \"z\" : null\n  }\n}"
    );
}

/// Collects written lines as parsed JSON.
#[derive(Clone, Default)]
struct Output(Arc<Mutex<Vec<Message>>>);

impl Output {
    fn writer(&self) -> Arc<dispatcher::Write> {
        let lines = self.0.clone();
        Arc::new(move |data: &[u8]| {
            let object = serde_json::from_slice::<Value>(data).ok().and_then(|v| v.as_object().cloned());
            lines.lock().unwrap().push(object.unwrap_or_default());
        })
    }

    fn ids(&self) -> Vec<String> {
        self.0.lock().unwrap().iter().map(|line| line.get("id").map_or("nil".into(), |id| id.to_string())).collect()
    }

    fn all(&self) -> Vec<Message> {
        self.0.lock().unwrap().clone()
    }
}

fn call_line(id: i64, name: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{name}"}}}}"#)
}

fn reply_to(message: &Message) -> Message {
    msg! {"jsonrpc" => "2.0", "id" => message.get("id").cloned().unwrap_or(Value::Null), "result" => {}}
}

#[test]
fn slow_call_does_not_block_later_messages() {
    let output = Output::default();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let dispatcher = Dispatcher::new(
        Arc::new(move |message: &Message, _: &Cancel| {
            let name = message.object("params").and_then(|params| params.str("name"));
            if name == Some("slow") {
                let _ = released.lock().unwrap().recv();
            }
            Some(reply_to(message))
        }),
        output.writer(),
    );
    dispatcher.receive(&call_line(1, "slow"));
    dispatcher.receive(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#);
    dispatcher.receive(&call_line(3, "fast"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while output.ids().len() < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut ids = output.ids();
    ids.sort();
    assert_eq!(ids, ["2", "3"]);
    release.send(()).unwrap();
    dispatcher.wait_for_calls();
    assert_eq!(output.ids().last().map(String::as_str), Some("1"));
}

#[test]
fn cancelled_call_aborts_and_sends_no_reply() {
    let output = Output::default();
    let (started, has_started) = mpsc::channel::<()>();
    let started = Mutex::new(started);
    let dispatcher = Dispatcher::new(
        Arc::new(move |message: &Message, cancel: &Cancel| {
            let _ = started.lock().unwrap().send(());
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            Some(reply_to(message))
        }),
        output.writer(),
    );
    dispatcher.receive(&call_line(7, "wait_for_events"));
    has_started.recv_timeout(Duration::from_secs(5)).unwrap();
    dispatcher.receive(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}"#);
    dispatcher.wait_for_calls();
    assert!(output.all().is_empty());
}

#[test]
fn parse_error_and_blank_lines() {
    let output = Output::default();
    let dispatcher = Dispatcher::new(Arc::new(|_: &Message, _: &Cancel| None), output.writer());
    dispatcher.receive("   ");
    dispatcher.receive("{not json");
    let all = output.all();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].object("error").unwrap().int("code"), Some(-32700));
    assert_eq!(all[0].get("id"), Some(&Value::Null));
}

#[test]
fn open_panel_opens_beside_own_pane_unfocused() {
    let mut h = Harness::new(|_| {
        Ok(msg! {"ok" => true, "pane_id" => "44444444-4444-4444-4444-444444444444", "created" => true})
    });
    let result = h.call("open_panel", json!({"panel": "Git"}));
    assert!(result.get("isError").is_none());
    assert!(text(&result).contains("44444444-4444-4444-4444-444444444444"));
    let message = &h.sent[0];
    assert_eq!(message.str("cmd"), Some("open_panel"));
    assert_eq!(message.str("panel"), Some("Git"));
    assert_eq!(message.str("pane_id"), Some(OWN));
    assert_eq!(message.str("direction"), Some("right"));
    assert_eq!(message.bool("focus"), Some(false));
}

/// list_agents drops fields an agent never uses and cuts long replies.
#[test]
fn list_agents_is_slim() {
    let long = "x".repeat(1000);
    let mut h = Harness::new(move |_| {
        Ok(json!({"ok": true, "attention": 1, "items": [
            {"handle": "t2", "name": "docs", "state": "done", "agent": "claude", "tab_id": "A",
             "session_id": "s", "started_at": 1.0, "updated_at": 2.0, "fresh": false, "tool": "Bash",
             "attention": false, "children": [], "queued": 0, "message": null, "parent": "t1", "reply": long},
            {"handle": "t3", "state": "needs input", "attention": true, "reply": "short"}
        ]})
        .as_object()
        .unwrap()
        .clone())
    });
    let text = text(&h.call("list_agents", json!({})));
    let out: Value = serde_json::from_str(&text).unwrap();
    let first = out["items"][0].as_object().unwrap();
    let keys: Vec<&str> = first.keys().map(String::as_str).collect();
    for gone in ["session_id", "started_at", "fresh", "tool", "attention", "children", "queued", "message", "ok"] {
        assert!(!keys.contains(&gone), "{gone} in {keys:?}");
    }
    assert_eq!(first["parent"], json!("t1"));
    assert_eq!(first["updated_at"], json!(2.0));
    assert!(first["reply"].as_str().unwrap().len() < 400);
    assert_eq!(out["items"][1]["attention"], json!(true));
    assert_eq!(out["items"][1]["reply"], json!("short"));
    assert_eq!(out["attention"], json!(1));
}
