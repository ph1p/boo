//! tmux control mode (`tmux -CC`): a tmux client inside a terminal tab.
//!
//! The shell integration runs `tmux -CC`. Its terminal (the gateway) then
//! carries tmux's control protocol instead of a screen; [`boo_term::Session`]
//! hands that stream to the [`GatewaySink`] installed on every terminal.
//! A [`Client`] per gateway talks to tmux: each tmux window shows as a
//! workspace and each tmux pane as a pane with one terminal tab, whose
//! session is virtual (its input goes to `send-keys`, its output comes from
//! `%output`). The app's tick ([`TmuxRuntime`]) puts tmux's changes into the
//! model and sends the user's back. Each session shows as a group of
//! its workspaces, with a menu ([`sessions`], [`session_op`]); a session
//! with more windows than the window limit asks which to open first.

mod client;
mod runtime;
#[cfg(test)]
mod tests;

pub use client::Client;
pub use runtime::TmuxRuntime;

use boo_core::tmux::CellSize;
use boo_core::{Id, SplitTree};
use boo_term::{ControlEvent, ControlSink, Session};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use crate::pty::Waker;

/// The settings a client reads, copied from the app settings each tick.
#[derive(Clone, Debug)]
pub struct Options {
    pub history_lines: usize,
    pub pause_after_seconds: u64,
    pub auto_unpause: bool,
    pub external_windows_in_background: bool,
    pub mirror_paste_buffer: bool,
    pub window_limit: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            history_lines: 1000,
            pause_after_seconds: 0,
            auto_unpause: true,
            external_windows_in_background: false,
            mirror_paste_buffer: false,
            window_limit: 10,
        }
    }
}

/// A tmux pane that got a Boo pane: the model adds it with its terminal.
pub struct NewPane {
    pub pane: Id,
    pub tab: Id,
    pub session: Arc<Session>,
    pub title: String,
}

/// What a client wants from the model; [`TmuxRuntime`] applies it.
pub enum HostAction {
    /// Show tmux window `window` as a workspace.
    OpenWindow {
        window: String,
        name: String,
        tree: SplitTree,
        panes: Vec<NewPane>,
        active: Option<Id>,
        zoomed: Option<Id>,
        focus: bool,
    },
    /// The window's panes or their sizes changed.
    Layout {
        window: String,
        tree: SplitTree,
        panes: Vec<NewPane>,
        zoomed: Option<Id>,
    },
    Rename {
        window: String,
        name: String,
    },
    CloseWindow {
        window: String,
    },
    /// The session shows `window` now.
    ShowWindow {
        window: String,
    },
    /// `pane` is the active pane of `window` now.
    FocusPane {
        window: String,
        pane: Id,
    },
    /// A pane's working directory changed.
    Cwd {
        tab: Id,
        path: String,
    },
    /// A pane's foreground command changed.
    Command {
        tab: Id,
        command: String,
    },
    /// A paste buffer to put on the clipboard.
    Clipboard {
        text: String,
    },
    /// Control mode ended: its workspaces go.
    Ended,
    /// The session menu or the window chooser changed: nothing to apply,
    /// but the app draws again.
    Refresh,
}

/// One window in the window chooser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowChoice {
    pub id: String,
    pub name: String,
    pub active: bool,
}

/// What the session menu and the window chooser show of one client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionView {
    /// The tab whose terminal runs `tmux -CC`; names the client.
    pub gateway: Id,
    /// The session name, "session 0" for an unnamed one.
    pub label: String,
    /// The workspaces showing its windows, in tmux order, with their names.
    pub windows: Vec<(Id, String)>,
    /// Windows left closed on attach, as (id, name).
    pub unopened: Vec<(String, String)>,
    /// The server's other sessions.
    pub sessions: Vec<String>,
    /// Set while the user picks which windows to open on attach.
    pub choosing: Option<Vec<WindowChoice>>,
}

/// What the user asks of a session from its menu or the chooser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionOp {
    /// Open these windows of the chooser; None opens all, an empty list
    /// only the active one.
    Choose(Option<Vec<String>>),
    /// Open a window left closed on attach.
    OpenWindow(String),
    NewWindow,
    SwitchSession(String),
    Detach,
    /// Ask for a tmux command to run ([`prompt`]).
    AskCommand,
    /// Ask for the session's new name.
    AskRename,
    /// Ask before killing the session.
    AskKill,
    /// Close the question or the output shown.
    Dismiss,
    /// Run a tmux command, as typed after the prefix and `:`.
    Run(String),
    Rename(String),
    Kill,
    /// Ask before killing the window shown by this workspace.
    AskKillWindow(Id),
    /// Kill the window shown by this workspace.
    KillWindow(Id),
}

/// What a session asks the user, after a menu choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionPrompt {
    /// Which tmux command to run.
    Command,
    /// The session's new name; holds the current one.
    Rename(String),
    /// Whether to kill the session.
    Kill,
    /// Whether to kill the window shown by `workspace`, named `name`.
    KillWindow { workspace: Id, name: String },
    /// What a command printed; `error` when tmux refused it.
    Output { command: String, text: String, error: bool },
}

/// The clients and what they asked for since the last tick.
#[derive(Default)]
struct Hub {
    clients: Mutex<HashMap<Id, Arc<Mutex<Client>>>>,
    actions: Mutex<Vec<(Weak<Mutex<Client>>, HostAction)>>,
    options: Mutex<Options>,
    /// What a session asks the user, by gateway.
    prompt: Mutex<Option<(Id, SessionPrompt)>>,
}

fn hub() -> &'static Hub {
    static HUB: OnceLock<Hub> = OnceLock::new();
    HUB.get_or_init(Hub::default)
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn options() -> Options {
    lock(&hub().options).clone()
}

fn set_options(options: Options) {
    *lock(&hub().options) = options;
}

fn push_actions(client: &Arc<Mutex<Client>>, actions: Vec<HostAction>) {
    if actions.is_empty() {
        return;
    }
    let weak = Arc::downgrade(client);
    lock(&hub().actions).extend(actions.into_iter().map(|action| (weak.clone(), action)));
}

fn take_actions() -> Vec<(Weak<Mutex<Client>>, HostAction)> {
    std::mem::take(&mut *lock(&hub().actions))
}

fn clients() -> Vec<Arc<Mutex<Client>>> {
    lock(&hub().clients).values().cloned().collect()
}

/// Every attached session, for the workspace bar and the window chooser.
pub fn sessions() -> Vec<SessionView> {
    let mut views: Vec<SessionView> = clients().iter().map(|client| lock(client).view()).collect();
    views.sort_by_key(|view| view.gateway.to_string());
    views
}

/// Runs `op` on the session of `gateway`.
pub fn session_op(gateway: Id, op: SessionOp) {
    let Some(client) = lock(&hub().clients).get(&gateway).cloned() else { return };
    match &op {
        SessionOp::AskCommand => return set_prompt(gateway, Some(SessionPrompt::Command)),
        SessionOp::AskRename => {
            let name = lock(&client).name().to_string();
            return set_prompt(gateway, Some(SessionPrompt::Rename(name)));
        }
        SessionOp::AskKill => return set_prompt(gateway, Some(SessionPrompt::Kill)),
        SessionOp::AskKillWindow(workspace) => {
            let name = lock(&client).window_of(*workspace).map(|(_, name)| name.to_string());
            let Some(name) = name else { return };
            return set_prompt(gateway, Some(SessionPrompt::KillWindow { workspace: *workspace, name }));
        }
        SessionOp::Dismiss => return set_prompt(gateway, None),
        SessionOp::Run(_) | SessionOp::Rename(_) | SessionOp::Kill | SessionOp::KillWindow(_) => {
            set_prompt(gateway, None)
        }
        _ => {}
    }
    let mut locked = lock(&client);
    match op {
        SessionOp::Choose(chosen) => locked.choose(chosen),
        SessionOp::OpenWindow(window) => locked.open_unopened(&window),
        SessionOp::NewWindow => locked.new_window(),
        SessionOp::SwitchSession(name) => locked.switch_session(&name),
        SessionOp::Detach => locked.detach(),
        SessionOp::Run(command) => locked.run(&command),
        SessionOp::Rename(name) => locked.rename_session(&name),
        SessionOp::Kill => locked.kill_session(),
        SessionOp::KillWindow(workspace) => locked.kill_window(workspace),
        SessionOp::AskCommand
        | SessionOp::AskRename
        | SessionOp::AskKill
        | SessionOp::AskKillWindow(_)
        | SessionOp::Dismiss => {}
    }
    let actions = locked.take_actions();
    drop(locked);
    push_actions(&client, actions);
    lock(&client).wake();
}

/// Shows `prompt` for the session of `gateway`, or closes the one shown.
fn set_prompt(gateway: Id, prompt: Option<SessionPrompt>) {
    let mut shown = lock(&hub().prompt);
    match prompt {
        Some(prompt) => *shown = Some((gateway, prompt)),
        None if shown.as_ref().is_some_and(|(id, _)| *id == gateway) => *shown = None,
        None => {}
    }
}

/// What a session asks the user now, by gateway; only while the session
/// is attached.
pub fn prompt() -> Option<(Id, SessionPrompt)> {
    let (gateway, prompt) = lock(&hub().prompt).clone()?;
    lock(&hub().clients).contains_key(&gateway).then_some((gateway, prompt))
}

/// Whether a tmux client runs in the terminal of `tab`.
pub fn is_gateway(tab: Id) -> bool {
    lock(&hub().clients).contains_key(&tab)
}

/// The gateway of the session whose window `workspace` shows: such a
/// workspace is tmux's, not the user's to set up.
pub fn owner(workspace: Id) -> Option<Id> {
    clients().iter().find_map(|client| {
        let client = lock(client);
        client.window_of(workspace).map(|_| client.gateway())
    })
}

/// Splits the tmux pane shown as Boo pane `pane`: tmux makes the new pane
/// and the layout change adds it. False when no tmux pane is shown there.
pub fn split(pane: Id, edge: boo_core::PaneDirection) -> bool {
    clients().iter().any(|client| lock(client).split(pane, edge))
}

/// Leaves every tmux session running: on quit, so closing the terminals
/// kills no tmux pane.
pub fn detach_all() {
    for client in clients() {
        lock(&client).detach();
    }
    lock(&hub().clients).clear();
}

/// Sees the control-mode stream of one terminal.
pub struct GatewaySink {
    tab: Id,
    gateway: Weak<Session>,
    waker: Option<Waker>,
    client: Mutex<Option<Arc<Mutex<Client>>>>,
}

impl GatewaySink {
    /// Installs a sink on `session`, the terminal of `tab`.
    pub fn install(tab: Id, session: &Arc<Session>, waker: Option<Waker>) {
        let sink = Arc::new(Self { tab, gateway: Arc::downgrade(session), waker, client: Mutex::new(None) });
        session.set_control_sink(Some(sink));
    }

    fn wake(&self) {
        if let Some(waker) = &self.waker {
            waker();
        }
    }

    fn client(&self) -> Option<Arc<Mutex<Client>>> {
        lock(&self.client).clone()
    }

    fn start(&self) {
        let gateway = self.gateway.clone();
        let write = Box::new(move |bytes: &[u8]| {
            if let Some(session) = gateway.upgrade() {
                let _ = session.write(bytes);
            }
        });
        let size = self.gateway.upgrade().map(|session| {
            let size = session.size();
            CellSize::new(size.cols as usize, size.rows as usize)
        });
        let notice = self.gateway.clone();
        let notify = Box::new(move |text: &str| {
            if let Some(session) = notice.upgrade() {
                session.feed_local(format!("\r\n\x1b[31m{text}\x1b[0m\r\n").as_bytes());
            }
        });
        let client = Client::new(self.tab, write, notify, self.waker.clone(), size);
        let previous = lock(&hub().clients).insert(self.tab, Arc::clone(&client));
        if let Some(previous) = previous {
            end(&previous);
        }
        *lock(&self.client) = Some(client);
        if let Some(session) = self.gateway.upgrade() {
            session.feed_local(NOTICE.as_bytes());
        }
    }

    fn stop(&self) {
        let Some(client) = lock(&self.client).take() else { return };
        let mut clients = lock(&hub().clients);
        if clients.get(&self.tab).is_some_and(|known| Arc::ptr_eq(known, &client)) {
            clients.remove(&self.tab);
        }
        drop(clients);
        end(&client);
    }
}

/// Shown in the gateway terminal while control mode runs.
const NOTICE: &str = "\r\n\x1b[2mtmux control mode: its windows open as workspaces. \
                      Press Esc or q here to detach.\x1b[0m\r\n";

fn end(client: &Arc<Mutex<Client>>) {
    let actions = lock(client).ended();
    push_actions(client, actions);
}

impl ControlSink for GatewaySink {
    fn event(&self, event: ControlEvent<'_>) {
        match event {
            ControlEvent::Enter => self.start(),
            ControlEvent::Line(line) => {
                let Some(client) = self.client() else { return };
                let actions = Client::line(&client, line);
                let any = !actions.is_empty();
                push_actions(&client, actions);
                if any {
                    self.wake();
                }
                return;
            }
            ControlEvent::Input(bytes) => {
                if bytes.iter().any(|byte| matches!(byte, 0x1B | b'q' | 0x03)) {
                    if let Some(client) = self.client() {
                        lock(&client).send_quiet("detach-client");
                    }
                }
                return;
            }
            ControlEvent::Exit => self.stop(),
        }
        self.wake();
    }
}
