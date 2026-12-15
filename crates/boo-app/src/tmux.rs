//! tmux control mode (`tmux -CC`): a tmux client inside a terminal tab.
//!
//! The shell integration runs `tmux -CC`. Its terminal (the gateway) then
//! carries tmux's control protocol instead of a screen; [`boo_term::Session`]
//! hands that stream to the [`GatewaySink`] installed on every terminal.
//! A [`Client`] per gateway talks to tmux: each tmux window shows as a
//! workspace and each tmux pane as a pane with one terminal tab, whose
//! session is virtual (its input goes to `send-keys`, its output comes from
//! `%output`). The app's tick ([`TmuxRuntime`]) puts tmux's changes into the
//! model and sends the user's back.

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
}

/// The clients and what they asked for since the last tick.
#[derive(Default)]
struct Hub {
    clients: Mutex<HashMap<Id, Arc<Mutex<Client>>>>,
    actions: Mutex<Vec<(Weak<Mutex<Client>>, HostAction)>>,
    options: Mutex<Options>,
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

/// Whether a tmux client runs in the terminal of `tab`.
pub fn is_gateway(tab: Id) -> bool {
    lock(&hub().clients).contains_key(&tab)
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
