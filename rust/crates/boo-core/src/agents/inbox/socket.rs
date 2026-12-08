//! The inbox's socket commands and the remote-control page's view of it.

use super::{capitalized, AgentInbox, Event, Item, ProgramReport, ProgramState, Response, State};
use crate::agents::kind::AgentKind;
use crate::agents::{handoff, json_id, non_empty, AgentHost};
use crate::Id;
use serde_json::{json, Map, Value};

impl AgentInbox {
    /// `agent_event`: a hook's report.
    pub fn handle_socket_event(&mut self, json: &Map<String, Value>, host: &mut dyn AgentHost) -> Value {
        let Some(event) = json.get("event").and_then(Value::as_str) else {
            return json!({ "ok": false, "error": "missing event" });
        };
        // Agents off: hooks installed before the switch flipped report nothing.
        if !host.agents_enabled() {
            return json!({ "ok": true, "state": null });
        }
        let now = host.now();
        let mut base = Event::new(event);
        base.message = non_empty(json.get("message"));
        base.tool = non_empty(json.get("tool"));
        base.session_id = non_empty(json.get("session_id"));
        base.cwd = non_empty(json.get("cwd"));
        if let Some(tab) = Self::orchestrator_tab(json, host) {
            self.apply_orchestrator(tab, base, now);
            return json!({ "ok": true, "state": self.orchestrator.as_ref().map(|item| item.state.raw_value()) });
        }
        let Some(tab) = Self::resolve_tab(json, host) else {
            return json!({ "ok": false, "error": "tab not found" });
        };
        base.agent = non_empty(json.get("agent")).unwrap_or_else(|| "claude".to_string());
        base.reply = non_empty(json.get("reply"));
        base.pid = host.foreground_pid(tab);
        base.reported_at = json.get("at").and_then(Value::as_f64);
        base.subagent_id = non_empty(json.get("subagent_id"));
        if self.apply(tab, base, now, host).is_some() {
            self.signal_attention(tab, host);
        }
        json!({ "ok": true, "state": self.items.get(&tab).map(|item| item.state.raw_value()) })
    }

    /// OSC 7501 (Program Status): the most urgent status a program in the tab
    /// reports, as a hook would; `None` when it cleared its last record, which
    /// drops the row. `idle` is a finished turn already seen: the program
    /// still runs but wants nothing, so it keeps its row without a badge.
    /// Signals attention like [`handle_socket_event`](Self::handle_socket_event).
    pub fn handle_program_status(&mut self, tab: Id, report: Option<ProgramReport<'_>>, host: &mut dyn AgentHost) {
        if !host.agents_enabled() || host.orchestrator_tab() == Some(tab) {
            return;
        }
        let Some(ProgramReport { state, app, message }) = report else {
            self.remove(tab);
            return;
        };
        let (name, idle) = match state {
            ProgramState::Working => ("working", false),
            ProgramState::Blocked => ("needs-input", false),
            ProgramState::Done => ("done", false),
            ProgramState::Error => ("error", false),
            ProgramState::Idle => ("done", true),
        };
        let now = host.now();
        let existing = self.items.get(&tab).cloned();
        let agent = app
            .map(str::trim)
            .filter(|app| !app.is_empty())
            .map(str::to_string)
            .or_else(|| existing.as_ref().map(|item| item.agent.clone()))
            .unwrap_or_else(|| "agent".to_string());
        let mut event = Event::new(name).agent(&agent);
        event.message = message.map(str::trim).filter(|m| !m.is_empty()).map(str::to_string);
        let previous = existing.as_ref().map(|item| item.state);
        let Some(mut item) = Self::updated(existing, tab, event, now) else { return };
        item.pid = host.foreground_pid(tab).or(item.pid);
        if idle {
            item.seen = true;
            item.message = None;
        }
        let attention = item.needs_attention() && previous != Some(item.state);
        self.items.insert(tab, item);
        self.changed();
        if attention {
            self.signal_attention(tab, host);
        }
    }

    fn orchestrator_tab(json: &Map<String, Value>, host: &dyn AgentHost) -> Option<Id> {
        let tab = host.orchestrator_tab()?;
        if json_id(json.get("tab_id")) == Some(tab) {
            return Some(tab);
        }
        match host.orchestrator_pane() {
            Some(pane) if json_id(json.get("pane_id")) == Some(pane) => Some(tab),
            _ => None,
        }
    }

    fn resolve_tab(json: &Map<String, Value>, host: &dyn AgentHost) -> Option<Id> {
        if let Some(id) = json_id(json.get("tab_id")) {
            // A hook that names a tab that exists is never moved to another one.
            if host.locate(id).is_some() {
                return Some(id);
            }
            // The id is stale: a shell kept alive across a restart still has the
            // BOO_TAB_ID of its first run (tab ids are new each launch), while its
            // pane id persists. Dropping the event would leave the agent unlisted.
        }
        host.active_tab(json_id(json.get("pane_id"))?)
    }

    /// Marks the tab seen when the user looks at it, else signals it.
    pub fn signal_attention(&mut self, tab: Id, host: &mut dyn AgentHost) {
        let Some(location) = host.locate(tab) else { return };
        if host.is_focused(&location) {
            self.mark_seen(tab);
            return;
        }
        let Some(item) = self.items.get(&tab) else { return };
        host.signal_attention(&location, &Self::summary(item, false));
    }

    /// "Claude needs your input"; `short` leaves out the agent's message.
    pub fn summary(item: &Item, short: bool) -> String {
        let name = Self::display_name(&item.agent);
        if let (false, Some(message)) = (short, item.message.as_deref()) {
            return if message.starts_with(&name) { message.to_string() } else { format!("{name}: {message}") };
        }
        match item.state {
            State::Working => match &item.tool {
                Some(tool) => format!("{name} is working ({tool})"),
                None => format!("{name} is working"),
            },
            State::NeedsInput => format!("{name} needs your input"),
            State::Done => format!("{name} is done"),
            State::Error => format!("{name} stopped with an error"),
        }
    }

    /// "Claude" for `claude`, else the name capitalized.
    pub fn display_name(agent: &str) -> String {
        match AgentKind::infer(agent, Some(agent)) {
            Some(kind) => kind.short_name().to_string(),
            None => capitalized(agent),
        }
    }

    /// `agent_event`, `agent_inbox` (without crew fields; `Agents` adds
    /// them), `agent_respond` and `agent_jump`; None for other commands.
    pub fn handle_socket_command(
        &mut self,
        cmd: &str,
        json: &Map<String, Value>,
        host: &mut dyn AgentHost,
    ) -> Option<Value> {
        match cmd {
            "agent_event" => Some(self.handle_socket_event(json, host)),
            "agent_inbox" => {
                self.prune(host);
                let rows: Vec<Value> =
                    self.sorted_items().into_iter().map(|item| Value::Object(Self::serialize(item))).collect();
                Some(json!({ "ok": true, "attention": self.attention_count(), "items": rows }))
            }
            "agent_respond" => Some(self.respond(json, "remote control", host)),
            "agent_jump" => Some(match json_id(json.get("tab_id")) {
                Some(tab) => json!({ "ok": self.jump(tab, host) }),
                None => json!({ "ok": self.jump_to_next_attention(host) }),
            }),
            _ => None,
        }
    }

    /// An `agent_inbox` row.
    pub fn serialize(item: &Item) -> Map<String, Value> {
        let row = json!({
            "tab_id": item.tab_id.to_string(),
            "agent": item.agent,
            "state": item.state.raw_value(),
            "attention": item.needs_attention(),
            "message": item.message,
            "reply": item.reply,
            "tool": item.tool,
            "session_id": item.session_id,
            "cwd": item.cwd,
            "fresh": item.fresh,
            "updated_at": item.updated_at,
        });
        match row {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    }

    /// Agents waiting for the user, for `get_state` on the remote page.
    pub fn remote_items(&mut self, host: &dyn AgentHost) -> Vec<Value> {
        self.prune(host);
        self.sorted_items()
            .into_iter()
            .filter(|item| item.needs_attention())
            .map(|item| {
                let mut entry = json!({
                    "tab_id": item.tab_id.to_string(),
                    "agent": item.agent,
                    "label": handoff::label(item, host),
                    "state": item.state.raw_value(),
                    "summary": Self::summary(item, false),
                    // A question is answered in its tab: no Approve / Deny.
                    "asks_question": item.asks_question,
                    "updated_at": item.updated_at,
                });
                if item.state == State::NeedsInput {
                    if let Some(screen) = host.read_screen(item.tab_id) {
                        entry["preview"] = Value::String(Self::preview(&screen, Self::PREVIEW_LINES));
                    }
                }
                entry
            })
            .collect()
    }

    /// `agent_respond {text}`: a message for the agent in any state but a
    /// permission prompt, pasted and submitted like typed input.
    fn message(&mut self, tab: Id, text: &str, host: &mut dyn AgentHost) -> Value {
        if text.trim().is_empty() {
            return json!({ "ok": false, "error": "text is empty" });
        }
        let Some(item) = self.items.get(&tab) else {
            return json!({ "ok": false, "error": "no agent runs in that tab" });
        };
        if item.state == State::NeedsInput {
            return json!({ "ok": false, "error": "the agent is waiting for approve or deny, not a message" });
        }
        let agent = item.agent.clone();
        if !host.type_text(tab, text) {
            return json!({ "ok": false, "error": "the agent's terminal is not open" });
        }
        let now = host.now();
        self.apply(tab, Event::new("working").agent(&agent), now, host);
        json!({ "ok": true })
    }

    /// The last `lines` lines of a screen without trailing blank lines,
    /// trailing spaces trimmed.
    pub fn preview(screen: &str, lines: usize) -> String {
        let mut rows: Vec<&str> = screen.split('\n').map(|row| row.trim_end_matches(' ')).collect();
        while rows.last().is_some_and(|row| row.is_empty()) {
            rows.pop();
        }
        rows[rows.len().saturating_sub(lines)..].join("\n")
    }

    /// `agent_respond`: `tab_id`, `response` (`approve` or `deny`) and the
    /// `updated_at` the page showed, so an answer never lands on a newer
    /// prompt; or `tab_id` and `text`, a message for the agent.
    pub fn respond(&mut self, json: &Map<String, Value>, denied_from: &str, host: &mut dyn AgentHost) -> Value {
        let Some(tab) = json_id(json.get("tab_id")) else {
            return json!({ "ok": false, "error": "missing tab_id" });
        };
        if !json.contains_key("response") {
            if let Some(text) = json.get("text").and_then(Value::as_str) {
                return self.message(tab, text, host);
            }
        }
        let Some(response) = json.get("response").and_then(Value::as_str).and_then(Response::from_raw_value) else {
            return json!({ "ok": false, "error": "response must be approve or deny" });
        };
        let item = match self.items.get(&tab) {
            Some(item) if item.state == State::NeedsInput => item,
            _ => return json!({ "ok": false, "error": "the agent is not waiting for an answer" }),
        };
        if item.asks_question {
            return json!({ "ok": false, "error": "the agent asks a question; answer it in its tab" });
        }
        if let Some(shown) = json.get("updated_at").and_then(Value::as_f64) {
            if (shown - item.updated_at).abs() > 0.001 {
                return json!({ "ok": false, "error": "the agent asked something new, look again" });
            }
        }
        let agent = item.agent.clone();
        if !host.send_response(tab, response) {
            return json!({ "ok": false, "error": "the agent's terminal is not open" });
        }
        let now = host.now();
        // The agent's hooks report the next state; until then, show the answer.
        match response {
            Response::Approve => {
                self.apply(tab, Event::new("working").agent(&agent), now, host);
            }
            Response::Deny => {
                // Claude waits for new instructions after a denial, without a Stop hook.
                let event = Event::new("done").agent(&agent).message(&format!("Denied from {denied_from}"));
                self.apply(tab, event, now, host);
                self.mark_seen(tab);
            }
        }
        json!({ "ok": true })
    }
}
