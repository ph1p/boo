//! Coding agents' states, reported by their hooks over the socket
//! (`agent_event`): which one works, waits for the user, or finished.
//! Answering agents from the remote-control page is at the end
//! (`remote_items`, `respond`).

use super::handoff;
use super::kind::AgentKind;
use super::{json_id, non_empty, AgentHost};
use crate::Id;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// What an agent does, as its hooks report it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Working,
    NeedsInput,
    Done,
    Error,
}

impl State {
    pub fn raw_value(self) -> &'static str {
        match self {
            State::Working => "working",
            State::NeedsInput => "needs-input",
            State::Done => "done",
            State::Error => "error",
        }
    }

    pub fn from_raw_value(raw: &str) -> Option<State> {
        [State::Working, State::NeedsInput, State::Done, State::Error]
            .into_iter()
            .find(|state| state.raw_value() == raw)
    }
}

/// Whether an agent still runs in the foreground of its tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Foreground,
    /// Suspended, or another program runs in front of it.
    Background,
    /// Its process exited.
    Gone,
}

/// An answer to a permission prompt from the remote-control page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Response {
    /// Return: the agent's default "Yes".
    Approve,
    /// Escape.
    Deny,
}

impl Response {
    pub fn raw_value(self) -> &'static str {
        match self {
            Response::Approve => "approve",
            Response::Deny => "deny",
        }
    }

    pub fn from_raw_value(raw: &str) -> Option<Response> {
        match raw {
            "approve" => Some(Response::Approve),
            "deny" => Some(Response::Deny),
            _ => None,
        }
    }

    /// The macOS key code and text of the key that answers.
    pub fn key(self) -> (u16, &'static str) {
        match self {
            Response::Approve => (0x24, "\r"),
            Response::Deny => (0x35, "\u{1b}"),
        }
    }
}

/// One agent, by the tab it runs in.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Terminal tab the agent runs in (tabs keep their ID across panes and windows).
    pub tab_id: Id,
    pub agent: String,
    pub state: State,
    pub message: Option<String>,
    pub tool: Option<String>,
    /// The agent's last answer when it finished a turn (from its Stop hook);
    /// what a helper reports back to the agent that started it.
    pub reply: Option<String>,
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    /// Unix seconds.
    pub updated_at: f64,
    /// The user looked at the tab since the agent stopped.
    pub seen: bool,
    /// Waits on a question (`AskUserQuestion`), not a permission prompt:
    /// Return would pick its first option, so it is answered in its tab.
    pub asks_question: bool,
    /// Listed by SessionStart and no turn yet: a new helper still reading
    /// its prompt, not one that finished.
    pub fresh: bool,
    /// The tab's foreground process when the agent last reported: the agent
    /// itself. Tells a nested or new agent apart, and whether it still runs.
    pub pid: Option<i32>,
    /// When the agent's hook last sent a report; an older one that arrives
    /// late is dropped. Boo's own updates carry no stamp.
    pub reported_at: Option<f64>,
    /// Subagents (the Agent tool) started and not yet stopped.
    pub subagents: BTreeSet<String>,
    /// Subagents whose stop arrived. A stop can come before its start, and a
    /// hook can repeat: a known id never counts as running again.
    pub stopped_subagents: BTreeSet<String>,
    /// When the agent ended its turn while background work it started still
    /// ran: listed as working until that work ends.
    pub held_since: Option<f64>,
    /// When a held agent's background work was first seen gone.
    pub background_ended_at: Option<f64>,
    /// Background shells already waited out for `BACKGROUND_LIMIT` (watchers
    /// that never exit): they hold no later turn.
    pub waited_out_shells: BTreeSet<i32>,
    /// When a subagent last started, stopped or used a tool.
    pub subagent_activity_at: Option<f64>,
    /// The user interrupted the turn; cleared by the next event that counts.
    pub interrupted: bool,
}

impl Item {
    pub fn new(tab_id: Id, agent: &str, state: State, updated_at: f64, seen: bool) -> Item {
        Item {
            tab_id,
            agent: agent.to_string(),
            state,
            message: None,
            tool: None,
            reply: None,
            session_id: None,
            cwd: None,
            updated_at,
            seen,
            asks_question: false,
            fresh: false,
            pid: None,
            reported_at: None,
            subagents: BTreeSet::new(),
            stopped_subagents: BTreeSet::new(),
            held_since: None,
            background_ended_at: None,
            waited_out_shells: BTreeSet::new(),
            subagent_activity_at: None,
            interrupted: false,
        }
    }

    /// Waiting for the user and not yet looked at (needs-input always waits).
    pub fn needs_attention(&self) -> bool {
        match self.state {
            State::NeedsInput => true,
            State::Done | State::Error => !self.seen,
            State::Working => false,
        }
    }

    /// Whether the agent is held for its background work.
    pub fn holds_for_background(&self) -> bool {
        self.held_since.is_some()
    }
}

/// A hook event: `name` is `start`, `prompt`, `tool`, `working`,
/// `permission`, `question`, `needs-input`, `stop`, `done`, `error`, `end`,
/// `subagent-start` or `subagent-stop`.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub name: String,
    pub agent: String,
    pub message: Option<String>,
    pub tool: Option<String>,
    pub reply: Option<String>,
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub pid: Option<i32>,
    pub reported_at: Option<f64>,
    pub subagent_id: Option<String>,
}

impl Event {
    /// An event from Claude ("claude") with nothing else set.
    pub fn new(name: &str) -> Event {
        Event {
            name: name.to_string(),
            agent: "claude".to_string(),
            message: None,
            tool: None,
            reply: None,
            session_id: None,
            cwd: None,
            pid: None,
            reported_at: None,
            subagent_id: None,
        }
    }

    pub fn agent(mut self, agent: &str) -> Event {
        self.agent = agent.to_string();
        self
    }

    pub fn message(mut self, message: &str) -> Event {
        self.message = Some(message.to_string());
        self
    }

    pub fn tool(mut self, tool: &str) -> Event {
        self.tool = Some(tool.to_string());
        self
    }

    pub fn reply(mut self, reply: &str) -> Event {
        self.reply = Some(reply.to_string());
        self
    }

    pub fn session(mut self, session_id: &str) -> Event {
        self.session_id = Some(session_id.to_string());
        self
    }

    pub fn cwd(mut self, cwd: &str) -> Event {
        self.cwd = Some(cwd.to_string());
        self
    }

    pub fn pid(mut self, pid: i32) -> Event {
        self.pid = Some(pid);
        self
    }

    pub fn reported_at(mut self, at: f64) -> Event {
        self.reported_at = Some(at);
        self
    }

    pub fn subagent(mut self, id: &str) -> Event {
        self.subagent_id = Some(id.to_string());
        self
    }
}

/// Every agent Boo knows, by tab, plus the orchestrator's own state (kept
/// out of the list). `revision` counts changes: what the app's
/// `agentInboxChanged` notification announces.
#[derive(Debug, Default, Clone)]
pub struct AgentInbox {
    pub items: BTreeMap<Id, Item>,
    /// The orchestrator's agent: not listed, not counted.
    pub orchestrator: Option<Item>,
    revision: u64,
}

impl AgentInbox {
    /// A session reporting from inside a working agent's tab within this
    /// window is a nested one (an agent the agent started), not a new agent.
    pub const NESTED_SESSION_WINDOW: f64 = 1800.0;
    /// How often the app sweeps for closed tabs and exited agents.
    pub const LIVENESS_INTERVAL: f64 = 3.0;
    /// The tool a held agent shows.
    pub const BACKGROUND_TOOL: &'static str = "background tasks";
    /// How often the app checks held agents' background work.
    pub const BACKGROUND_POLL: f64 = 2.0;
    /// How long background work must stay gone before the hold ends.
    pub const BACKGROUND_GRACE: f64 = 15.0;
    /// The longest an agent is held; what still runs then is waited out.
    pub const BACKGROUND_LIMIT: f64 = 600.0;
    /// A subagent quiet this long was interrupted and holds no turn.
    pub const SUBAGENT_QUIET: f64 = 180.0;
    /// Lines of the agent's screen sent to the remote page.
    pub const PREVIEW_LINES: usize = 18;

    pub fn new() -> Self {
        Self::default()
    }

    /// Bumped on every change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self) {
        self.revision += 1;
    }

    /// Waiting items first (questions before finished turns), then newest.
    pub fn sorted_items(&self) -> Vec<&Item> {
        let mut items: Vec<&Item> = self.items.values().collect();
        items.sort_by(|a, b| {
            b.needs_attention()
                .cmp(&a.needs_attention())
                .then_with(|| (b.state == State::NeedsInput).cmp(&(a.state == State::NeedsInput)))
                .then_with(|| b.updated_at.total_cmp(&a.updated_at))
        });
        items
    }

    pub fn attention_count(&self) -> usize {
        self.items.values().filter(|item| item.needs_attention()).count()
    }

    /// The app runs the liveness sweep while this is true.
    pub fn wants_liveness_watch(&self) -> bool {
        !self.items.is_empty()
    }

    /// The app runs `check_background` while this is true.
    pub fn wants_background_watch(&self) -> bool {
        self.items.values().any(Item::holds_for_background)
    }

    /// Whether the agent still runs in the foreground of its tab.
    pub fn presence(&self, tab: Id, host: &dyn AgentHost) -> Presence {
        let Some(item) = self.items.get(&tab) else { return Presence::Foreground };
        // A remote tab has no usable pid: the agent is gone once its shell is
        // back at the prompt, and otherwise it is taken to hold the foreground.
        if item.pid.is_none() && host.is_remote(tab) {
            return if host.at_shell(tab) == Some(true) { Presence::Gone } else { Presence::Foreground };
        }
        let Some(pid) = item.pid else { return Presence::Foreground };
        match host.foreground_pid(tab) {
            Some(current) if current != pid => {
                if host.is_alive(pid) {
                    Presence::Background
                } else {
                    Presence::Gone
                }
            }
            _ => Presence::Foreground,
        }
    }

    /// Applies a hook event; the new state when it needs the user's attention
    /// and was not the state before.
    pub fn apply(&mut self, tab: Id, event: Event, now: f64, host: &dyn AgentHost) -> Option<State> {
        let name = event.name.as_str();
        // Subagent starts and stops only count; they arrive in any order.
        if name == "subagent-start" || name == "subagent-stop" {
            self.track_subagent(event.subagent_id.as_deref(), name == "subagent-start", tab, now);
            return None;
        }
        if event.subagent_id.is_some() {
            if let Some(item) = self.items.get_mut(&tab) {
                item.subagent_activity_at = Some(now);
            }
        }
        if let Some(existing) = self.items.get(&tab) {
            // Hooks run as separate processes and can arrive out of order.
            if let (Some(at), Some(last)) = (event.reported_at, existing.reported_at) {
                if at < last {
                    return None;
                }
            }
            if Self::is_nested_session(existing, name, event.session_id.as_deref(), event.pid, now) {
                return None;
            }
            // A failed turn can still report its end; the error stays until the next prompt.
            if existing.state == State::Error && (name == "stop" || name == "done") {
                return None;
            }
            // A background subagent's tools run after the turn ended.
            if existing.holds_for_background() && event.subagent_id.is_some() && name == "tool" {
                return None;
            }
            // After an interrupt only a new prompt starts work.
            if existing.interrupted && name == "tool" {
                return None;
            }
        }
        if name == "end" {
            self.remove(tab);
            return None;
        }
        if name == "start" {
            // A known agent's /clear or compaction keeps its row; another process
            // with a new session replaces the row of one that quit unreported.
            if let Some(existing) = self.items.get(&tab) {
                if !Self::is_other_agent(existing, event.session_id.as_deref(), event.pid) {
                    return None;
                }
            }
            let mut item = Item::new(tab, &event.agent, State::Done, now, true);
            item.session_id = event.session_id;
            item.pid = event.pid;
            item.reported_at = event.reported_at;
            item.cwd = event.cwd;
            item.fresh = true;
            self.items.insert(tab, item);
            self.changed();
            return None;
        }
        if name == "stop"
            && event.agent == "claude"
            && self.hold_for_background(
                tab,
                event.reply.as_deref(),
                event.session_id.as_deref(),
                event.cwd.as_deref(),
                event.pid,
                event.reported_at,
                now,
                host,
            )
        {
            return None;
        }
        let previous = self.items.get(&tab).map(|item| item.state);
        let pid = event.pid;
        let reported_at = event.reported_at;
        let mut item = Self::updated(self.items.get(&tab).cloned(), tab, event, now)?;
        item.pid = pid.or(item.pid);
        item.reported_at = reported_at.or(item.reported_at);
        let state = item.state;
        let attention = item.needs_attention();
        self.items.insert(tab, item);
        self.changed();
        if attention && Some(state) != previous {
            Some(state)
        } else {
            None
        }
    }

    /// A session start or end from inside a working agent's tab: an agent
    /// that agent started (a reviewer, `claude -p`), not a new one.
    pub fn is_nested_session(
        existing: &Item,
        event: &str,
        session_id: Option<&str>,
        pid: Option<i32>,
        now: f64,
    ) -> bool {
        let (Some(own), Some(session)) = (existing.session_id.as_deref(), session_id) else { return false };
        if session == own {
            return false;
        }
        if Self::is_other_agent(existing, session_id, pid) {
            return false;
        }
        if event == "end" {
            return true;
        }
        existing.state == State::Working && now - existing.updated_at < Self::NESTED_SESSION_WINDOW
    }

    /// Another process with another session: a new agent in the tab.
    pub fn is_other_agent(existing: &Item, session_id: Option<&str>, pid: Option<i32>) -> bool {
        let (Some(session), Some(pid), Some(known)) = (session_id, pid, existing.pid) else { return false };
        if Some(session) == existing.session_id.as_deref() {
            return false;
        }
        pid != known
    }

    /// The orchestrator's own events: kept apart from the list.
    pub fn apply_orchestrator(&mut self, tab: Id, event: Event, now: f64) {
        if event.name == "end" {
            if self.orchestrator.is_none() {
                return;
            }
            self.orchestrator = None;
        } else {
            let event = Event { agent: "claude".to_string(), reply: None, ..event };
            let Some(item) = Self::updated(self.orchestrator.clone(), tab, event, now) else { return };
            self.orchestrator = Some(item);
        }
        self.changed();
    }

    fn updated(existing: Option<Item>, tab: Id, event: Event, now: f64) -> Option<Item> {
        let state = match event.name.as_str() {
            "prompt" | "tool" | "working" => State::Working,
            "permission" | "question" | "needs-input" => State::NeedsInput,
            "stop" | "done" => State::Done,
            "error" => State::Error,
            _ => return None,
        };
        let previous = existing.as_ref().map(|item| item.state);
        let mut item = existing.unwrap_or_else(|| Item::new(tab, &event.agent, state, now, false));
        item.agent = event.agent;
        item.state = state;
        item.fresh = false;
        item.updated_at = now;
        item.interrupted = false;
        item.held_since = None;
        item.background_ended_at = None;
        item.session_id = event.session_id.or(item.session_id);
        item.cwd = event.cwd.or(item.cwd);
        match state {
            State::Working => {
                item.tool = event.tool.or(item.tool);
                item.message = None;
            }
            State::NeedsInput | State::Done | State::Error => {
                // Claude's generic "needs your permission" notice follows a
                // question; keep the question it is about.
                let follows_question =
                    previous == Some(State::NeedsInput) && event.name == "permission" && item.message.is_some();
                if !follows_question {
                    item.message = event.message.clone();
                }
                if state == State::Error {
                    item.message = event.message.map(|message| format!("Stopped: {message}"));
                }
                item.asks_question = event.name == "question" || (follows_question && item.asks_question);
                if Some(state) != previous {
                    item.seen = false;
                }
            }
        }
        // Codex reports a turn end twice; the second may carry no reply.
        if state == State::Done {
            item.reply = event.reply.or(if previous == Some(State::Done) { item.reply } else { None });
        }
        Some(item)
    }

    pub fn mark_seen(&mut self, tab: Id) {
        match self.items.get_mut(&tab) {
            Some(item) if !item.seen => item.seen = true,
            _ => return,
        }
        self.changed();
    }

    /// The user interrupted the turn (Escape, Ctrl-C): the agent sends no Stop
    /// hook, so it shows done and seen, without a notification.
    pub fn interrupted(&mut self, tab: Id, now: f64, host: &dyn AgentHost) {
        let Some(item) = self.items.get_mut(&tab) else { return };
        if item.state != State::Working {
            return;
        }
        item.subagents.clear();
        let agent = item.agent.clone();
        self.apply(tab, Event::new("stop").agent(&agent), now, host);
        if let Some(item) = self.items.get_mut(&tab) {
            item.interrupted = true;
        }
        self.mark_seen(tab);
    }

    /// Forgets every agent and the orchestrator: the agents switch went off.
    pub fn clear(&mut self) {
        if self.items.is_empty() && self.orchestrator.is_none() {
            return;
        }
        self.items.clear();
        self.orchestrator = None;
        self.changed();
    }

    pub fn remove(&mut self, tab: Id) {
        if self.items.remove(&tab).is_some() {
            self.changed();
        }
    }

    /// Drops items whose tab no longer exists.
    pub fn prune(&mut self, host: &dyn AgentHost) {
        let before = self.items.len();
        self.items.retain(|tab, _| host.locate(*tab).is_some());
        if self.items.len() != before {
            self.changed();
        }
    }

    /// Drops items whose tab closed or whose agent process exited without a
    /// SessionEnd. Items with no known process only go with their tab.
    pub fn sweep(&mut self, host: &dyn AgentHost) {
        let before = self.items.len();
        self.items
            .retain(|tab, item| host.locate(*tab).is_some() && item.pid.map(|pid| host.is_alive(pid)).unwrap_or(true));
        if self.items.len() != before {
            self.changed();
        }
    }

    /// Brings the tab forward and marks it seen; false (and the item
    /// dropped) when the tab is gone.
    pub fn jump(&mut self, tab: Id, host: &mut dyn AgentHost) -> bool {
        let Some(location) = host.locate(tab) else {
            self.remove(tab);
            return false;
        };
        host.focus(&location);
        self.mark_seen(tab);
        true
    }

    /// The agent that finished its turn most recently, seen or not.
    pub fn jump_to_last_finished(&mut self, host: &mut dyn AgentHost) -> bool {
        self.prune(host);
        let last = self
            .items
            .values()
            .filter(|item| item.state == State::Done || item.state == State::Error)
            .max_by(|a, b| a.updated_at.total_cmp(&b.updated_at))
            .map(|item| item.tab_id);
        match last {
            Some(tab) => self.jump(tab, host),
            None => false,
        }
    }

    /// Jumps to the first item waiting for the user.
    pub fn jump_to_next_attention(&mut self, host: &mut dyn AgentHost) -> bool {
        self.prune(host);
        let next = self.sorted_items().into_iter().find(|item| item.needs_attention()).map(|item| item.tab_id);
        match next {
            Some(tab) => self.jump(tab, host),
            None => false,
        }
    }

    // MARK: - Socket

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

    /// OSC 7501 (herdr's open agent status protocol): any program in the tab
    /// reports `state` (`working`, `blocked`, `done`, `error`, `idle`), as a
    /// hook would. `idle` is a finished turn already seen: the agent still
    /// runs but wants nothing, so it keeps its row without a badge (herdr
    /// likewise turns done into idle once seen). Unknown states are dropped.
    /// Signals attention like [`handle_socket_event`](Self::handle_socket_event).
    pub fn handle_terminal_status(
        &mut self,
        tab: Id,
        state: &str,
        app: Option<&str>,
        message: Option<&str>,
        host: &mut dyn AgentHost,
    ) {
        if !host.agents_enabled() || host.orchestrator_tab() == Some(tab) {
            return;
        }
        let (name, idle) = match state.trim().to_ascii_lowercase().as_str() {
            "working" => ("working", false),
            "blocked" => ("needs-input", false),
            "done" => ("done", false),
            "error" => ("error", false),
            "idle" => ("done", true),
            _ => return,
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

    // MARK: - Background work

    /// Subagents that started and did not go quiet.
    pub fn has_live_subagents(item: &Item, now: f64) -> bool {
        if item.subagents.is_empty() {
            return false;
        }
        match item.subagent_activity_at {
            Some(last) => now - last < Self::SUBAGENT_QUIET,
            None => true,
        }
    }

    /// Live subagents, or background shells not yet waited out.
    pub fn has_background_work(item: &Item, now: f64, host: &dyn AgentHost) -> bool {
        if Self::has_live_subagents(item, now) {
            return true;
        }
        let Some(pid) = item.pid else { return false };
        host.background_shells(pid).difference(&item.waited_out_shells).next().is_some()
    }

    /// Claude ended its turn while work it started in the background still
    /// runs: it stays listed as working until that ends. True when held.
    #[allow(clippy::too_many_arguments)]
    pub fn hold_for_background(
        &mut self,
        tab: Id,
        reply: Option<&str>,
        session_id: Option<&str>,
        cwd: Option<&str>,
        pid: Option<i32>,
        reported_at: Option<f64>,
        now: f64,
        host: &dyn AgentHost,
    ) -> bool {
        let Some(mut item) = self.items.get(&tab).cloned() else { return false };
        item.pid = pid.or(item.pid);
        // Subagents gone quiet were interrupted: they hold no later turn.
        if !Self::has_live_subagents(&item, now) {
            item.subagents.clear();
            if let Some(stored) = self.items.get_mut(&tab) {
                stored.subagents.clear();
            }
        }
        if !Self::has_background_work(&item, now, host) {
            return false;
        }
        item.held_since = item.held_since.or(Some(now));
        item.state = State::Working;
        item.background_ended_at = None;
        item.tool = Some(Self::BACKGROUND_TOOL.to_string());
        item.message = None;
        item.asks_question = false;
        item.fresh = false;
        item.reply = reply.map(str::to_string).or(item.reply);
        item.updated_at = now;
        item.session_id = session_id.map(str::to_string).or(item.session_id);
        item.cwd = cwd.map(str::to_string).or(item.cwd);
        item.reported_at = reported_at.or(item.reported_at);
        self.items.insert(tab, item);
        self.changed();
        true
    }

    /// Counts a subagent's start or stop.
    pub fn track_subagent(&mut self, id: Option<&str>, started: bool, tab: Id, now: f64) {
        let (Some(id), Some(item)) = (id, self.items.get_mut(&tab)) else { return };
        if started {
            if !item.stopped_subagents.contains(id) {
                item.subagents.insert(id.to_string());
            }
        } else {
            item.subagents.remove(id);
            item.stopped_subagents.insert(id.to_string());
        }
        item.subagent_activity_at = Some(now);
    }

    /// The background timer: ends holds whose work ended `BACKGROUND_GRACE`
    /// ago, or that lasted `BACKGROUND_LIMIT`.
    pub fn check_background(&mut self, now: f64, host: &mut dyn AgentHost) {
        let held: Vec<Item> = self.items.values().filter(|item| item.holds_for_background()).cloned().collect();
        for item in held {
            let tab = item.tab_id;
            if let Some(since) = item.held_since {
                if now - since >= Self::BACKGROUND_LIMIT {
                    // What still runs now is waited out: it holds no later turn.
                    let shells = item.pid.map(|pid| host.background_shells(pid)).unwrap_or_default();
                    if let Some(stored) = self.items.get_mut(&tab) {
                        stored.waited_out_shells.extend(shells);
                        stored.subagents.clear();
                    }
                    self.finish_hold(&item, now, host);
                    continue;
                }
            }
            if Self::has_background_work(&item, now, host) {
                if let Some(stored) = self.items.get_mut(&tab) {
                    stored.background_ended_at = None;
                }
                continue;
            }
            let Some(ended) = item.background_ended_at else {
                if let Some(stored) = self.items.get_mut(&tab) {
                    stored.background_ended_at = Some(now);
                }
                continue;
            };
            if now - ended >= Self::BACKGROUND_GRACE {
                self.finish_hold(&item, now, host);
            }
        }
    }

    fn finish_hold(&mut self, item: &Item, now: f64, host: &mut dyn AgentHost) {
        if let Some(stored) = self.items.get_mut(&item.tab_id) {
            stored.held_since = None;
        }
        let mut event = Event::new("stop").agent(&item.agent);
        event.reply = item.reply.clone();
        if self.apply(item.tab_id, event, now, host).is_some() {
            self.signal_attention(item.tab_id, host);
        }
    }

    // MARK: - Remote control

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

/// Foundation's `capitalized`: each word's first letter uppercased, the rest lowercased.
fn capitalized(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut word_start = true;
    for character in text.chars() {
        if character.is_alphanumeric() {
            if word_start {
                result.extend(character.to_uppercase());
            } else {
                result.extend(character.to_lowercase());
            }
            word_start = false;
        } else {
            result.push(character);
            word_start = true;
        }
    }
    result
}

#[cfg(test)]
#[path = "inbox_tests.rs"]
mod tests;
