//! An inbox item and the hook event that updates it.

use crate::Id;
use std::collections::BTreeSet;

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
    /// When this agent session was first reported (Unix seconds): its runtime
    /// counts from here, not from the last state change.
    pub started_at: f64,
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
            started_at: updated_at,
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

/// What a program says it is doing (OSC 7501).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramState {
    Idle,
    Done,
    Working,
    Error,
    Blocked,
}

/// A program's status (OSC 7501).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramReport<'a> {
    pub state: ProgramState,
    pub app: Option<&'a str>,
    pub message: Option<&'a str>,
    /// Blocked on something only the user can answer in the tab (a
    /// question, a trust dialog whose default is No): approve refuses.
    pub question: bool,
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
