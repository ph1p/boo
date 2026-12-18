//! Coding agents in Boo's tabs, without the UI: the inbox of their states
//! (`inbox`), the crew of agents that start and message each other (`crew`),
//! handing terminal text to an agent (`handoff`) and what a Claude Code
//! session did (`timeline`).
//!
//! What the macOS app reads from its windows and terminals comes in through
//! the traits below ([`Terminals`], [`Processes`], [`Windows`], together
//! [`AgentHost`]); the app crate implements them. Tabs are found in the
//! [`Workspace`]s with [`TabLocation::find`].

pub mod board;
pub mod catalog;
pub mod crew;
pub mod handoff;
pub mod inbox;
pub mod kind;
pub mod timeline;

#[cfg(test)]
mod fake;

pub use board::{Board, Boards, Card, CardLine, CardState, LineKind, NewCard, Next};
pub use catalog::{AgentDef, Catalog, CrewDef, Scope};
pub use crew::{AgentCrew, Delivery, Gate, Link, Message, ReportGate};
pub use handoff::Source;
pub use inbox::{AgentInbox, Event, Item, Presence, ProgramReport, ProgramState, Response, State};
pub use kind::{AgentKind, AgentRunState};
pub use timeline::{AgentTimeline, TimelineStore, Usage};

use crate::workspace::Workspace;
use crate::Id;
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// Where a tab is: its workspace, pane and index, with what the agent code
/// reads from it.
#[derive(Debug, Clone, PartialEq)]
pub struct TabLocation {
    pub workspace_id: Id,
    /// `Workspace::display_name`.
    pub workspace_name: String,
    pub workspace_folder: String,
    pub pane_id: Id,
    pub tab_index: usize,
    pub title: String,
    pub working_directory: String,
}

impl TabLocation {
    /// The tab with `tab` as id in any of `workspaces`.
    pub fn find(workspaces: &[Workspace], tab: Id) -> Option<TabLocation> {
        workspaces.iter().find_map(|workspace| {
            workspace.panes().iter().find_map(|(pane_id, pane)| {
                let index = pane.index_of(tab)?;
                let found = &pane.tabs()[index];
                Some(TabLocation {
                    workspace_id: workspace.id,
                    workspace_name: workspace.display_name(),
                    workspace_folder: workspace.folder_path.clone(),
                    pane_id: *pane_id,
                    tab_index: index,
                    title: found.title().to_string(),
                    working_directory: found.working_directory().to_string(),
                })
            })
        })
    }

    /// The active tab of the pane `pane` in any of `workspaces`.
    pub fn active_tab_in(workspaces: &[Workspace], pane: Id) -> Option<Id> {
        workspaces
            .iter()
            .find_map(|workspace| workspace.pane(pane))
            .and_then(|pane| pane.active_tab())
            .map(|tab| tab.id)
    }
}

/// The terminals of tabs.
pub trait Terminals {
    /// The process in the foreground of the tab's terminal.
    fn foreground_pid(&self, tab: Id) -> Option<i32>;
    /// The visible text of the tab's terminal.
    fn read_screen(&self, tab: Id) -> Option<String>;
    /// The last `lines` lines of the tab's terminal.
    fn read_recent(&self, tab: Id, lines: usize) -> Option<String>;
    /// Pastes `text` and submits it like typed input; false when the
    /// terminal is not open.
    fn type_text(&mut self, tab: Id, text: &str) -> bool;
    /// Types the key of a permission answer (Return or Escape, see
    /// [`Response::key`]); false when the terminal is not open.
    fn send_response(&mut self, tab: Id, response: Response) -> bool;
    /// Whether the tab's own shell holds its foreground; None when unknown
    /// (its terminal has not started).
    fn at_shell(&self, tab: Id) -> Option<bool>;
    /// Whether the user typed on the tab's input line and did not send it:
    /// text typed now would join their draft.
    fn has_draft(&self, tab: Id) -> bool {
        let _ = tab;
        false
    }
    /// Whether the tab runs on another machine: its pids name nothing here,
    /// so presence is judged by [`at_shell`](Self::at_shell) alone.
    fn is_remote(&self, tab: Id) -> bool {
        let _ = tab;
        false
    }
}

/// The processes agents run in.
pub trait Processes {
    fn is_alive(&self, pid: i32) -> bool;
    /// Shells the agent `pid` started in the background that still run.
    fn background_shells(&self, pid: i32) -> BTreeSet<i32>;
}

/// The windows tabs are shown in.
pub trait Windows {
    /// The tab in any window, displayed or not.
    fn locate(&self, tab: Id) -> Option<TabLocation>;
    /// The active tab of a pane in any window.
    fn active_tab(&self, pane: Id) -> Option<Id>;
    /// Whether the tab is the one the user looks at.
    fn is_focused(&self, location: &TabLocation) -> bool;
    /// Brings the tab to the front.
    fn focus(&mut self, location: &TabLocation);
    /// Shows that the agent in the tab waits for the user (badge, sound,
    /// notification) with `body` as its text.
    fn signal_attention(&mut self, location: &TabLocation, body: &str);
    /// Closes a helper's tab without asking.
    fn close_tab(&mut self, tab: Id);
}

/// Everything the agent code needs from the app.
pub trait AgentHost: Terminals + Processes + Windows {
    /// The "agents" setting: off, hook events are ignored.
    fn agents_enabled(&self) -> bool {
        true
    }
    /// Unix seconds.
    fn now(&self) -> f64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
    }
}

/// A member Boo is to start for a card ([`Agents::board_work`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardStart {
    pub lead: Id,
    pub card: u32,
    /// The member's name: the card's owner.
    pub owner: String,
    /// The card's agent; None: the lead's.
    pub agent: Option<String>,
    pub model: Option<String>,
    pub prompt: String,
}

/// The inbox and the crew, kept in step: after each change to the inbox the
/// crew sees it (reports to parents, delivers queued messages), as the app's
/// `agentInboxChanged` notification does. Each crew's board of cards sits
/// beside them.
#[derive(Debug, Default)]
pub struct Agents {
    pub inbox: AgentInbox,
    pub crew: AgentCrew,
    pub boards: Boards,
    synced: u64,
}

impl Agents {
    pub fn new() -> Self {
        Self::default()
    }

    /// Socket commands of the inbox and the crew (`agent_event`,
    /// `agent_inbox`, `agent_respond`, `agent_jump`, `agent_send`,
    /// `agent_collected`, `agent_close`, `agent_messages`) and the boards
    /// (`card`); None for others.
    /// `caller` is the tab the command came from.
    pub fn handle_socket_command(
        &mut self,
        cmd: &str,
        json: &Map<String, Value>,
        caller: Option<Id>,
        host: &mut dyn AgentHost,
    ) -> Option<Value> {
        let reply = if cmd == "agent_inbox" {
            Some(self.inbox_rows(host))
        } else if cmd == "card" {
            Some(self.card_command(json, caller, host))
        } else {
            match self.inbox.handle_socket_command(cmd, json, host) {
                Some(reply) => Some(reply),
                None => self.crew.handle_socket_command(cmd, json, caller, &mut self.inbox, host),
            }
        };
        self.sync(host);
        reply
    }

    /// `agent_inbox`: every agent, waiting ones first, with its crew fields.
    fn inbox_rows(&mut self, host: &mut dyn AgentHost) -> Value {
        self.inbox.prune(host);
        let rows: Vec<Value> = self
            .inbox
            .sorted_items()
            .into_iter()
            .map(|item| {
                let mut row = AgentInbox::serialize(item);
                for (key, value) in self.crew.fields(item.tab_id, &self.inbox, &*host) {
                    row.insert(key, value);
                }
                Value::Object(row)
            })
            .collect();
        let leads: Vec<Id> = self.boards.iter().map(|board| board.lead).collect();
        let boards: Vec<Value> = leads.into_iter().filter_map(|lead| self.board_json(lead, host)).collect();
        serde_json::json!({ "ok": true, "attention": self.inbox.attention_count(), "items": rows, "boards": boards })
    }

    /// The socket command `card` (see [`Boards::handle_command`]), on the
    /// board of the caller's crew.
    fn card_command(&mut self, json: &Map<String, Value>, caller: Option<Id>, host: &mut dyn AgentHost) -> Value {
        let Some(caller) = caller else {
            return serde_json::json!({ "ok": false, "error": "run this inside a Boo terminal" });
        };
        let lead = self.crew.root(caller);
        let lead_label = self.crew.label(lead, &self.inbox, &*host);
        let crew = &self.crew;
        let handle = |tab: Id| crew.known_handle(tab).unwrap_or_default();
        self.boards.handle_command(json, lead, caller, &lead_label, &handle)
    }

    /// A board as the UI reads it, with its lead named.
    fn board_json(&mut self, lead: Id, host: &dyn AgentHost) -> Option<Value> {
        let lead_label = self.crew.label(lead, &self.inbox, host);
        let crew = &self.crew;
        let handle = |tab: Id| crew.known_handle(tab).unwrap_or_default();
        Some(self.boards.get(lead)?.to_json(&lead_label, &handle))
    }

    /// Runs the crew over every inbox change since the last sync. A delivery
    /// changes the inbox again (the receiver works), so this loops until the
    /// inbox is still.
    pub fn sync(&mut self, host: &mut dyn AgentHost) {
        for _ in 0..16 {
            if self.inbox.revision() == self.synced {
                return;
            }
            self.synced = self.inbox.revision();
            self.crew.inbox_changed(&mut self.inbox, host, &mut self.boards);
        }
    }

    /// The liveness timer (`AgentInbox::LIVENESS_INTERVAL`, while
    /// `wants_liveness_watch`): drops agents whose tab or process is gone.
    pub fn sweep(&mut self, host: &mut dyn AgentHost) {
        self.inbox.sweep(host);
        self.sync(host);
        self.crew.report_quiet(&mut self.inbox, host, &mut self.boards);
        // Messages held back by a draft go once it is sent or cleared.
        self.crew.flush_all(&mut self.inbox, host);
        self.sync(host);
    }

    /// The background timer (`AgentInbox::BACKGROUND_POLL`, while
    /// `wants_background_watch`).
    pub fn check_background(&mut self, now: f64, host: &mut dyn AgentHost) {
        self.inbox.check_background(now, host);
        self.sync(host);
    }

    /// The start timer (`AgentCrew::START_CHECK_INTERVAL`, while
    /// `wants_start_watch`).
    /// Moves the boards on: a ready card goes to its owner's idle member as
    /// a message, and a finished board closes its members. Returns the
    /// members to start; the app opens them and calls [`Self::card_started`].
    pub fn board_work(&mut self, host: &mut dyn AgentHost) -> Vec<CardStart> {
        let mut starts = Vec::new();
        let mut hands = Vec::new();
        let mut finished = Vec::new();
        for board in self.boards.iter() {
            let lead = board.lead;
            let (crew, inbox) = (&self.crew, &self.inbox);
            let alive = |tab: Id| crew.is_running(tab, inbox);
            let member_for = |owner: &str| crew.member_named(lead, owner).filter(|tab| alive(*tab));
            for next in board.next(&member_for, &alive) {
                match next {
                    Next::Hand { card, member } => hands.push((lead, card, member)),
                    Next::Start { card } => {
                        let Some(found) = board.card(card) else { continue };
                        starts.push(CardStart {
                            lead,
                            card,
                            owner: found.owner.clone().unwrap_or_default(),
                            agent: found.agent.clone(),
                            model: found.model.clone(),
                            prompt: board.brief(card).unwrap_or_default(),
                        });
                    }
                }
            }
            let members = board.finished_members();
            if !members.is_empty() {
                finished.push((lead, members));
            }
        }
        for (lead, card, member) in hands {
            let brief = self.boards.get(lead).and_then(|board| board.brief(card)).unwrap_or_default();
            if self.boards.change(lead, |board| board.take(card, member)).is_some_and(|taken| taken.is_ok()) {
                self.crew.send(member, Some(lead), &brief, None, &mut self.inbox, host);
            }
        }
        for (lead, members) in finished {
            for member in members {
                self.crew.close_helper(member, lead, &self.inbox, host);
            }
            self.boards.change(lead, |board| board.cards.iter_mut().for_each(|card| card.member = None));
        }
        self.sync(host);
        starts
    }

    /// A member started for a card ([`Self::board_work`]): it holds the card,
    /// or the card is blocked with why it could not start.
    pub fn card_started(&mut self, lead: Id, card: u32, started: Result<Id, String>) {
        self.boards.change(lead, |board| match started {
            Ok(member) => board.take(card, member),
            Err(error) => board.block(card, lead, format!("Boo could not start its member: {error}")),
        });
    }

    pub fn check_starts(&mut self, host: &mut dyn AgentHost) {
        self.crew.check_starts(&mut self.inbox, host, &mut self.boards);
        self.sync(host);
    }

    /// The user interrupted the agent's turn (Escape or Ctrl-C in its tab).
    pub fn interrupted(&mut self, tab: Id, host: &mut dyn AgentHost) {
        let now = host.now();
        self.inbox.interrupted(tab, now, host);
        self.sync(host);
    }

    /// A tab closed.
    pub fn tab_closed(&mut self, tab: Id, host: &mut dyn AgentHost) {
        self.inbox.remove(tab);
        self.sync(host);
        self.crew.tab_closed(tab, host);
        self.boards.tab_closed(tab);
    }

    /// `child` was started by `parent` (`new_agent_task`, `boo run`) as `name`.
    pub fn link(&mut self, child: Id, parent: Id, name: &str) {
        self.crew.link(child, parent, name, &self.inbox);
    }

    /// Sends `text` to `to` from `from` (None: the user), now or once it
    /// finishes its turn.
    pub fn send(&mut self, to: Id, from: Option<Id>, text: &str, host: &mut dyn AgentHost) -> Delivery {
        let delivery = self.crew.send(to, from, text, None, &mut self.inbox, host);
        self.sync(host);
        delivery
    }
}

/// A tab id from a JSON string: a hyphenated UUID, either case.
pub(crate) fn json_id(value: Option<&Value>) -> Option<Id> {
    value.and_then(Value::as_str).and_then(parse_id)
}

/// A hyphenated UUID like Foundation's `UUID(uuidString:)` takes.
pub(crate) fn parse_id(text: &str) -> Option<Id> {
    if text.len() != 36 {
        return None;
    }
    text.parse().ok()
}

/// A non-empty JSON string.
pub(crate) fn non_empty(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_string)
}
