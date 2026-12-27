//! The socket's command handler: `BooSocketServer+Commands` on the app model.

use crate::agents::AgentRuntime;
use crate::control;
use crate::events::Events;
use crate::frontend::Frontend;
use crate::rules_runtime::{RuleEffect, RulesRuntime};
use crate::state::AppState;
use crate::status::{self, ProcessStatus, Segment};
use crate::tasks;
use crate::themes;
use boo_core::orchestrator_events::wait_arguments;
use boo_core::settings::{CursorStyle, SidebarDensity, SidebarPosition, TmuxMode as SettingsTmuxMode};
use boo_ipc::command::Command;
use boo_ipc::server::{ok_reply, ClientId, EventSink, Handler, Responder};
use boo_ipc::{Message, MessageExt};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

/// How often dead registered processes are dropped.
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(5);

/// How often each terminal's foreground process is read.
pub const PROCESS_INTERVAL: Duration = Duration::from_secs(1);

/// How often terminal reports are read and the agent timers checked.
pub const TICK_INTERVAL: Duration = Duration::from_millis(200);

/// Told that the model may have changed outside the UI.
type Observer = Box<dyn Fn() + Send + Sync>;

/// A `wait_for_events` held until an event comes or its deadline passes.
struct Waiter {
    reply: Responder,
    since: u64,
    deadline: Instant,
}

struct Core {
    state: AppState,
    frontend: Box<dyn Frontend>,
    agents: AgentRuntime,
    rules: RulesRuntime,
    tmux: crate::tmux::TmuxRuntime,
    waiters: Vec<Waiter>,
    /// When foreground processes were last read ([`PROCESS_INTERVAL`]).
    processes_read: Instant,
}

impl Core {
    /// One control command: an agent command, a task command, else the model's.
    fn control(&mut self, events: &Events, cmd: &str, message: &Message) -> Message {
        // A hook the shell fires after a reattach still carries the BOO_TAB_ID it started with,
        // which may name another tab now; the token is the terminal id and stays true.
        let by_token = if cmd == "agent_event" { self.tab_by_token(message) } else { None };
        let message = by_token.as_ref().unwrap_or(message);
        // `boo read t3`: a handle, not a tab id; unresolved it would read the caller's pane.
        let resolved = if cmd == "get_screen" {
            match self.agents.with_tab_resolved(&mut self.state, self.frontend.as_mut(), events, message) {
                Ok(resolved) => resolved,
                Err(reply) => return reply,
            }
        } else {
            None
        };
        let message = resolved.as_ref().unwrap_or(message);
        let frontend = self.frontend.as_mut();
        let reply = match self.agents.dispatch(&mut self.state, frontend, events, cmd, message) {
            Some(reply) => reply,
            None => match tasks::dispatch(&mut self.agents, &mut self.state, frontend, events, cmd, message) {
                Some(reply) => reply,
                None => control::dispatch(&mut self.state, frontend, events, cmd, message),
            },
        };
        let mut reply = reply;
        if cmd == "get_layout" {
            tasks::decorate_layout(&mut self.agents, &mut reply);
        }
        if cmd == "get_state" && reply.contains_key("agents") {
            let agents = tasks::remote_agents(&mut self.agents, &mut self.state, self.frontend.as_mut(), events);
            reply.insert("agents".into(), agents);
        }
        self.agents.settle(&mut self.state, self.frontend.as_mut(), events);
        self.resolve_waiters();
        reply
    }

    /// `message` with `tab_id` set to the tab whose terminal has the message's `token`; `None`
    /// when it has no token or no terminal knows it.
    fn tab_by_token(&self, message: &Message) -> Option<Message> {
        let tab = self.frontend.tab_for_token(message.str("token")?)?;
        let mut fixed = message.clone();
        fixed.insert("tab_id".into(), json!(tab.to_string()));
        Some(fixed)
    }

    /// Answers the waits that have events now or whose deadline passed.
    fn resolve_waiters(&mut self) {
        if self.waiters.is_empty() {
            return;
        }
        let now = Instant::now();
        let log = &self.agents.log;
        let (due, held): (Vec<Waiter>, Vec<Waiter>) =
            self.waiters.drain(..).partition(|waiter| log.has_events_after(waiter.since) || waiter.deadline <= now);
        self.waiters = held;
        for waiter in due {
            waiter.reply.send(crate::agents::event_data(log.response(waiter.since)));
        }
    }
}

/// Answers socket commands from an [`AppState`] and a [`Frontend`].
pub struct AppHandler {
    core: Mutex<Core>,
    this: Weak<Self>,
    events: Events,
    sweeping: AtomicBool,
    ticking: AtomicBool,
    /// Read and cleared under the core lock, so no autosave follows a stop.
    autosaving: AtomicBool,
    observer: OnceLock<Observer>,
}

impl AppHandler {
    pub fn new(mut state: AppState, mut frontend: Box<dyn Frontend>) -> Arc<Self> {
        control::sync_terminals(&mut state, frontend.as_mut());
        let agents = AgentRuntime::new(&state);
        Arc::new_cyclic(|this| Self {
            core: Mutex::new(Core {
                state,
                frontend,
                agents,
                rules: RulesRuntime::new(),
                tmux: crate::tmux::TmuxRuntime::default(),
                waiters: Vec::new(),
                processes_read: Instant::now(),
            }),
            this: this.clone(),
            events: Events::new(),
            sweeping: AtomicBool::new(false),
            ticking: AtomicBool::new(false),
            autosaving: AtomicBool::new(false),
            observer: OnceLock::new(),
        })
    }

    /// Sends events through the server's sink; call once after `Server::start`.
    pub fn attach(&self, sink: EventSink) {
        self.events.attach(sink);
    }

    pub fn events(&self) -> &Events {
        &self.events
    }

    /// Calls `observer` after every socket command and after a tick that
    /// changed the tabs, e.g. to redraw a window. Later calls are ignored.
    pub fn observe(&self, observer: impl Fn() + Send + Sync + 'static) {
        let _ = self.observer.set(Box::new(observer));
    }

    fn changed(&self) {
        if let Some(observer) = self.observer.get() {
            observer();
        }
    }

    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Runs `f` on the model.
    pub fn with_state<T>(&self, f: impl FnOnce(&mut AppState) -> T) -> T {
        f(&mut self.core().state)
    }

    /// Runs `f` on the model and the frontend.
    pub fn with_frontend<T>(&self, f: impl FnOnce(&mut AppState, &mut dyn Frontend) -> T) -> T {
        let core = &mut *self.core();
        f(&mut core.state, core.frontend.as_mut())
    }

    /// Drops registered processes that no longer exist; true when one went.
    pub fn sweep(&self) -> bool {
        self.core().state.status.sweep(status::is_gone)
    }

    /// Sweeps every [`SWEEP_INTERVAL`] until the handler is dropped.
    pub fn start_sweeper(self: &Arc<Self>) {
        if self.sweeping.swap(true, Ordering::SeqCst) {
            return;
        }
        let weak: Weak<Self> = Arc::downgrade(self);
        thread::spawn(move || loop {
            thread::sleep(SWEEP_INTERVAL);
            let Some(handler) = weak.upgrade() else { return };
            handler.sweep();
        });
    }

    /// Reads terminal reports (titles, directories, exits) into the tabs
    /// and runs the agent timers that are due. True (and the observer told)
    /// when a terminal reported something or a tab closed.
    pub fn tick(&self) -> bool {
        let changed = {
            let core = &mut *self.core();
            let changed = core.tmux.tick(&mut core.state, core.frontend.as_mut(), &self.events);
            let changed = core.agents.tick(&mut core.state, core.frontend.as_mut(), &self.events) || changed;
            let changed = core.rules.tick(&mut core.state, core.frontend.as_mut()) || changed;
            let changed = if core.processes_read.elapsed() >= PROCESS_INTERVAL {
                core.processes_read = Instant::now();
                core.state.report_processes(core.frontend.as_ref(), &self.events) || changed
            } else {
                changed
            };
            core.resolve_waiters();
            changed
        };
        if changed {
            self.changed();
        }
        changed
    }

    /// What the rules want from the window since the last call: notifications,
    /// links to open, approvals to ask and paused rules.
    pub fn take_rule_effects(&self) -> Vec<RuleEffect> {
        self.core().rules.take_effects()
    }

    /// Approves a rule's sendText `fingerprint` and types what waited for it.
    pub fn allow_rule(&self, fingerprint: &str) {
        let core = &mut *self.core();
        core.rules.allow(fingerprint, &core.state, core.frontend.as_mut());
    }

    /// Lets a rule the loop guard paused fire again.
    pub fn resume_rule(&self, rule_id: &str) {
        self.core().rules.resume(rule_id);
    }

    /// Forgets every sendText approval: each rule asks again.
    pub fn reset_rule_approvals(&self) {
        let core = &mut *self.core();
        core.rules.reset_approvals(&core.state);
    }

    /// Ticks every [`TICK_INTERVAL`], and at once when the frontend asks for a
    /// poll, until the handler is dropped.
    pub fn start_ticker(self: &Arc<Self>) {
        if self.ticking.swap(true, Ordering::SeqCst) {
            return;
        }
        let weak: Weak<Self> = Arc::downgrade(self);
        let (wake, woken) = mpsc::sync_channel::<()>(1);
        let waker = wake.clone();
        self.with_frontend(|_, frontend| {
            frontend.set_poll_waker(Arc::new(move || {
                // A full channel already has a tick due.
                let _ = waker.try_send(());
            }));
        });
        thread::spawn(move || {
            // Held so the wait times out, not fails, with a frontend that drops its waker.
            let _wake = wake;
            loop {
                let _ = woken.recv_timeout(TICK_INTERVAL);
                let Some(handler) = weak.upgrade() else { return };
                handler.tick();
            }
        });
    }

    /// Writes a changed session every `interval`, until [`Self::stop_autosave`]
    /// or the handler is dropped. On its own thread: a hidden window draws no
    /// frames, but agents and socket commands still change the model.
    pub fn start_autosave(self: &Arc<Self>, interval: Duration) {
        if self.autosaving.swap(true, Ordering::SeqCst) {
            return;
        }
        let weak: Weak<Self> = Arc::downgrade(self);
        thread::spawn(move || {
            let mut failed = false;
            loop {
                thread::sleep(interval);
                let Some(handler) = weak.upgrade() else { return };
                let core = &mut *handler.core();
                if !handler.autosaving.load(Ordering::SeqCst) {
                    return;
                }
                match core.state.save_if_changed() {
                    Ok(_) => failed = false,
                    // Once per outage, not every interval.
                    Err(error) if !failed => {
                        failed = true;
                        eprintln!("boo: cannot save the session: {error}");
                        boo_core::log::write_always("session", &format!("cannot save the session: {error}"));
                    }
                    Err(_) => {}
                }
            }
        });
    }

    /// Ends autosaving: a shutdown closes terminals, and that must not reach
    /// the session file after the last save.
    pub fn stop_autosave(&self) {
        let _core = self.core();
        self.autosaving.store(false, Ordering::SeqCst);
    }

    /// Runs `f` on the agents.
    pub fn with_agents<T>(&self, f: impl FnOnce(&AgentRuntime) -> T) -> T {
        f(&self.core().agents)
    }

    /// Writes the session when the state is writable.
    pub fn save(&self) -> std::io::Result<bool> {
        self.core().state.save()
    }

    /// Runs `f` on the model, the frontend and the events, then settles as a
    /// control command does: closed tabs reach the agents and terminals start
    /// and stop. For a UI's own actions that have no control command.
    pub fn update<T>(&self, f: impl FnOnce(&mut AppState, &mut dyn Frontend, &Events) -> T) -> T {
        let core = &mut *self.core();
        let result = f(&mut core.state, core.frontend.as_mut(), &self.events);
        core.agents.settle(&mut core.state, core.frontend.as_mut(), &self.events);
        core.resolve_waiters();
        result
    }

    /// Runs one control command, as the socket would.
    pub fn control(&self, cmd: &str, message: &Message) -> Message {
        // Host commands wait on ssh: never under the core lock.
        #[cfg(unix)]
        if let Some(reply) = crate::remote_hosts::command(cmd, message) {
            return reply;
        }
        self.core().control(&self.events, cmd, message)
    }

    fn settings(state: &AppState) -> Message {
        let s = &state.settings;
        let cursor = match s.cursor_style() {
            CursorStyle::Block => "block",
            CursorStyle::Beam => "beam",
            CursorStyle::Underline => "underline",
            CursorStyle::BlockOutline => "outline",
        };
        let position = if s.sidebar_position() == SidebarPosition::Left { "left" } else { "right" };
        let density = if s.sidebar_density() == SidebarDensity::Compact { "compact" } else { "comfortable" };
        let settings = json!({
            "theme_name": s.theme_name(),
            "auto_theme": s.auto_theme(),
            "font_name": s.font_name(),
            "font_size": s.font_size(),
            "cursor_style": cursor,
            "sidebar_position": position,
            "sidebar_density": density,
            "show_hidden_files": s.show_hidden_files(),
            "status_bar_show_path": s.status_bar_show_path(),
            "status_bar_show_time": s.status_bar_show_time(),
            "status_bar_show_pane_info": s.status_bar_show_pane_info(),
            "status_bar_show_connection": s.status_bar_show_connection(),
            "status_bar_show_ports": s.status_bar_show_ports(),
            "status_bar_left_order": s.status_bar_left_order(),
            "status_bar_right_order": s.status_bar_right_order(),
            "status_bar_hidden_segments": s.status_bar_hidden_segments(),
            "agent_browser_mcp": s.agent_browser_access_enabled() && s.agent_browser_mcp_enabled(),
        });
        let mut reply = ok_reply();
        reply.insert("settings".into(), settings);
        reply
    }
}

impl Handler for AppHandler {
    fn handle(&self, client: ClientId, command: Command, reply: Responder) {
        self.answer(client, command, reply);
        self.changed();
    }

    fn client_closed(&self, client: ClientId) {
        self.core().state.status.remove_segments_of(client);
    }
}

impl AppHandler {
    fn answer(&self, client: ClientId, command: Command, reply: Responder) {
        #[cfg(unix)]
        if let Command::Control { cmd, message } = &command {
            if let Some(answer) = crate::remote_hosts::command(cmd, message) {
                reply.send(answer);
                return;
            }
        }
        let core = &mut *self.core();
        let state = &mut core.state;
        let answer = match command {
            Command::SetStatus { pid, name, category, metadata } => {
                if !status::is_alive(pid) {
                    reply.error(format!("process {pid} not found"));
                    return;
                }
                state.status.set(ProcessStatus { pid, name, category, metadata });
                ok_reply()
            }
            Command::ClearStatus { pid } => {
                state.status.clear(pid);
                ok_reply()
            }
            Command::ListStatus => {
                let list: Vec<Message> = state.status.processes().map(ProcessStatus::to_message).collect();
                let mut answer = ok_reply();
                answer.insert("processes".into(), json!(list));
                answer
            }
            Command::GetContext => {
                let mut answer = ok_reply();
                answer.insert("context".into(), json!(state.context()));
                answer
            }
            Command::GetTheme => {
                let theme = state.theme();
                let mut answer = ok_reply();
                answer.insert("theme".into(), json!({ "name": theme.name, "is_dark": theme.is_dark() }));
                answer
            }
            Command::GetSettings => Self::settings(state),
            Command::ListThemes => {
                let mut answer = ok_reply();
                answer.insert("themes".into(), json!(themes::names()));
                answer
            }
            Command::TmuxMode { mode } => {
                if let Some(mode) = mode {
                    if let Some(stored) = SettingsTmuxMode::from_raw(mode.as_str()) {
                        state.settings.set_tmux_mode(stored);
                    }
                }
                let current = state.settings.tmux_mode();
                let raw = mode.map_or_else(|| current.raw().to_string(), |mode| mode.as_str().to_string());
                let mut answer = ok_reply();
                answer.insert("mode".into(), json!(raw));
                answer
            }
            // The server answers these itself.
            Command::Subscribe { .. } | Command::Unsubscribe { .. } => ok_reply(),
            Command::StatusBarSet { id, text, icon, tint, position, priority } => {
                state.status.set_segment(Segment { id, text, icon, tint, position, priority, owner: client });
                ok_reply()
            }
            Command::StatusBarClear { id } => {
                state.status.clear_segment(&id);
                ok_reply()
            }
            Command::StatusBarList => {
                let list: Vec<Message> = state.status.segments().map(Segment::to_message).collect();
                let mut answer = ok_reply();
                answer.insert("segments".into(), json!(list));
                answer
            }
            Command::Control { cmd, message } if cmd == "wait_for_events" => {
                let (since, timeout) = wait_arguments(&message, core.agents.log.seq());
                if timeout <= 0.0 || core.agents.log.has_events_after(since) {
                    crate::agents::event_data(core.agents.log.response(since))
                } else {
                    let wait = Duration::from_secs_f64(timeout);
                    core.waiters.push(Waiter { reply, since, deadline: Instant::now() + wait });
                    self.wake_after(wait);
                    return;
                }
            }
            Command::Control { cmd, message } => core.control(&self.events, &cmd, &message),
            Command::Debug { cmd, .. } => {
                reply.error(format!("unknown command: {cmd}"));
                return;
            }
        };
        reply.send(answer);
    }
}

impl AppHandler {
    /// Answers the waits whose deadline passed once `wait` is over.
    fn wake_after(&self, wait: Duration) {
        let weak = self.this.clone();
        thread::spawn(move || {
            thread::sleep(wait);
            if let Some(handler) = weak.upgrade() {
                handler.core().resolve_waiters();
            }
        });
    }
}
