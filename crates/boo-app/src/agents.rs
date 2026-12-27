//! Coding agents in the app's tabs: [`boo_core::agents::Agents`] over the
//! model and the frontend. The `agent_*` socket commands go through
//! [`AgentRuntime::dispatch`]; [`AgentRuntime::tick`] runs the liveness,
//! background and start timers and feeds terminal reports back into tabs.

use crate::control;
use crate::events::Events;
use crate::frontend::{Frontend, TerminalEvent};
use crate::state::AppState;
use crate::status;
use boo_core::agents::kind::AgentKind;
use boo_core::agents::{
    handoff, AgentCrew, AgentHost, AgentInbox, Agents, Processes, ProgramReport, ProgramState, Response, State,
    TabLocation, Terminals, TimelineStore, Windows,
};
use boo_core::orchestrator_events::EventLog;
use boo_core::session::SessionCrewLink;
use boo_core::settings::{AgentRecoveryMode, ProgramResumeMode};
use boo_core::Id;
use boo_ipc::server::{error_reply, ok_reply};
use boo_ipc::{Message, MessageExt};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

/// The socket commands [`Agents::handle_socket_command`] answers.
pub const AGENT_COMMANDS: &[&str] = &[
    "agent_event",
    "agent_inbox",
    "agent_respond",
    "agent_jump",
    "agent_send",
    "agent_collected",
    "agent_close",
    "agent_messages",
    "card",
];

/// Send to Agent: see [`AgentRuntime::handoff`].
pub const HANDOFF: &str = "agent_handoff";

/// The agents Send to Agent can reach, for a menu: see [`AgentRuntime::handoff_targets`].
pub const HANDOFF_TARGETS: &str = "agent_handoff_targets";

/// The agents of the app and what the timers and events need between calls.
pub struct AgentRuntime {
    pub(crate) agents: Agents,
    /// What happened to agents, for `wait_for_events`.
    pub(crate) log: EventLog,
    /// Tabs `new_agent_task` opened: their events carry `owned: true`.
    pub(crate) owned: HashSet<Id>,
    /// Parsed transcripts for `agent_timeline`, read on from where they ended.
    pub(crate) timelines: TimelineStore,
    /// Each agent's state at the last `agent_state_changed` round.
    last_states: HashMap<Id, State>,
    /// Every tab at the last check, to see which closed.
    known_tabs: HashSet<Id>,
    last_liveness: Instant,
    last_background: Instant,
    last_start: Instant,
    /// The board revision last handed to the session.
    boards_saved: u64,
    /// Restored agents whose resume command waits for their tab to show and
    /// its shell to be ready.
    resuming: Vec<PendingResume>,
    /// Restored agents that have not reported yet: kept in the saved session.
    carried: HashMap<Id, Value>,
}

/// The tab a handoff comes from: `tab_id`, else the caller.
fn handoff_source(host: &Host<'_>, message: &Message) -> Option<Id> {
    message.str("tab_id").and_then(|raw| raw.parse::<Id>().ok()).or_else(|| host.caller(message))
}

/// How long a restored tab's shell is the foreground before its resume
/// command is typed: time to draw the first prompt.
const RESUME_SETTLE: Duration = Duration::from_millis(500);

/// How long a shown tab's resume waits for its shell before it is dropped.
const RESUME_GIVE_UP: Duration = Duration::from_secs(60);

/// A restored agent's resume command, waiting for its tab's shell.
struct PendingResume {
    tab: Id,
    command: String,
    queued: Instant,
    /// When the shell was first seen in the foreground.
    ready_at: Option<Instant>,
}

impl AgentRuntime {
    pub fn new(state: &AppState) -> Self {
        let now = Instant::now();
        Self {
            agents: Agents::new(),
            log: EventLog::new(),
            owned: HashSet::new(),
            timelines: TimelineStore::default(),
            last_states: HashMap::new(),
            known_tabs: state.tab_ids().into_iter().collect(),
            last_liveness: now,
            last_background: now,
            last_start: now,
            boards_saved: 0,
            resuming: Vec::new(),
            carried: HashMap::new(),
        }
    }

    pub fn agents(&self) -> &Agents {
        &self.agents
    }

    /// Answers an `agent_*` command; None for other commands. Handles like
    /// `t3` and `parent` in `tab_id` (or `to` for `agent_send`) resolve
    /// first.
    pub fn dispatch(
        &mut self,
        state: &mut AppState,
        frontend: &mut dyn Frontend,
        events: &Events,
        cmd: &str,
        message: &Message,
    ) -> Option<Message> {
        if cmd == HANDOFF {
            let mut host = Host { state: &mut *state, frontend: &mut *frontend, events };
            return Some(self.handoff(&mut host, message));
        }
        if cmd == HANDOFF_TARGETS {
            let mut host = Host { state: &mut *state, frontend: &mut *frontend, events };
            return Some(self.handoff_targets(&mut host, message));
        }
        if !AGENT_COMMANDS.contains(&cmd) {
            return None;
        }
        let mut json = message.clone();
        if cmd == "agent_send" && !json.contains_key("tab_id") {
            if let Some(to) = json.get("to").cloned() {
                json.insert("tab_id".into(), to);
            }
        }
        let mut host = Host { state: &mut *state, frontend: &mut *frontend, events };
        let caller = host.caller(&json);
        if let Err(reply) = self.resolve_tab_id(&mut json, caller) {
            return Some(reply);
        }
        let reply = self.agents.handle_socket_command(cmd, &json, caller, &mut host)?;
        Some(match reply {
            Value::Object(map) => map,
            other => {
                let mut map = ok_reply();
                map.insert("result".into(), other);
                map
            }
        })
    }

    /// Replaces a handle like `t3` or `parent` in `json`'s `tab_id` with
    /// the tab id; the error reply names a handle no agent has.
    fn resolve_tab_id(&self, json: &mut Message, caller: Option<Id>) -> Result<(), Message> {
        let Some(reference) = json.str("tab_id").map(str::to_string) else {
            return Ok(());
        };
        if reference.parse::<Id>().is_ok() {
            return Ok(());
        }
        let Some(tab) = self.agents.crew.resolve(&reference, caller) else {
            return Err(error_reply(format!("no agent {reference} (list_agents shows handles)")));
        };
        json.insert("tab_id".into(), json!(tab.to_string()));
        Ok(())
    }

    /// `message` with a handle in `tab_id` resolved, for a command outside
    /// the agent ones that takes a tab (`get_screen`). `Ok(None)`: nothing
    /// to resolve.
    pub fn with_tab_resolved(
        &self,
        state: &mut AppState,
        frontend: &mut dyn Frontend,
        events: &Events,
        message: &Message,
    ) -> Result<Option<Message>, Message> {
        match message.str("tab_id") {
            Some(reference) if reference.parse::<Id>().is_err() => {}
            _ => return Ok(None),
        }
        let host = Host { state, frontend, events };
        let caller = host.caller(message);
        let mut json = message.clone();
        self.resolve_tab_id(&mut json, caller)?;
        Ok(Some(json))
    }

    /// `agent_handoff_targets {tab_id?}`: the agents `agent_handoff` can send
    /// to from `tab_id`, in its order (nearest first), as `targets: [{tab_id,
    /// label}]`. `source_known`: `tab_id` is an open tab (the quick terminal
    /// is not one).
    fn handoff_targets(&mut self, host: &mut Host<'_>, message: &Message) -> Message {
        let source_tab = handoff_source(host, message);
        let targets: Vec<Value> = handoff::targets(source_tab, &self.agents.inbox, host)
            .into_iter()
            .map(|item| json!({"tab_id": item.tab_id.to_string(), "label": handoff::label(item, host)}))
            .collect();
        let mut reply = ok_reply();
        reply.insert("source_known".into(), json!(source_tab.is_some_and(|tab| host.locate(tab).is_some())));
        reply.insert("targets".into(), json!(targets));
        reply
    }

    /// `agent_handoff {text, command?, exit_code?, cwd?, tab_id?, to?}`: Send to
    /// Agent. Brings the nearest coding agent (other than `tab_id`, the
    /// source tab; or `to`, one of the `agent_handoff_targets`) forward and pastes `text` into its prompt as a fenced
    /// block, without submitting. `command` set: `text` is that command's
    /// output (`exit_code` absent while it runs); else a selection.
    fn handoff(&mut self, host: &mut Host<'_>, message: &Message) -> Message {
        let Some(text) = message.str("text").filter(|text| !text.trim().is_empty()) else {
            return error_reply("nothing to send: select text or run a command first");
        };
        let source_tab = handoff_source(host, message);
        let source = match message.str("command") {
            Some(command) => handoff::Source::Output {
                command: command.to_string(),
                exit_code: message.get("exit_code").and_then(Value::as_i64).map(|code| code as i32),
            },
            None => handoff::Source::Selection,
        };
        let candidates: Vec<Id> =
            handoff::targets(source_tab, &self.agents.inbox, host).into_iter().map(|item| item.tab_id).collect();
        let target = match message.str("to") {
            Some(raw) => match raw.parse::<Id>().ok().filter(|to| candidates.contains(to)) {
                Some(to) => to,
                None => return error_reply("that agent cannot receive this (agent_handoff_targets lists them)"),
            },
            None => match candidates.first() {
                Some(first) => *first,
                None => return error_reply("no coding agent to send to"),
            },
        };
        let label = self.agents.inbox.items.get(&target).map(|item| handoff::label(item, host)).unwrap_or_default();
        let cwd = message.str("cwd").filter(|cwd| !cwd.is_empty());
        let composed = handoff::compose(text, &source, cwd, host.state.settings.redact_secrets());
        if !self.agents.inbox.jump(target, host) {
            return error_reply("no coding agent to send to");
        }
        if !host.frontend.paste(target, &composed) {
            return error_reply("the agent's terminal is gone");
        }
        let mut reply = ok_reply();
        reply.insert("tab_id".into(), json!(target.to_string()));
        reply.insert("to".into(), json!(label));
        reply
    }

    /// Feeds terminal reports into the tabs and runs the agent timers that
    /// are due, then [`settle`](Self::settle)s. True when a terminal reported
    /// something or a tab closed, so a UI knows to redraw.
    pub fn tick(&mut self, state: &mut AppState, frontend: &mut dyn Frontend, events: &Events) -> bool {
        crate::program_resume::set_mode(state.settings.program_resume());
        self.queue_resumes(state);
        for (tab, parent, name) in state.take_pending_links() {
            self.owned.insert(tab);
            self.agents.crew.relink(tab, parent, &name);
        }
        if let Some(boards) = state.take_pending_boards() {
            self.agents.boards.restore(&boards, &|tab| Some(tab));
        }
        let reports = frontend.poll();
        let reported = !reports.is_empty();
        let mut resumes_changed = false;
        for event in reports {
            match event {
                TerminalEvent::Title { tab, title } => {
                    state.recheck_remote_session(tab, &*frontend, events);
                    state.report_title(tab, &title, events);
                }
                TerminalEvent::Cwd { tab, path } => {
                    state.recheck_remote_session(tab, &*frontend, events);
                    state.report_cwd(tab, &path, events);
                }
                TerminalEvent::TitleReset { tab } => {
                    state.reset_title(tab, events);
                }
                TerminalEvent::CommandStarted { tab, command } => {
                    state.report_command_started(tab, command, events);
                }
                TerminalEvent::CommandEnded { tab, exit_code } => {
                    state.report_command_ended(tab, exit_code, events);
                }
                // Only a GUI keeps the clipboard; its frontend takes these out of `poll`.
                TerminalEvent::Clipboard { .. } => {}
                // Without a GUI nobody can allow a read: the program gets an empty clipboard.
                TerminalEvent::ClipboardRead { tab } => frontend.answer_clipboard_read(tab, None),
                TerminalEvent::ProgramStatus { tab, status } => {
                    let mut host = Host { state: &mut *state, frontend: &mut *frontend, events };
                    let report = status.as_ref().map(program_report);
                    self.agents.inbox.handle_program_status(tab, report, &mut host);
                    self.agents.sync(&mut host);
                }
                TerminalEvent::ProgramResumeChanged { .. } => resumes_changed = true,
                TerminalEvent::Exited { tab } => {
                    frontend.close_terminal(tab);
                    if state.tab_ids() == [tab] && frontend.last_tab_exited(tab) {
                        continue;
                    }
                    state.shell_exited(tab);
                }
            }
        }
        resumes_changed |= frontend.resume_shown(&|tab| state.is_tab_shown(tab));
        // One save however many records changed in this poll.
        if resumes_changed {
            if let Err(error) = state.save() {
                eprintln!("boo: could not save the session: {error}");
            }
        }
        let now = Instant::now();
        let mut host = Host { state: &mut *state, frontend: &mut *frontend, events };
        if self.agents.inbox.wants_liveness_watch() && due(&mut self.last_liveness, now, AgentInbox::LIVENESS_INTERVAL)
        {
            self.agents.sweep(&mut host);
        }
        if self.agents.inbox.wants_background_watch()
            && due(&mut self.last_background, now, AgentInbox::BACKGROUND_POLL)
        {
            let unix = host.now();
            self.agents.check_background(unix, &mut host);
        }
        if self.agents.crew.wants_start_watch() && due(&mut self.last_start, now, AgentCrew::START_CHECK_INTERVAL) {
            self.agents.check_starts(&mut host);
        }
        self.type_resumes(state, frontend, events, now);
        crate::tasks::start_card_members(self, state, frontend, events);
        self.sync_sessions(state);
        self.settle(state, frontend, events) || reported
    }

    /// Takes the agents the loaded session had running and, unless Agent
    /// recovery is off, queues each one's resume command for its tab (`ask`
    /// resumes too: there is no prompt yet).
    fn queue_resumes(&mut self, state: &mut AppState) {
        let pending = state.take_pending_resumes();
        if pending.is_empty() || state.settings.agent_recovery() == AgentRecoveryMode::Off {
            return;
        }
        let queued = Instant::now();
        for (agent, tab) in pending {
            let kind = agent.get("kind").and_then(Value::as_str);
            let session = agent.get("sessionID").and_then(Value::as_str);
            let command = kind
                .and_then(|kind| AgentKind::infer(kind, Some(kind)))
                .zip(session)
                .and_then(|(kind, session)| kind.resume_command(session));
            self.carried.insert(tab, agent);
            // The program resumes itself through OSC 7577 there.
            if crate::pty::has_resume_record(tab) && crate::program_resume::mode() != ProgramResumeMode::Off {
                continue;
            }
            if let Some(command) = command {
                self.resuming.push(PendingResume { tab, command, queued, ready_at: None });
            }
        }
    }

    /// Types each queued resume command once its tab is shown and its shell is the foreground
    /// and has its line editor up, or has had [`RESUME_SETTLE`] to draw its prompt; gives up after
    /// [`RESUME_GIVE_UP`] or when the tab closed.
    fn type_resumes(&mut self, state: &mut AppState, frontend: &mut dyn Frontend, events: &Events, now: Instant) {
        if self.resuming.is_empty() {
            return;
        }
        let mut host = Host { state: &mut *state, frontend: &mut *frontend, events };
        self.resuming.retain_mut(|resume| {
            if host.locate(resume.tab).is_none() {
                return false;
            }
            // Only the tab on screen resumes: one in a background tab or
            // another workspace waits, however long, until it is shown.
            if !host.state.is_tab_shown(resume.tab) {
                resume.queued = now;
                resume.ready_at = None;
                return true;
            }
            if now.duration_since(resume.queued) > RESUME_GIVE_UP {
                return false;
            }
            if host.at_shell(resume.tab) != Some(true) {
                return true;
            }
            // Echo off means the line editor runs: typed now, the command
            // shows once. Until then, or where echo is unknown, the shell
            // gets RESUME_SETTLE to draw its prompt.
            let ready = *resume.ready_at.get_or_insert(now);
            // The cheap clock goes first: echoes() can be a daemon round trip.
            if now.duration_since(ready) < RESUME_SETTLE && host.frontend.echoes(resume.tab) != Some(false) {
                return true;
            }
            !host.type_text(resume.tab, &resume.command)
        });
    }

    /// Hands the model each agent's session id for the next save.
    fn sync_sessions(&mut self, state: &mut AppState) {
        let mut sessions: HashMap<Id, Value> = self
            .agents
            .inbox
            .items
            .values()
            .filter_map(|item| {
                let id = item.session_id.as_ref()?;
                Some((item.tab_id, json!({"kind": item.agent, "sessionID": id})))
            })
            .collect();
        // A resumed agent counts until it reports itself, or its tab is gone.
        self.carried.retain(|tab, agent| {
            if sessions.contains_key(tab) || state.locate_tab(*tab).is_none() {
                return false;
            }
            sessions.insert(*tab, agent.clone());
            true
        });
        state.set_agent_sessions(sessions);
        let links = self.agents.crew.links().iter();
        state.set_crew_links(
            links.map(|(tab, link)| (*tab, SessionCrewLink { parent: link.parent, name: link.name.clone() })).collect(),
        );
        if self.agents.boards.revision() != self.boards_saved {
            self.boards_saved = self.agents.boards.revision();
            state.set_boards(self.agents.boards.to_session());
        }
    }

    /// After a change: tells the agents about closed tabs (which can close
    /// their helpers' tabs), starts and stops terminals, and emits
    /// `agent_state_changed` for each agent whose state changed.
    /// True when a tab closed.
    pub fn settle(&mut self, state: &mut AppState, frontend: &mut dyn Frontend, events: &Events) -> bool {
        let mut closed = false;
        for _ in 0..8 {
            let current: HashSet<Id> = state.tab_ids().into_iter().collect();
            let gone: Vec<Id> = self.known_tabs.difference(&current).copied().collect();
            self.known_tabs = current;
            if gone.is_empty() {
                break;
            }
            closed = true;
            let mut host = Host { state: &mut *state, frontend: &mut *frontend, events };
            for tab in gone {
                let owned = self.owned.remove(&tab);
                self.log.post("pane_closed", event_data(json!({"tab_id": tab.to_string(), "owned": owned})));
                self.agents.tab_closed(tab, &mut host);
            }
        }
        control::sync_terminals(state, frontend);
        self.emit_state_changes(events);
        closed
    }

    /// An inbox change: `state_changed` into the
    /// event log and `agent_state_changed` to subscribers, plus
    /// `task_finished` for an owned agent that stopped: one started by
    /// `new_agent_task`.
    fn emit_state_changes(&mut self, events: &Events) {
        let mut items = self.agents.inbox.sorted_items();
        items.sort_by(|a, b| a.updated_at.total_cmp(&b.updated_at));
        for item in &items {
            let previous = self.last_states.get(&item.tab_id).copied();
            if previous == Some(item.state) {
                continue;
            }
            let mut data = Message::new();
            data.insert("tab_id".into(), json!(item.tab_id.to_string()));
            data.insert("agent".into(), json!(item.agent));
            data.insert("state".into(), json!(item.state.raw_value()));
            data.insert("previous".into(), json!(previous.map(State::raw_value)));
            let owned = self.owned.contains(&item.tab_id);
            data.insert("owned".into(), json!(owned));
            data.insert("updated_at".into(), json!(item.updated_at));
            if let Some(message) = &item.message {
                data.insert("message".into(), json!(message));
            }
            if let Some(tool) = &item.tool {
                data.insert("tool".into(), json!(tool));
            }
            self.log.post("state_changed", data.clone());
            events.emit("agent_state_changed", data);
            // A session that just started (first seen done) has not finished anything.
            if owned && (item.state == State::Done && previous.is_some() || item.state == State::Error) {
                let finished = json!({"tab_id": item.tab_id.to_string(), "state": item.state.raw_value()});
                self.log.post("task_finished", event_data(finished));
            }
        }
        let current: HashMap<Id, State> = items.iter().map(|item| (item.tab_id, item.state)).collect();
        let mut ended: Vec<(&Id, &State)> =
            self.last_states.iter().filter(|(tab, _)| !current.contains_key(tab)).collect();
        ended.sort_by_key(|(tab, _)| **tab);
        for (tab, previous) in ended {
            let mut data = Message::new();
            data.insert("tab_id".into(), json!(tab.to_string()));
            data.insert("state".into(), json!("ended"));
            data.insert("previous".into(), json!(previous.raw_value()));
            self.log.post("state_changed", data.clone());
            events.emit("agent_state_changed", data);
        }
        self.last_states = current;
    }
}

/// The object in `value` as event data.
pub(crate) fn event_data(value: Value) -> Message {
    match value {
        Value::Object(map) => map,
        _ => Message::new(),
    }
}

/// True (and restarts the timer) when `interval` seconds passed since `last`.
fn due(last: &mut Instant, now: Instant, interval: f64) -> bool {
    if now.duration_since(*last) < Duration::from_secs_f64(interval) {
        return false;
    }
    *last = now;
    true
}

/// [`AgentHost`] over the model and the frontend for one call.
pub(crate) struct Host<'a> {
    pub(crate) state: &'a mut AppState,
    pub(crate) frontend: &'a mut dyn Frontend,
    pub(crate) events: &'a Events,
}

impl Host<'_> {
    /// The tab a command came from: its `token`'s tab, else the active tab
    /// of its `pane_id`, else the active tab of the active pane.
    pub(crate) fn caller(&self, json: &Message) -> Option<Id> {
        if let Some(tab) = json.str("token").and_then(|token| self.frontend.tab_for_token(token)) {
            return Some(tab);
        }
        if let Some(pane) = json.str("pane_id").and_then(|raw| raw.parse::<Id>().ok()) {
            return self.active_tab(pane);
        }
        let workspace = self.state.active_workspace()?;
        workspace.pane(workspace.active_pane_id())?.active_tab().map(|tab| tab.id)
    }
}

impl Terminals for Host<'_> {
    fn foreground_pid(&self, tab: Id) -> Option<i32> {
        if let Some(pid) = self.frontend.foreground_pid(tab) {
            return Some(pid);
        }
        let location = self.state.locate_tab(tab)?;
        let workspace = &self.state.windows[location.window].workspaces[location.workspace];
        workspace.pane(location.pane)?.tabs().get(location.tab_index)?.state.foreground_process_pid
    }

    fn read_screen(&self, tab: Id) -> Option<String> {
        self.frontend.read_screen(tab, None)
    }

    fn read_recent(&self, tab: Id, lines: usize) -> Option<String> {
        self.frontend.read_screen(tab, Some(lines))
    }

    fn type_text(&mut self, tab: Id, text: &str) -> bool {
        self.frontend.send_text(tab, text, true)
    }

    fn send_response(&mut self, tab: Id, response: Response) -> bool {
        self.frontend.send_text(tab, response.key().1, false)
    }

    fn at_shell(&self, tab: Id) -> Option<bool> {
        self.frontend.at_shell(tab)
    }

    fn is_remote(&self, tab: Id) -> bool {
        self.frontend.is_remote(tab)
    }

    fn has_draft(&self, tab: Id) -> bool {
        self.frontend.has_draft(tab)
    }
}

impl Processes for Host<'_> {
    fn is_alive(&self, pid: i32) -> bool {
        status::is_alive(pid)
    }

    /// Not tracked yet: a held agent ends its hold on the background timer.
    fn background_shells(&self, _pid: i32) -> BTreeSet<i32> {
        BTreeSet::new()
    }
}

impl Windows for Host<'_> {
    fn locate(&self, tab: Id) -> Option<TabLocation> {
        self.state.windows.iter().find_map(|window| TabLocation::find(&window.workspaces, tab))
    }

    fn active_tab(&self, pane: Id) -> Option<Id> {
        self.state.windows.iter().find_map(|window| TabLocation::active_tab_in(&window.workspaces, pane))
    }

    fn is_focused(&self, location: &TabLocation) -> bool {
        let Some(workspace) = self.state.active_workspace() else { return false };
        workspace.id == location.workspace_id
            && workspace.active_pane_id() == location.pane_id
            && workspace.pane(location.pane_id).and_then(|pane| pane.active_tab_index()) == Some(location.tab_index)
    }

    fn focus(&mut self, location: &TabLocation) {
        let found = self.state.windows.iter().enumerate().find_map(|(window, entry)| {
            entry.workspaces.iter().position(|workspace| workspace.id == location.workspace_id).map(|w| (window, w))
        });
        let Some((window_index, workspace_index)) = found else { return };
        self.state.active_window = window_index;
        let window = &mut self.state.windows[window_index];
        if window.active_workspace != Some(workspace_index) {
            window.active_workspace = Some(workspace_index);
            self.events.workspace_switched(location.workspace_id);
        }
        let workspace = &mut window.workspaces[workspace_index];
        workspace.raise_floating(location.pane_id);
        if workspace.active_pane_id() != location.pane_id {
            workspace.set_active_pane_id(location.pane_id);
            self.events.focus_changed(location.pane_id);
        }
        if let Some(pane) = workspace.pane_mut(location.pane_id) {
            pane.set_active_tab(location.tab_index);
        }
    }

    /// No badges or notifications without a UI.
    fn signal_attention(&mut self, _location: &TabLocation, _body: &str) {}

    fn close_tab(&mut self, tab: Id) {
        self.frontend.close_terminal(tab);
        self.state.close_tab(tab);
    }
}

impl AgentHost for Host<'_> {
    fn agents_enabled(&self) -> bool {
        self.state.settings.agents_enabled()
    }
}

/// What the inbox needs of an OSC 7501 status: blocked without a message
/// says what it waits for.
fn program_report(status: &boo_term::ProgramStatus) -> ProgramReport<'_> {
    let waits_for = match status.kind {
        Some(boo_term::BlockedKind::Permission) => Some("Needs permission"),
        Some(boo_term::BlockedKind::Question) => Some("Has a question"),
        Some(boo_term::BlockedKind::Auth) => Some("Needs to sign in"),
        None => None,
    };
    let state = match status.state {
        boo_term::ProgramState::Idle => ProgramState::Idle,
        boo_term::ProgramState::Done => ProgramState::Done,
        boo_term::ProgramState::Working => ProgramState::Working,
        boo_term::ProgramState::Error => ProgramState::Error,
        boo_term::ProgramState::Blocked => ProgramState::Blocked,
    };
    let message = status.msg.as_deref().or(status.title.as_deref()).or(waits_for);
    // Claude reports its folder trust dialog as a permission, but Return there picks "No, exit".
    let trust = message.is_some_and(|m| m.to_lowercase().contains("trust"));
    ProgramReport {
        state,
        app: status.app.as_deref(),
        message,
        question: status.kind == Some(boo_term::BlockedKind::Question) || trust,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(kind: Option<boo_term::BlockedKind>, msg: &str) -> boo_term::ProgramStatus {
        boo_term::ProgramStatus {
            state: boo_term::ProgramState::Blocked,
            kind,
            progress: None,
            app: Some("claude".into()),
            title: None,
            msg: Some(msg.into()),
        }
    }

    #[test]
    fn questions_and_trust_dialogs_are_answered_in_the_tab() {
        let permission = blocked(Some(boo_term::BlockedKind::Permission), "Allow Bash?");
        assert!(!program_report(&permission).question);
        let question = blocked(Some(boo_term::BlockedKind::Question), "Which DB?");
        assert!(program_report(&question).question);
        let trust = blocked(Some(boo_term::BlockedKind::Permission), "trust this folder");
        assert!(program_report(&trust).question, "Return picks No in Claude's trust dialog");
    }
}
