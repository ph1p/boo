//! Coding agents' states, reported by their hooks over the socket
//! (`agent_event`): which one works, waits for the user, or finished.
//! Answering agents from the remote-control page is at the end
//! (`remote_items`, `respond`).

mod background;
mod item;
mod socket;

pub use item::*;

use super::AgentHost;
use crate::Id;
use std::collections::BTreeMap;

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
