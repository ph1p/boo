//! `boo hook`: what coding agents run to report their state to Boo's agent
//! inbox. Boo registers it in each agent's config (`boo-app` integration).
//!
//! ```text
//! boo hook [claude]           Claude Code hooks, JSON payload on stdin
//! boo hook codex-hooks        Codex lifecycle hooks, payload on stdin
//! boo hook codex <json>       Codex `notify`: the payload is the last argument
//! boo hook copilot <event>    GitHub Copilot CLI hooks, payload on stdin
//! boo hook idle               a shell saw an agent command exit
//! ```
//!
//! Never blocks or fails the agent: it prints nothing but the SessionStart
//! context and always exits 0. Outside a Boo terminal, or while agents are
//! off in Boo (`~/.boo/agents-disabled`), it does nothing.

use serde_json::{json, Map, Value};
use std::path::Path;

/// Told to the agent at session start: how to use Boo's crew from its tab.
/// The OpenCode, pi and Hermes plugins carry a byte-identical copy, so the
/// text has no quotes, backticks or line continuations (a test checks).
pub const CREW_CONTEXT: &str = "You run in a tab of Boo, a terminal app for coding agents. For a helper agent (parallel work, a review, a second opinion), start a real one with the boo CLI instead of an in-process subagent, so the user can watch it and talk to it:
- boo run '<prompt>': a helper in a tab next to yours, in your folder. Boo makes no branch or worktree; git stays with the user.
- boo agents: every agent with its handle (t1, t2, ...) and state; (you) marks your tab.
- boo wait <handle>: blocks until it finishes its turn and prints its answer. Exit 3: it asks a question. Exit 124: still working after 9 minutes, run it again.
- boo send <handle> <text>: message it (or parent); delivered when it finishes its turn.
- boo close <handle>: close a helper once you have its answer.
- boo card add <title> --owner <name> [--after 1,2]: plan work for several helpers as cards; Boo starts them and wakes you only to decide.
- boo run --crew <name> <goal>: start a saved crew from .boo/crews; its lead plans the goal as cards. boo run --crew lists them.
Helpers report back on their own as <boo from=... state=...> messages and close when your tab closes. boo help lists the rest.";

/// A reply longer than this is cut.
const REPLY_LIMIT: usize = 4000;
/// How much of a transcript's end is searched for the last reply.
const TRANSCRIPT_TAIL: u64 = 256 * 1024;

/// Whether `args` reads a payload from stdin. Codex `notify` passes it as an
/// argument and `idle` has none: stdin may be a terminal there.
pub fn reads_stdin(args: &[String]) -> bool {
    !matches!(args.first().map(String::as_str), Some("codex" | "idle"))
}

/// What one hook run does: the line to print for the agent, and the message
/// to send to Boo's socket.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub print: Option<String>,
    pub send: Option<Map<String, Value>>,
}

/// One inbox event: its name, message and tool.
struct Event {
    name: &'static str,
    message: Option<String>,
    tool: Option<String>,
}

impl Event {
    fn new(name: &'static str) -> Self {
        Self { name, message: None, tool: None }
    }

    fn message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    fn tool(mut self, tool: Option<&str>) -> Self {
        self.tool = tool.map(str::to_string);
        self
    }
}

/// What to print and send for `args` (after `hook`) and the stdin `payload`.
/// `pane` and `tab` are the terminal's ids, `now` the run's start in seconds
/// since the epoch: Boo drops a report older than one it already has.
pub fn plan(args: &[String], stdin: &str, pane: &str, tab: Option<&str>, now: f64) -> Plan {
    let parse = |text: &str| serde_json::from_str::<Value>(text).ok().filter(Value::is_object);
    let kind = args.first().map(String::as_str).unwrap_or("claude");
    let mut print = None;
    let (agent, payload, event) = match kind {
        "idle" => {
            let mut send = Map::new();
            send.insert("cmd".into(), json!("agent_idle"));
            send.insert("pane_id".into(), json!(pane));
            return Plan { print: None, send: Some(send) };
        }
        "codex" => {
            let payload = args.get(1..).and_then(<[String]>::last).and_then(|text| parse(text)).unwrap_or(json!({}));
            if payload.get("type").and_then(Value::as_str) != Some("agent-turn-complete") {
                return Plan::default();
            }
            ("codex", payload, Some(Event::new("stop")))
        }
        "codex-hooks" => {
            let payload = parse(stdin).unwrap_or(json!({}));
            let event = if str_of(&payload, "hook_event_name") == Some("SessionStart") {
                print = Some(session_start_context());
                Some(Event::new("start"))
            } else {
                codex_event(&payload)
            };
            ("codex", payload, event)
        }
        "copilot" => {
            let name = args.get(1).map(String::as_str).unwrap_or_default();
            let mut payload = parse(stdin).unwrap_or(json!({}));
            if let Some(id) = payload.get("sessionId").cloned() {
                payload.as_object_mut().map(|object| object.entry("session_id").or_insert(id));
            }
            let event = if name == "sessionStart" {
                print = Some(json!({"additionalContext": CREW_CONTEXT}).to_string());
                Some(Event::new("start"))
            } else {
                copilot_event(name, &payload)
            };
            ("copilot", payload, event)
        }
        _ => {
            let payload = parse(stdin);
            let empty = payload.is_none();
            let payload = payload.unwrap_or(json!({}));
            let event = if str_of(&payload, "hook_event_name") == Some("SessionStart") {
                print = Some(session_start_context());
                // Also lists the idle agent before its first prompt (a resumed task).
                Some(Event::new("start"))
            } else {
                // Registrations without a payload were Stop hooks.
                claude_event(&payload).or_else(|| empty.then(|| Event::new("stop")))
            };
            ("claude", payload, event)
        }
    };
    let Some(event) = event else { return Plan { print, send: None } };
    let mut send = Map::new();
    send.insert("cmd".into(), json!("agent_event"));
    send.insert("pane_id".into(), json!(pane));
    send.insert("event".into(), json!(event.name));
    send.insert("agent".into(), json!(agent));
    send.insert("at".into(), json!(now));
    if let Some(tab) = tab.filter(|t| !t.is_empty()) {
        send.insert("tab_id".into(), json!(tab));
    }
    let reply = (event.name == "stop").then(|| last_reply(&payload)).flatten();
    let optional = [
        ("message", event.message),
        ("tool", event.tool),
        ("reply", reply),
        ("session_id", str_of(&payload, "session_id").map(str::to_string)),
        ("cwd", str_of(&payload, "cwd").map(str::to_string)),
        // Set on a subagent's own events: tells its tools from the agent's.
        ("subagent_id", str_of(&payload, "agent_id").map(str::to_string)),
    ];
    for (key, value) in optional {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            send.insert(key.into(), json!(value));
        }
    }
    Plan { print, send: Some(send) }
}

/// Claude Code's and Codex' SessionStart output: context the agent reads.
fn session_start_context() -> String {
    json!({"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": CREW_CONTEXT}}).to_string()
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn claude_event(p: &Value) -> Option<Event> {
    let tool = str_of(p, "tool_name");
    Some(match str_of(p, "hook_event_name").unwrap_or_default() {
        "UserPromptSubmit" => Event::new("prompt"),
        "PreToolUse" if tool == Some("AskUserQuestion") => {
            // The question itself, instead of the generic notification that follows.
            let question = p
                .pointer("/tool_input/questions/0/question")
                .and_then(Value::as_str)
                .filter(|q| !q.is_empty())
                .unwrap_or("has a question");
            Event::new("question").message(question).tool(tool)
        }
        "PreToolUse" | "PostToolUse" => Event::new("tool").tool(tool),
        "Notification" => {
            let kind = str_of(p, "notification_type").unwrap_or_default();
            let message = str_of(p, "message").unwrap_or_default();
            if matches!(kind, "permission_prompt" | "elicitation_dialog")
                || (kind.is_empty() && message.contains("permission"))
            {
                Event::new("permission").message(message)
            } else {
                return None; // idle reminders, auth notices
            }
        }
        "SubagentStart" => Event::new("subagent-start"),
        "SubagentStop" => Event::new("subagent-stop"),
        "Stop" => Event::new("stop"),
        "StopFailure" => {
            // The turn ended on an API error (rate limit, auth, billing...).
            let kind = ["error_type", "matcher", "error"].iter().find_map(|k| str_of(p, k));
            let detail = ["error_message", "message"].iter().find_map(|k| str_of(p, k));
            let text = [kind, detail].into_iter().flatten().collect::<Vec<_>>().join(" ");
            let text = if text.is_empty() { "API error".to_string() } else { text.replace('_', " ") };
            Event::new("error").message(text)
        }
        "SessionEnd" => Event::new("end"),
        _ => return None,
    })
}

fn codex_event(p: &Value) -> Option<Event> {
    match str_of(p, "hook_event_name") {
        Some("PermissionRequest") => {
            let command = match p.pointer("/tool_input/command") {
                Some(Value::String(command)) => command.clone(),
                Some(Value::Array(parts)) => parts
                    .iter()
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => String::new(),
            };
            let message = if command.is_empty() {
                "needs your permission".to_string()
            } else {
                format!("wants to run {command}")
            };
            Some(Event::new("permission").message(message).tool(str_of(p, "tool_name")))
        }
        Some("Interrupt") => Some(Event::new("stop")),
        _ => claude_event(p),
    }
}

fn copilot_event(name: &str, p: &Value) -> Option<Event> {
    let tool = str_of(p, "toolName");
    Some(match name {
        "userPromptSubmitted" => Event::new("prompt"),
        "preToolUse" if tool == Some("ask_user") => {
            let args = match p.get("toolArgs") {
                Some(Value::String(text)) => serde_json::from_str(text).unwrap_or(Value::Null),
                Some(other) => other.clone(),
                None => Value::Null,
            };
            let question = str_of(&args, "question").filter(|q| !q.is_empty()).unwrap_or("has a question");
            Event::new("question").message(question).tool(tool)
        }
        "preToolUse" => Event::new("tool").tool(tool),
        "notification" => {
            let kind = str_of(p, "notification_type").unwrap_or_default();
            let message = str_of(p, "message").unwrap_or_default();
            if kind.contains("permission") || message.to_lowercase().contains("permission") {
                Event::new("permission").message(if message.is_empty() { "needs your permission" } else { message })
            } else if kind == "elicitation_dialog" {
                Event::new("question").message(if message.is_empty() { "has a question" } else { message })
            } else {
                return None;
            }
        }
        "errorOccurred" if p.get("recoverable") == Some(&Value::Bool(false)) => {
            let mut event = Event::new("error");
            if let Some(text) = p.pointer("/error/message").and_then(Value::as_str) {
                event = event.message(text);
            }
            event
        }
        "agentStop" => Event::new("stop"),
        "sessionEnd" => Event::new("end"),
        _ => return None,
    })
}

/// The agent's last answer, reported to the agent that started it: from the
/// payload, else from the end of its transcript.
fn last_reply(p: &Value) -> Option<String> {
    let inline = ["last_assistant_message", "last-assistant-message"].iter().find_map(|k| str_of(p, k));
    let text = match inline.filter(|t| !t.trim().is_empty()) {
        Some(text) => text.to_string(),
        None => {
            let path = ["transcript_path", "transcriptPath"].iter().find_map(|k| str_of(p, k))?;
            transcript_reply(Path::new(path))?
        }
    };
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some(match text.char_indices().nth(REPLY_LIMIT) {
        Some((cut, _)) => format!("{}\n...", &text[..cut]),
        None => text.to_string(),
    })
}

/// The newest assistant text in a Claude Code or Copilot transcript (JSONL).
fn transcript_reply(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.seek(SeekFrom::End(0)).ok()?;
    file.seek(SeekFrom::Start(len.saturating_sub(TRANSCRIPT_TAIL))).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    transcript_reply_in(&String::from_utf8_lossy(&bytes))
}

fn transcript_reply_in(text: &str) -> Option<String> {
    for line in text.lines().rev() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else { continue };
        let content = match str_of(&entry, "type") {
            Some("assistant") => entry.pointer("/message/content"), // Claude Code
            Some("assistant.message") => entry.pointer("/data/content"), // Copilot CLI
            _ => continue,
        };
        let text = match content {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter(|part| str_of(part, "type") == Some("text"))
                .filter_map(|part| str_of(part, "text"))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => continue,
        };
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_carry_the_same_crew_context() {
        let plugins = [
            include_str!("../../boo-app/assets/integration/boo-opencode-plugin.js"),
            include_str!("../../boo-app/assets/integration/boo-pi-extension.ts"),
            include_str!("../../boo-app/assets/integration/boo-hermes-plugin.py"),
        ];
        for plugin in plugins {
            assert!(plugin.contains(CREW_CONTEXT), "a plugin's copy of CREW_CONTEXT differs from hook.rs");
        }
        assert!(!CREW_CONTEXT.contains(['"', '`', '\\']));
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn sent(plan: &Plan) -> &Map<String, Value> {
        plan.send.as_ref().expect("a message")
    }

    #[test]
    fn claude_session_start_prints_context_and_reports_start() {
        let stdin = r#"{"hook_event_name":"SessionStart","session_id":"s1","cwd":"/w"}"#;
        let plan = plan(&[], stdin, "P", Some("T"), 5.0);
        let printed: Value = serde_json::from_str(plan.print.as_deref().unwrap()).unwrap();
        assert_eq!(printed.pointer("/hookSpecificOutput/additionalContext").unwrap(), CREW_CONTEXT);
        let msg = sent(&plan);
        assert_eq!(msg["cmd"], "agent_event");
        assert_eq!(msg["event"], "start");
        assert_eq!(msg["agent"], "claude");
        assert_eq!(msg["pane_id"], "P");
        assert_eq!(msg["tab_id"], "T");
        assert_eq!(msg["session_id"], "s1");
        assert_eq!(msg["cwd"], "/w");
        assert_eq!(msg["at"], 5.0);
    }

    #[test]
    fn claude_events_map_to_inbox_states() {
        let cases = [
            (r#"{"hook_event_name":"UserPromptSubmit"}"#, Some("prompt")),
            (r#"{"hook_event_name":"PostToolUse","tool_name":"Bash"}"#, Some("tool")),
            (
                r#"{"hook_event_name":"Notification","notification_type":"permission_prompt","message":"ok?"}"#,
                Some("permission"),
            ),
            (r#"{"hook_event_name":"Notification","notification_type":"idle_prompt"}"#, None),
            (r#"{"hook_event_name":"SubagentStart","agent_id":"a1"}"#, Some("subagent-start")),
            (r#"{"hook_event_name":"SessionEnd"}"#, Some("end")),
            (r#"{"hook_event_name":"Unknown"}"#, None),
            ("", Some("stop")),
        ];
        for (stdin, want) in cases {
            let plan = plan(&args(&["claude"]), stdin, "P", None, 0.0);
            assert_eq!(
                plan.send.as_ref().map(|m| m["event"].as_str().unwrap().to_string()).as_deref(),
                want,
                "{stdin}"
            );
        }
    }

    #[test]
    fn claude_question_and_api_error_carry_their_text() {
        let q = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which?"}]}}"#;
        let plan_q = plan(&[], q, "P", None, 0.0);
        assert_eq!(sent(&plan_q)["message"], "Which?");
        assert_eq!(sent(&plan_q)["tool"], "AskUserQuestion");
        let e = r#"{"hook_event_name":"StopFailure","error_type":"rate_limit","error_message":"slow down"}"#;
        assert_eq!(sent(&plan(&[], e, "P", None, 0.0))["message"], "rate limit slow down");
    }

    #[test]
    fn stop_reports_the_last_reply() {
        let stdin = r#"{"hook_event_name":"Stop","last_assistant_message":"  done  "}"#;
        assert_eq!(sent(&plan(&[], stdin, "P", None, 0.0))["reply"], "done");
        let long = "x".repeat(REPLY_LIMIT + 10);
        let stdin = json!({"hook_event_name": "Stop", "last_assistant_message": long}).to_string();
        let reply = sent(&plan(&[], &stdin, "P", None, 0.0))["reply"].as_str().unwrap().to_string();
        assert!(reply.ends_with("\n...") && reply.len() == REPLY_LIMIT + 4);
    }

    #[test]
    fn transcript_reply_takes_the_newest_assistant_text() {
        let text = [
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"old"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"new"},{"type":"tool_use"}]}}"#,
            r#"{"type":"user","message":{"content":"hi"}}"#,
            "not json",
        ]
        .join("\n");
        assert_eq!(transcript_reply_in(&text).as_deref(), Some("new"));
        assert_eq!(
            transcript_reply_in(r#"{"type":"assistant.message","data":{"content":"cp"}}"#).as_deref(),
            Some("cp")
        );
    }

    #[test]
    fn codex_notify_reports_turn_ends_only() {
        let done = args(&["codex", r#"{"type":"agent-turn-complete"}"#]);
        let msg = plan(&done, "", "P", None, 0.0);
        assert_eq!(sent(&msg)["event"], "stop");
        assert_eq!(sent(&msg)["agent"], "codex");
        assert_eq!(plan(&args(&["codex", r#"{"type":"other"}"#]), "", "P", None, 0.0), Plan::default());
        assert!(!reads_stdin(&done));
    }

    #[test]
    fn codex_hooks_permission_names_the_command() {
        let stdin =
            r#"{"hook_event_name":"PermissionRequest","tool_name":"shell","tool_input":{"command":["git","push"]}}"#;
        let plan = plan(&args(&["codex-hooks"]), stdin, "P", None, 0.0);
        assert_eq!(sent(&plan)["message"], "wants to run git push");
        assert_eq!(sent(&plan)["agent"], "codex");
    }

    #[test]
    fn copilot_events_and_session_id() {
        let start = plan(&args(&["copilot", "sessionStart"]), r#"{"sessionId":"c1"}"#, "P", None, 0.0);
        assert_eq!(start.print.as_deref(), Some(json!({"additionalContext": CREW_CONTEXT}).to_string().as_str()));
        assert_eq!(sent(&start)["session_id"], "c1");
        let ask = r#"{"toolName":"ask_user","toolArgs":"{\"question\":\"Ship?\"}"}"#;
        assert_eq!(sent(&plan(&args(&["copilot", "preToolUse"]), ask, "P", None, 0.0))["message"], "Ship?");
        let fatal = r#"{"recoverable":false,"error":{"message":"boom"}}"#;
        assert_eq!(sent(&plan(&args(&["copilot", "errorOccurred"]), fatal, "P", None, 0.0))["event"], "error");
        assert!(plan(&args(&["copilot", "errorOccurred"]), r#"{"recoverable":true}"#, "P", None, 0.0).send.is_none());
    }

    #[test]
    fn idle_sends_agent_idle() {
        let plan = plan(&args(&["idle"]), "", "P", Some("T"), 0.0);
        assert_eq!(serde_json::Value::Object(sent(&plan).clone()), json!({"cmd": "agent_idle", "pane_id": "P"}));
    }
}
