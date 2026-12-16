//! MCP server over stdio (`boo-mcp`): lets a coding agent running in a Boo
//! terminal open panes beside itself, run commands in them, read other panes
//! and hand work to other agents.
//!
//! Speaks newline-delimited JSON-RPC 2.0 and forwards each tool call to the
//! Boo socket. Pane arguments default to the agent's own pane: `BOO_PANE_ID`
//! is set in every Boo terminal and the agent passes its environment on to
//! this process.

pub mod dispatcher;
pub mod process;
pub mod tools;

use boo_ipc::{Failure, Message, MessageExt};
use serde_json::{json, Value};
use tools::{is_browser_command, pretty};

pub use dispatcher::Dispatcher;
pub use tools::{BROWSER_INSTRUCTIONS, BROWSER_OFF, INSTRUCTIONS, OUTSIDE_INSTRUCTIONS};

pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// Sends one socket command and returns Boo's reply.
pub type Send<'a> = dyn FnMut(&Message) -> Result<Message, Failure> + 'a;

/// Seconds Boo's browser waits for a page to load (`AgentBrowser.loadTimeout`).
const BROWSER_LOAD_TIMEOUT: u64 = 10;
/// `wait_for_events` defaults (`OrchestratorEvents`).
const EVENTS_DEFAULT_TIMEOUT: f64 = 300.0;
const EVENTS_MAX_TIMEOUT: f64 = 540.0;

/// Seconds to wait for Boo's reply: `wait_for_events` is held by Boo for up
/// to its own `timeout`, everything else answers at once.
pub fn client_timeout(message: &Message) -> u64 {
    let cmd = message.str("cmd").unwrap_or("");
    // A browser command can wait for a page twice (load, then settle).
    if is_browser_command(cmd) {
        return BROWSER_LOAD_TIMEOUT * 2 + 10;
    }
    if cmd != "wait_for_events" {
        return 10;
    }
    let held = message.get("timeout").and_then(Value::as_f64).unwrap_or(EVENTS_DEFAULT_TIMEOUT);
    held.clamp(0.0, EVENTS_MAX_TIMEOUT) as u64 + 15
}

/// Who the server works for. One per process; each call gets its own `send`.
#[derive(Clone, Debug)]
pub struct Server {
    /// The pane the agent runs in, if it runs in Boo.
    pub own_pane: Option<String>,
    /// The agent's working directory: default cwd for new panes and the
    /// repo for new tasks.
    pub cwd: String,
    /// `BOO_TOKEN` of the agent's terminal, sent with every command so Boo
    /// knows who asks (some commands are refused without it).
    pub token: Option<String>,
    /// False when the agent runs outside Boo (another terminal or IDE): the
    /// server then lists no tools and its instructions say so, so the agent
    /// does not drive Boo windows the user is not looking at.
    pub inside_boo: bool,
    /// Whether the browser_* tools are offered. Opt-in (Settings › Browser ›
    /// "Browser tools over MCP"), read once when the server starts.
    pub browser: bool,
    /// Reported as `serverInfo.version`.
    pub version: String,
}

impl Server {
    pub fn new(own_pane: Option<String>, cwd: impl Into<String>) -> Self {
        Server { own_pane, cwd: cwd.into(), token: None, inside_boo: true, browser: false, version: "dev".into() }
    }

    /// The response to one message; `None` for notifications and client
    /// responses.
    pub fn handle(&self, message: &Message, send: &mut Send) -> Option<Message> {
        let method = message.str("method")?;
        let id = message.get("id").filter(|id| !id.is_null())?.clone();
        let empty = Message::new();
        let params = message.object("params").unwrap_or(&empty);
        match method {
            "initialize" => {
                let instructions = if !self.inside_boo {
                    OUTSIDE_INSTRUCTIONS.to_string()
                } else if self.browser {
                    format!("{INSTRUCTIONS} {BROWSER_INSTRUCTIONS}")
                } else {
                    INSTRUCTIONS.to_string()
                };
                Some(result(
                    id,
                    json!({
                        "protocolVersion": params.str("protocolVersion").unwrap_or(PROTOCOL_VERSION),
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "boo", "version": self.version},
                        "instructions": instructions
                    }),
                ))
            }
            "ping" => Some(result(id, json!({}))),
            "tools/list" => {
                let tools = if self.inside_boo { tools::tools(self.browser) } else { Vec::new() };
                Some(result(id, json!({ "tools": tools })))
            }
            "tools/call" => {
                if !self.inside_boo {
                    return Some(text_result(id, OUTSIDE_INSTRUCTIONS, true));
                }
                let name = match params.str("name") {
                    Some(name) if tools::is_tool(name) => name,
                    _ => {
                        let shown = match params.get("name") {
                            Some(Value::String(name)) => name.clone(),
                            Some(other) => other.to_string(),
                            None => String::new(),
                        };
                        return Some(error_response(id, -32602, &format!("unknown tool: {shown}")));
                    }
                };
                // Boo refuses these too (`via: mcp`); answering here saves the round trip.
                if is_browser_command(name) && !self.browser {
                    return Some(text_result(id, BROWSER_OFF, true));
                }
                let arguments = params.object("arguments").unwrap_or(&empty);
                Some(match self.call(name, arguments, send) {
                    Ok(text) => text_result(id, &text, false),
                    Err(failure) => text_result(id, &failure.0, true),
                })
            }
            _ => Some(error_response(id, -32601, &format!("method not found: {method}"))),
        }
    }

    fn call(&self, name: &str, args: &Message, send: &mut Send) -> Result<String, Failure> {
        let own = self.own_pane.as_deref();
        let pane_or_own = || args.str("pane_id").or(own);
        match name {
            "get_layout" => {
                let mut message = cmd("get_layout");
                if let Some(scope) = args.str("scope") {
                    message.insert("scope".into(), scope.into());
                }
                let mut reply = self.boo(message, pane_or_own(), send)?;
                reply.insert("your_pane".into(), own.map_or(Value::Null, Value::from));
                Ok(pretty(&Value::Object(reply)))
            }
            "split_pane" => {
                let mut message = cmd("split_pane");
                message.insert("direction".into(), args.str("direction").unwrap_or("right").into());
                message.insert("focus".into(), args.bool("focus").unwrap_or(false).into());
                message.insert("cwd".into(), args.str("cwd").unwrap_or(&self.cwd).into());
                if let Some(command) = args.str("command") {
                    message.insert("command".into(), command.into());
                }
                let reply = self.boo(message, pane_or_own(), send)?;
                let mut out = Message::new();
                out.insert("pane_id".into(), reply.get("pane_id").cloned().unwrap_or(Value::Null));
                if reply.bool("started") == Some(false) {
                    out.insert(
                        "note".into(),
                        "The workspace is in the background; the pane's shell (and command) starts when the user opens it."
                            .into(),
                    );
                }
                Ok(pretty(&Value::Object(out)))
            }
            "open_panel" => {
                let mut message = cmd("open_panel");
                message.insert("panel".into(), args.str("panel").unwrap_or("").into());
                message.insert("direction".into(), args.str("direction").unwrap_or("right").into());
                message.insert("focus".into(), args.bool("focus").unwrap_or(false).into());
                let reply = self.boo(message, pane_or_own(), send)?;
                let mut out = Message::new();
                out.insert("pane_id".into(), reply.get("pane_id").cloned().unwrap_or(Value::Null));
                out.insert("created".into(), reply.get("created").cloned().unwrap_or(Value::Null));
                Ok(pretty(&Value::Object(out)))
            }
            "read_pane" => {
                let lines = args.int("lines").unwrap_or(100);
                if let Some(tab) = args.str("tab_id").filter(|tab| !tab.is_empty()) {
                    let mut message = cmd("get_screen");
                    message.insert("lines".into(), lines.into());
                    message.insert("tab_id".into(), tab.into());
                    return Ok(self.boo(message, None, send)?.str("text").unwrap_or("").to_string());
                }
                let pane = self.required_pane(args, None, true)?;
                let mut message = cmd("get_screen");
                message.insert("lines".into(), lines.into());
                Ok(self.boo(message, Some(pane), send)?.str("text").unwrap_or("").to_string())
            }
            "send_text" => {
                let pane = self.required_pane(args, Some("Refusing to type into your own pane."), false)?;
                let text = args.str("text").ok_or_else(|| Failure::new("text is required"))?;
                let mut message = cmd("send_text");
                message.insert("text".into(), text.into());
                message.insert("submit".into(), args.bool("submit").unwrap_or(true).into());
                let reply = self.boo(message, Some(pane), send)?;
                Ok(pending(&reply).unwrap_or_else(|| "sent".into()))
            }
            "close_pane" => {
                let pane = self.required_pane(args, Some("Refusing to close your own pane."), false)?;
                let reply = self.boo(cmd("close_pane"), Some(pane), send)?;
                Ok(pending(&reply).unwrap_or_else(|| "closed".into()))
            }
            "list_agents" => Ok(slim_agents(&self.boo(cmd("agent_inbox"), None, send)?).to_string()),
            "new_agent_task" => {
                let cwd = args.str("cwd").filter(|cwd| !cwd.is_empty()).unwrap_or(&self.cwd);
                let mut message = cmd("new_agent_task");
                message.insert("cwd".into(), cwd.into());
                copy(args, &mut message, &["name", "prompt", "agent", "model", "profile"]);
                let reply = self.boo(message, None, send)?;
                let mut out = Message::new();
                for key in ["handle", "tab_id", "workspace_id", "path"] {
                    out.insert(key.into(), reply.get(key).cloned().unwrap_or(Value::Null));
                }
                out.insert(
                    "note".into(),
                    format!(
                        "You hear back automatically: its final answer, questions and exit arrive in your prompt as <boo from=\"{}…\"> messages.",
                        reply.str("handle").unwrap_or("")
                    )
                    .into(),
                );
                Ok(pretty(&Value::Object(out)))
            }
            "send_message" => {
                let to = args
                    .str("to")
                    .filter(|to| !to.is_empty())
                    .ok_or_else(|| Failure::new("to is required: a handle like t3, parent, or a tab_id"))?;
                let text = args.str("text").ok_or_else(|| Failure::new("text is required"))?;
                let mut message = cmd("agent_send");
                message.insert("to".into(), to.into());
                message.insert("text".into(), text.into());
                let reply = self.boo(message, own, send)?;
                if let Some(pending) = pending(&reply) {
                    return Ok(pending);
                }
                let label = reply.str("to").unwrap_or(to);
                Ok(if reply.str("status") == Some("queued") {
                    format!("queued for {label}; it is delivered when that agent finishes its current turn")
                } else {
                    format!("delivered to {label}")
                })
            }
            "card" => {
                let mut message = cmd("card");
                message.insert("op".into(), args.str("op").unwrap_or("list").into());
                copy(
                    args,
                    &mut message,
                    &["id", "title", "owner", "after", "criteria", "accept", "agent", "model", "note", "max_members"],
                );
                let reply = self.boo(message, own, send)?;
                Ok(pretty(&Value::Object(reply)))
            }
            "read_messages" => Ok(pretty(&Value::Object(self.boo(cmd("agent_messages"), own, send)?))),
            "run_recipe" => {
                let mut message = cmd("run_recipe");
                copy(args, &mut message, &["name", "path"]);
                let reply = self.boo(message, None, send)?;
                let field = |key: &str| reply.get(key).cloned().unwrap_or(Value::Null);
                Ok(pretty(&json!({"workspace_id": field("workspace_id"), "name": field("name")})))
            }
            "open_review" => {
                self.boo(cmd("review_changes"), pane_or_own(), send)?;
                Ok("opened".into())
            }
            "wait_for_events" => {
                let mut message = cmd("wait_for_events");
                copy(args, &mut message, &["since", "timeout"]);
                Ok(pretty(&Value::Object(self.boo(message, None, send)?)))
            }
            "agent_respond" => {
                let mut message = cmd("agent_respond");
                message.insert("tab_id".into(), required_tab(args)?.into());
                let response = args.str("response").ok_or_else(|| {
                    Failure::new("response (approve or deny) is required; to message an agent, use send_message")
                })?;
                message.insert("response".into(), response.into());
                if let Some(shown) = args.get("updated_at") {
                    message.insert("updated_at".into(), shown.clone());
                }
                let reply = self.boo(message, None, send)?;
                Ok(pending(&reply).unwrap_or_else(|| "sent".into()))
            }
            "focus_pane" => {
                let mut message = cmd("agent_jump");
                message.insert("tab_id".into(), required_tab(args)?.into());
                self.boo(message, None, send)?;
                Ok("focused".into())
            }
            _ if is_browser_command(name) => {
                let mut message = cmd(name);
                message.insert("via".into(), "mcp".into());
                for key in tools::browser_keys() {
                    if let Some(value) = args.get(&key) {
                        message.insert(key, value.clone());
                    }
                }
                let reply = self.boo(message, own, send)?;
                Ok(pending(&reply).unwrap_or_else(|| pretty(&Value::Object(reply))))
            }
            "close_agent" => {
                let mut message = cmd("agent_close");
                message.insert("tab_id".into(), required_tab(args)?.into());
                let reply = self.boo(message, None, send)?;
                Ok(format!("closed {}", reply.str("closed").unwrap_or("")))
            }
            _ => Err(Failure(format!("unknown tool: {name}"))),
        }
    }

    /// Sends `message` aimed at `pane` and unwraps Boo's `ok`/`error` reply.
    fn boo(&self, mut message: Message, pane: Option<&str>, send: &mut Send) -> Result<Message, Failure> {
        if let Some(pane) = pane {
            message.insert("pane_id".into(), pane.into());
        }
        if let Some(token) = &self.token {
            message.insert("token".into(), token.as_str().into());
        }
        let mut reply = send(&message)?;
        if reply.bool("ok") != Some(true) {
            return Err(Failure(match reply.str("error") {
                Some(error) => error.to_string(),
                None => format!("Boo refused {}", message.str("cmd").unwrap_or("the command")),
            }));
        }
        reply.remove("ok");
        Ok(reply)
    }

    fn required_pane<'a>(&self, args: &'a Message, not_own: Option<&str>, or_tab: bool) -> Result<&'a str, Failure> {
        let pane = args.str("pane_id").filter(|pane| !pane.is_empty()).ok_or_else(|| {
            Failure(format!(
                "{} is required (get_layout lists them)",
                if or_tab { "pane_id or tab_id" } else { "pane_id" }
            ))
        })?;
        if let Some(refusal) = not_own {
            if pane.eq_ignore_ascii_case(self.own_pane.as_deref().unwrap_or("")) {
                return Err(Failure::new(refusal));
            }
        }
        Ok(pane)
    }
}

/// `list_agents` without what costs an agent tokens and tells it nothing:
/// session ids, start times, empty fields, and replies past `REPLY_PREVIEW`
/// characters (read_pane shows the rest).
fn slim_agents(reply: &Message) -> Value {
    const KEEP: &[&str] =
        &["handle", "name", "state", "agent", "cwd", "parent", "children", "queued", "message", "tab_id", "updated_at"];
    const REPLY_PREVIEW: usize = 300;
    let rows: Vec<Value> = reply
        .objects("items")
        .unwrap_or_default()
        .iter()
        .map(|row| {
            let mut slim = Message::new();
            for key in KEEP {
                match row.get(*key) {
                    None | Some(Value::Null) => {}
                    Some(Value::Array(list)) if list.is_empty() => {}
                    Some(Value::Number(n)) if *key == "queued" && n.as_i64() == Some(0) => {}
                    Some(value) => {
                        slim.insert((*key).into(), value.clone());
                    }
                }
            }
            if row.bool("attention") == Some(true) {
                slim.insert("attention".into(), true.into());
            }
            if let Some(text) = row.str("reply") {
                let preview = match text.char_indices().nth(REPLY_PREVIEW) {
                    Some((end, _)) => format!("{}… (read_pane shows the rest)", &text[..end]),
                    None => text.to_string(),
                };
                slim.insert("reply".into(), preview.into());
            }
            Value::Object(slim)
        })
        .collect();
    json!({ "attention": reply.get("attention").cloned().unwrap_or(json!(0)), "items": rows })
}

fn required_tab(args: &Message) -> Result<&str, Failure> {
    args.str("tab_id")
        .filter(|tab| !tab.is_empty())
        .ok_or_else(|| Failure::new("tab_id is required (get_layout with scope app lists them)"))
}

fn cmd(name: &str) -> Message {
    let mut message = Message::new();
    message.insert("cmd".into(), name.into());
    message
}

/// Copies the keys `args` has, as given.
fn copy(args: &Message, message: &mut Message, keys: &[&str]) {
    for key in keys {
        if let Some(value) = args.get(*key) {
            message.insert((*key).into(), value.clone());
        }
    }
}

/// What to tell the agent when Boo put the command on an approval card.
fn pending(reply: &Message) -> Option<String> {
    if reply.str("status") != Some("pending") {
        return None;
    }
    Some(format!(
        "Waiting for the user to approve (approval_id {}). The outcome arrives as an approval_resolved event from wait_for_events; do not repeat the call.",
        reply.str("approval_id").unwrap_or("")
    ))
}

fn result(id: Value, result: Value) -> Message {
    let Value::Object(map) = json!({"jsonrpc": "2.0", "id": id, "result": result}) else { unreachable!() };
    map
}

fn text_result(id: Value, text: &str, is_error: bool) -> Message {
    let mut body = json!({"content": [{"type": "text", "text": text}]});
    if is_error {
        body["isError"] = true.into();
    }
    result(id, body)
}

pub fn error_response(id: Value, code: i64, message: &str) -> Message {
    let Value::Object(map) = json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}) else {
        unreachable!()
    };
    map
}

#[cfg(test)]
mod tests;
