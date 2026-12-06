//! The app behind the window: a [`boo_app::AppHandler`] serving the Boo socket,
//! with real terminals. The window draws from it and routes its own actions
//! through it, so the socket and the GUI see one model. Runs without a window
//! too, which is how the tests drive it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::ThreadId;

use boo_app::pty::Waker;
use boo_app::remote_control::RemoteControl;
use boo_app::{AppHandler, AppState, BooPaths, Events, Frontend, LoadOptions, PtyFrontend, TerminalEvent};
use boo_core::closed::{self, ClosedItem, ClosedKind};
use boo_core::content::{BrowserContentState, ContentState, ContentType};
use boo_core::settings::{AppSettings, MemoryStore, SidebarPosition, WorkspaceBarPosition, WorkspacesSlot};
use boo_core::workspace::Workspace;
use boo_core::{Id, Size};
use boo_ipc::server::{Config, Handler, Server};
use boo_ipc::Message;
use boo_term::{Session, TermSize};
use serde_json::Value;

use crate::workspaces::{self, parse_agent_rows, AgentRow, CloseRefusal, WorkspaceInfo};

/// The window-only command that starts and stops Remote Control.
pub const REMOTE_CONTROL: &str = "remote_control";

/// How the core starts.
#[derive(Clone, Debug)]
pub struct Options {
    /// Where `~/.boo` lives.
    pub paths: BooPaths,
    /// The socket to serve; `paths.socket_path()` when unset.
    pub socket: Option<PathBuf>,
    /// The session to load instead of `~/.boo/session.json`.
    pub session: Option<PathBuf>,
    /// Write settings and the session back. Off by default, so a dev build
    /// never overwrites the installed app's session.
    pub save: bool,
    /// The shell to run instead of the user's default.
    pub shell: Option<String>,
}

impl Options {
    pub fn new(paths: BooPaths) -> Self {
        Self { paths, socket: None, session: None, save: false, shell: None }
    }
}

/// State the window and the core's threads share.
struct Shared {
    /// Redraws the window; unset until the window exists.
    repaint: Mutex<Option<Waker>>,
    /// The panes' area, for directional focus and `get_layout` frames.
    container: Mutex<Size>,
    /// The grid new shells start with: the focused pane's last size.
    grid: Mutex<TermSize>,
    /// Text programs copied (OSC 52), for the window's clipboard.
    clipboard: Mutex<Vec<String>>,
    /// The last tab's program exited: the window closes.
    quit: AtomicBool,
    /// The question a merge or discard waits on, for the window to answer.
    approval: Mutex<Approval>,
    /// Signalled when `approval` is answered or closed.
    answered: Condvar,
    /// The thread drawing the window; unset until the window exists.
    window: Mutex<Option<ThreadId>>,
}

/// A confirmation the core waits on (`Frontend::confirm`).
#[derive(Debug, Default)]
struct Approval {
    /// The question, while it waits.
    prompt: Option<String>,
    answer: Option<bool>,
    /// The window is gone: questions are refused.
    closed: bool,
}

impl Shared {
    fn wake(&self) {
        if let Some(repaint) = lock(&self.repaint).as_ref() {
            repaint();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// [`PtyFrontend`] with the window's size, clipboard and quit.
struct GuiFrontend {
    inner: PtyFrontend,
    shared: Arc<Shared>,
}

impl GuiFrontend {
    /// No new shells once the app is quitting; new ones start at the pane's size.
    fn prepare(&mut self) -> bool {
        if self.shared.quit.load(Ordering::SeqCst) {
            return false;
        }
        self.inner.set_size(*lock(&self.shared.grid));
        true
    }
}

impl Frontend for GuiFrontend {
    fn open_terminal(&mut self, tab: Id, cwd: &str, command: Option<&str>) -> bool {
        self.prepare() && self.inner.open_terminal(tab, cwd, command)
    }

    fn open_terminal_in(&mut self, tab: Id, pane: Id, cwd: &str, command: Option<&str>) -> bool {
        self.prepare() && self.inner.open_terminal_in(tab, pane, cwd, command)
    }

    fn close_terminal(&mut self, tab: Id) {
        self.inner.close_terminal(tab);
    }

    fn has_terminal(&self, tab: Id) -> bool {
        self.inner.has_terminal(tab)
    }

    fn set_close_retention(&mut self, retention: std::time::Duration) {
        self.inner.set_close_retention(retention);
    }

    fn revive_terminal(&mut self, tab: Id) -> bool {
        self.inner.revive_terminal(tab)
    }

    fn discard_retired(&mut self) {
        self.inner.discard_retired();
    }

    fn keep_for_undo(&mut self, tabs: &[Id]) {
        self.inner.keep_for_undo(tabs);
    }

    fn send_text(&mut self, tab: Id, text: &str, submit: bool) -> bool {
        self.inner.send_text(tab, text, submit)
    }

    fn paste(&mut self, tab: Id, text: &str) -> bool {
        self.inner.paste(tab, text)
    }

    fn read_screen(&self, tab: Id, lines: Option<usize>) -> Option<String> {
        self.inner.read_screen(tab, lines)
    }

    fn terminals(&self) -> Vec<Id> {
        self.inner.terminals()
    }

    fn grid_size(&self, tab: Id) -> Option<(u16, u16)> {
        self.inner.grid_size(tab)
    }

    fn read_styled(&self, tab: Id) -> Option<String> {
        self.inner.read_styled(tab)
    }

    fn foreground_pid(&self, tab: Id) -> Option<i32> {
        self.inner.foreground_pid(tab)
    }

    fn shell_pid(&self, tab: Id) -> Option<i32> {
        self.inner.shell_pid(tab)
    }

    fn foreground_process(&self, tab: Id) -> Option<boo_app::frontend::ForegroundProcess> {
        self.inner.foreground_process(tab)
    }

    fn at_shell(&self, tab: Id) -> Option<bool> {
        self.inner.at_shell(tab)
    }

    fn is_remote(&self, tab: Id) -> bool {
        self.inner.is_remote(tab)
    }

    fn tab_for_token(&self, token: &str) -> Option<Id> {
        self.inner.tab_for_token(token)
    }

    fn spawn_pane(&self, tab: Id) -> Option<Id> {
        self.inner.spawn_pane(tab)
    }

    fn session(&self, tab: Id) -> Option<Arc<Session>> {
        self.inner.session(tab)
    }

    fn last_tab_exited(&mut self, _tab: Id) -> bool {
        self.shared.quit.store(true, Ordering::SeqCst);
        self.shared.wake();
        true
    }

    fn poll(&mut self) -> Vec<TerminalEvent> {
        let mut events = self.inner.poll();
        let mut copied = false;
        events.retain(|event| match event {
            TerminalEvent::Clipboard { text, .. } => {
                lock(&self.shared.clipboard).push(text.clone());
                copied = true;
                false
            }
            _ => true,
        });
        if copied {
            self.shared.wake();
        }
        events
    }

    fn handle_command(&mut self, cmd: &str, message: &Message) -> Option<Message> {
        if cmd == "list_shortcuts" {
            return Some(list_shortcuts());
        }
        self.inner.handle_command(cmd, message)
    }

    fn container_size(&self) -> Size {
        *lock(&self.shared.container)
    }

    fn open_review(&mut self, workspace: &Workspace) -> bool {
        self.inner.open_review(workspace)
    }

    fn shell_syntax(&self) -> boo_core::agents::kind::ShellSyntax {
        self.inner.shell_syntax()
    }

    fn prepare_launch(&mut self, tab: Id, spec: boo_core::profile::LaunchSpec) {
        self.inner.prepare_launch(tab, spec);
    }

    fn watch_output(&mut self, on: bool) {
        self.inner.watch_output(on);
    }

    fn take_output(&mut self) -> Vec<(Id, Vec<u8>, bool)> {
        self.inner.take_output()
    }

    fn echoes(&self, tab: Id) -> Option<bool> {
        self.inner.echoes(tab)
    }

    /// Waits for the window to answer. The core stays locked meanwhile, so the
    /// window draws only the question until then (`GuiCore::pending_approval`).
    /// Refused without a window, on the window's own thread (it could never
    /// answer) and once the app is closing.
    fn confirm(&mut self, prompt: &str) -> bool {
        let window = *lock(&self.shared.window);
        if window.is_none_or(|thread| thread == std::thread::current().id()) {
            return false;
        }
        let mut approval = lock(&self.shared.approval);
        if approval.closed || approval.prompt.is_some() {
            return false;
        }
        approval.prompt = Some(prompt.to_string());
        approval.answer = None;
        self.shared.wake();
        loop {
            if approval.closed {
                approval.prompt = None;
                return false;
            }
            if let Some(answer) = approval.answer.take() {
                approval.prompt = None;
                return answer;
            }
            approval = self.shared.answered.wait(approval).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

/// What the window draws this frame: the active workspace and its terminals,
/// the workspace bar and the sidebar.
pub struct Snapshot {
    pub workspace: Option<Workspace>,
    pub sessions: HashMap<Id, Arc<Session>>,
    /// The window's workspaces in bar order.
    pub workspaces: Vec<WorkspaceInfo>,
    /// Index of the shown workspace in `workspaces`.
    pub active: Option<usize>,
    pub sidebar_visible: bool,
    /// The sidebar width setting, in points.
    pub sidebar_width: f32,
    /// The sidebar position setting is left (the default is right).
    pub sidebar_left: bool,
    /// The workspace bar position setting: the header, or a side strip.
    pub workspace_bar: WorkspaceBarPosition,
    /// Where the workspace list lives: sidebar section, rail, or top bar.
    pub workspaces_slot: WorkspacesSlot,
    /// Where a new workspace opens: the default folder setting.
    pub default_folder: String,
    /// The window drawn is the key (active) window.
    pub key: bool,
}

/// One main window as the GUI places it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowInfo {
    pub id: Id,
    /// The saved frame, session coordinates (see [`boo_app::Window::frame`]).
    pub frame: Option<[f64; 4]>,
    pub full_screen: bool,
}

/// The main windows, in order, and the active one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowList {
    pub windows: Vec<WindowInfo>,
    pub active: Option<Id>,
}

/// The agents as of the inbox and crew revisions they were read at.
#[derive(Default)]
struct AgentCache {
    revision: Option<(u64, u64)>,
    rows: Arc<Vec<AgentRow>>,
}

/// The model, its terminals and the socket server.
pub struct GuiCore {
    handler: Arc<AppHandler>,
    server: Mutex<Option<Server>>,
    shared: Arc<Shared>,
    socket: PathBuf,
    save: bool,
    agents: Mutex<AgentCache>,
    /// The Remote Control server while it runs.
    remote: Mutex<Option<RemoteControl>>,
    /// Why the socket is not served, if it is not.
    pub socket_error: Option<String>,
}

impl GuiCore {
    /// Loads the model, starts its terminals and serves the socket. Fails when
    /// another Boo already answers on the socket. A socket that cannot be
    /// served otherwise is no error: the app runs without it (`socket_error`).
    pub fn start(options: Options) -> Result<GuiCore, String> {
        let socket = options.socket.clone().unwrap_or_else(|| options.paths.socket_path());
        if socket_in_use(&socket) {
            return Err(format!("another Boo serves {}; pass --socket <path>", socket.display()));
        }
        let shared = Arc::new(Shared {
            repaint: Mutex::new(None),
            container: Mutex::new(Size::new(1000.0, 1000.0)),
            grid: Mutex::new(TermSize::default()),
            clipboard: Mutex::new(Vec::new()),
            quit: AtomicBool::new(false),
            approval: Mutex::default(),
            answered: Condvar::new(),
            window: Mutex::new(None),
        });
        let wake_shared = Arc::clone(&shared);
        let waker: Waker = Arc::new(move || wake_shared.wake());
        let load = LoadOptions { save: options.save, session_file: options.session.clone() };
        let mut state = AppState::load(options.paths.clone(), &load);
        let mut pty = PtyFrontend::new(Some(socket.clone())).with_waker(waker);
        if let Some(shell) = &options.shell {
            pty = pty.with_shell(shell.clone());
        }
        // New browser tabs open on the home page.
        state.settings.publish_new_tab_url();
        // Terminals run in the background boo-ptyd, next to this executable, so they outlive the app.
        #[cfg(unix)]
        if state.settings.persistent_terminals() {
            if let Some(daemon) =
                std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join("boo-ptyd")))
            {
                pty = pty.with_persistence(&mut state, &daemon);
            }
        }
        let frontend = GuiFrontend { inner: pty, shared: Arc::clone(&shared) };
        for problem in &state.problems {
            eprintln!("boo-gui: {problem}");
        }
        let handler = AppHandler::new(state, Box::new(frontend));
        // User scripts in ~/.boo/hooks react to events; ~/.boo/AGENTS.md tells agents how to change Boo.
        handler.events().enable_hooks(options.paths.hooks_dir());
        if let Err(e) = boo_app::agents_doc::ensure(&options.paths.config_dir()) {
            eprintln!("boo-gui: could not write AGENTS.md: {e}");
        }
        let observer_shared = Arc::clone(&shared);
        handler.observe(move || observer_shared.wake());
        let (server, socket_error) =
            match Server::start(&socket, Arc::clone(&handler) as Arc<dyn Handler>, Config::default()) {
                Ok(server) => {
                    handler.attach(server.events());
                    (Some(server), None)
                }
                Err(error) => (None, Some(format!("cannot listen on {}: {error}", socket.display()))),
            };
        Self::apply_retention(&handler);
        handler.start_sweeper();
        handler.start_ticker();
        Ok(GuiCore {
            handler,
            server: Mutex::new(server),
            shared,
            socket,
            save: options.save,
            agents: Mutex::default(),
            remote: Mutex::new(None),
            socket_error,
        })
    }

    pub fn handler(&self) -> &Arc<AppHandler> {
        &self.handler
    }

    /// The socket path the terminals get as `BOO_SOCK`.
    pub fn socket(&self) -> &std::path::Path {
        &self.socket
    }

    /// Redraws the window after terminal output and model changes.
    /// Call it on the thread that draws: approvals are asked there.
    pub fn set_repaint(&self, repaint: impl Fn() + Send + Sync + 'static) {
        *lock(&self.shared.repaint) = Some(Arc::new(repaint));
        *lock(&self.shared.window) = Some(std::thread::current().id());
    }

    /// The merge or discard question the core waits on, if any. While one
    /// waits the core is locked: the window must not call into it.
    pub fn pending_approval(&self) -> Option<String> {
        let approval = lock(&self.shared.approval);
        approval.answer.is_none().then(|| approval.prompt.clone()).flatten()
    }

    /// Answers the pending question.
    pub fn answer_approval(&self, approve: bool) {
        let mut approval = lock(&self.shared.approval);
        if approval.prompt.is_some() {
            approval.answer = Some(approve);
            self.shared.answered.notify_all();
        }
    }

    /// Refuses the pending question and every later one, so no socket thread
    /// waits on a window that is gone.
    fn close_approvals(&self) {
        lock(&self.shared.approval).closed = true;
        self.shared.answered.notify_all();
    }

    /// The panes' area in points.
    pub fn set_container_size(&self, size: Size) {
        *lock(&self.shared.container) = size;
    }

    /// The grid new shells start with.
    pub fn set_grid(&self, size: TermSize) {
        *lock(&self.shared.grid) = size;
    }

    /// Text programs copied since the last call.
    pub fn take_clipboard(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.shared.clipboard))
    }

    /// The last tab's program exited.
    pub fn should_quit(&self) -> bool {
        self.shared.quit.load(Ordering::SeqCst)
    }

    /// The active workspace and its running terminals.
    pub fn snapshot(&self) -> Snapshot {
        self.snapshot_of(None)
    }

    /// What window `window` draws this frame; `None` (or a window that is
    /// gone) reads the active window.
    pub fn snapshot_of(&self, window: Option<Id>) -> Snapshot {
        self.handler.with_frontend(|state, frontend| {
            let index = window.and_then(|id| state.window_index(id)).unwrap_or(state.active_window);
            let window = state.windows.get(index);
            let workspace = window.and_then(boo_app::Window::active).cloned();
            let mut sessions = HashMap::new();
            for pane in workspace.iter().flat_map(|ws| ws.panes().values()) {
                for tab in pane.tabs() {
                    if let Some(session) = frontend.session(tab.id) {
                        sessions.insert(tab.id, session);
                    }
                }
            }
            Snapshot {
                workspace,
                sessions,
                workspaces: window.map(|w| w.workspaces.iter().map(WorkspaceInfo::of).collect()).unwrap_or_default(),
                active: window.and_then(|w| w.active_workspace),
                sidebar_visible: window.is_some_and(|w| w.sidebar_visible),
                sidebar_width: state.settings.sidebar_width() as f32,
                sidebar_left: state.settings.sidebar_position() == SidebarPosition::Left,
                workspace_bar: state.settings.workspace_bar_position(),
                workspaces_slot: state.settings.workspaces_slot(),
                default_folder: state.settings.default_folder(),
                key: index == state.active_window,
            }
        })
    }

    /// Publishes the sidebar panels as (id, name, icon symbol), so
    /// `open_panel` from an agent can name one.
    pub fn set_panels(&self, panels: Vec<boo_core::content::PanelInfo>) {
        self.handler.update(|state, _, _| state.panels = panels);
    }

    /// Runs a control command as the socket would: same checks, same events.
    pub fn control(&self, cmd: &str, args: Value) -> Message {
        let message = match args {
            Value::Object(map) => map,
            _ => Message::new(),
        };
        if cmd == REMOTE_CONTROL {
            return self.remote_control(&message);
        }
        let reply = self.handler.control(cmd, &message);
        self.shared.wake();
        reply
    }

    /// The window-only `remote_control` command: `action` is `start`, `stop`,
    /// `toggle` or `status` (the default). Replies `running` and, while it
    /// runs, the `url` a client opens. Remote clients run the allow-listed
    /// control commands through the handler, as the socket does.
    fn remote_control(&self, message: &Message) -> Message {
        let mut remote = lock(&self.remote);
        if remote.as_ref().is_some_and(|r| !r.is_running()) {
            *remote = None;
        }
        let action = message.get("action").and_then(Value::as_str).unwrap_or("status");
        let running = remote.is_some();
        let want = match action {
            "start" => true,
            "stop" => false,
            "toggle" => !running,
            _ => running,
        };
        let mut reply = Message::new();
        if !want {
            if let Some(server) = remote.take() {
                server.stop();
            }
        }
        if want && remote.is_none() {
            let port = u16::try_from(self.read_settings(|s| s.remote_control_port())).unwrap_or(8899);
            let handler = self.handler.clone();
            let shared = self.shared.clone();
            let dispatch: boo_app::remote_control::Dispatch = Arc::new(move |cmd: &str, message: &Message| {
                let reply = handler.control(cmd, message);
                shared.wake();
                reply
            });
            match RemoteControl::start(port, dispatch) {
                Ok(server) => *remote = Some(server),
                Err(error) => {
                    reply.insert("ok".into(), Value::Bool(false));
                    reply.insert("error".into(), Value::from(format!("cannot listen on port {port}: {error}")));
                    reply.insert("running".into(), Value::Bool(false));
                    return reply;
                }
            }
        }
        reply.insert("ok".into(), Value::Bool(true));
        reply.insert("running".into(), Value::Bool(remote.is_some()));
        if let Some(server) = remote.as_ref() {
            reply.insert("url".into(), Value::from(server.url()));
        }
        reply
    }

    /// Runs `cmd` on its own thread, for commands that ask the user for
    /// approval (`merge_task`, `discard_task`): asked from the window thread
    /// they would be refused, since the window must stay free to show the
    /// dialog. The reply is dropped; its effects show in the next frames.
    pub fn control_detached(&self, cmd: &str, args: Value) {
        let message = match args {
            Value::Object(map) => map,
            _ => Message::new(),
        };
        let handler = self.handler.clone();
        let shared = self.shared.clone();
        let cmd = cmd.to_string();
        std::thread::spawn(move || {
            handler.control(&cmd, &message);
            shared.wake();
        });
    }

    /// Every agent in the inbox with its crew handle, read again only after
    /// the inbox or the crew changed.
    pub fn agent_rows(&self) -> Arc<Vec<AgentRow>> {
        let revision = self.agent_revision();
        let mut cache = lock(&self.agents);
        if cache.revision != Some(revision) {
            // Not `control`: that wakes the window, which would read again.
            let reply = self.handler.control("agent_inbox", &Message::new());
            cache.rows = Arc::new(parse_agent_rows(&Value::Object(reply)));
            // Reading assigns handles, which moves the crew revision.
            cache.revision = Some(self.agent_revision());
        }
        Arc::clone(&cache.rows)
    }

    fn agent_revision(&self) -> (u64, u64) {
        self.handler.with_agents(|runtime| (runtime.agents().inbox.revision(), runtime.agents().crew.revision()))
    }

    /// Names workspace `id`; an empty name goes back to the folder name.
    /// Swift's rename sends no event, so neither does this.
    pub fn rename_workspace(&self, id: Id, name: &str) -> bool {
        let renamed = self.handler.update(|state, _, _| {
            state.window_mut().is_some_and(|window| workspaces::rename_workspace(window, id, name))
        });
        self.shared.wake();
        renamed
    }

    /// Closes workspace `id` with its terminals. A pinned workspace and a
    /// window's last one stay. When the shown workspace changes, subscribers
    /// get `workspace_switched`.
    pub fn close_workspace(&self, id: Id) -> Result<(), CloseRefusal> {
        let result = self.handler.update(|state, _, events| {
            let window = state.window_mut().ok_or(CloseRefusal::Unknown)?;
            let window_id = window.id;
            let closing =
                window.workspaces.iter().position(|ws| ws.id == id).map(|at| (at, window.workspaces[at].clone()));
            let shown = workspaces::close_workspace(window, id)?;
            let member = id.to_string();
            // Recently Closed keeps its layout, its place and its group.
            if let Some((index, ws)) = closing {
                let group = state.settings.workspace_group_for_member(&member).map(|group| group.id);
                if let Some(item) = ClosedItem::closing_workspace(&ws, window_id, index, group) {
                    state.closed.push(item);
                }
            }
            // Swift's destroyWorkspace: a closed workspace leaves its group.
            state.settings.remove_workspaces_from_groups(&[member]);
            if let Some(shown) = shown {
                events.workspace_switched(shown);
            }
            Ok(())
        });
        self.shared.wake();
        result
    }

    /// Records a closed tab or pane in Recently Closed.
    pub fn record_closed(&self, item: ClosedItem) {
        self.handler.with_state(|state| state.closed.push(item));
    }

    /// Recently Closed, newest first, without the expired items: (kind,
    /// name, when it closed).
    pub fn recently_closed(&self) -> Vec<(ClosedKind, String, u64)> {
        self.handler.with_state(|state| {
            let lifetime = state.settings.closed_items_lifetime();
            state.closed.expire(closed::now(), lifetime);
            state.closed.newest_first().map(|entry| (entry.item.kind(), entry.item.name(), entry.closed_at)).collect()
        })
    }

    /// Reopens the Recently Closed item at `place` (0 the newest) and
    /// focuses it. An item that cannot come back (its folder is gone) is
    /// dropped, and for the newest the next one is tried. True when one
    /// reopened.
    pub fn reopen_closed(&self, place: usize) -> bool {
        loop {
            let reopened = self.handler.update(|state, frontend, events| {
                let lifetime = state.settings.closed_items_lifetime();
                state.closed.expire(closed::now(), lifetime);
                let item = state.closed.take(place)?;
                Some(reopen_item(state, frontend, events, &item))
            });
            match reopened {
                None => return false,
                Some(Some(tab)) => {
                    if let Some(tab) = tab {
                        self.focus_tab(tab);
                    }
                    self.shared.wake();
                    return true;
                }
                Some(None) if place == 0 => continue,
                Some(None) => return false,
            }
        }
    }

    /// Repaints the windows and wakes the session loop after a change made
    /// through [`GuiCore::handler`].
    pub fn wake(&self) {
        self.shared.wake();
    }

    /// Tabs in the whole app.
    pub fn tab_count(&self) -> usize {
        self.handler.with_state(|state| state.tab_ids().len())
    }

    // MARK: Windows

    /// Every window in order, and the active (key) one.
    pub fn windows(&self) -> WindowList {
        self.handler.with_state(|state| WindowList {
            windows: state
                .windows
                .iter()
                .map(|window| WindowInfo { id: window.id, frame: window.frame, full_screen: window.full_screen })
                .collect(),
            active: state.window().map(|window| window.id),
        })
    }

    /// Makes window `id` the active one, the target of the menu bar, the
    /// palette and untargeted socket commands. True when it changed.
    pub fn activate_window(&self, id: Id) -> bool {
        let changed = self.handler.update(|state, _, events| {
            let Some(index) = state.window_index(id) else { return false };
            if index == state.active_window {
                return false;
            }
            state.active_window = index;
            if let Some(workspace) = state.active_workspace() {
                events.workspace_switched(workspace.id);
            }
            true
        });
        if changed {
            self.shared.wake();
        }
        changed
    }

    /// Records where window `id` is, for the session (see
    /// [`boo_app::Window::frame`]).
    pub fn set_window_frame(&self, id: Id, frame: Option<[f64; 4]>, full_screen: bool) {
        self.handler.with_state(|state| {
            let Some(index) = state.window_index(id) else { return };
            let window = &mut state.windows[index];
            if frame.is_some() {
                window.frame = frame;
            }
            window.full_screen = full_screen;
        });
    }

    /// Closes window `id` and every terminal in it, as Swift tears a closed
    /// window down. False for the last window: closing it quits instead.
    pub fn close_window(&self, id: Id) -> bool {
        let closed = self.handler.update(|state, _, _| state.close_window(id));
        if closed {
            self.shared.wake();
        }
        closed
    }

    /// The tabs in window `id`.
    /// The ids of every tab in window `id`, in workspace and pane order.
    pub fn window_tabs(&self, id: Id) -> Vec<Id> {
        self.handler.with_state(|state| {
            state.window_index(id).map_or_else(Vec::new, |index| {
                state.windows[index]
                    .workspaces
                    .iter()
                    .flat_map(|ws| ws.panes().values())
                    .flat_map(|pane| pane.tabs().iter().map(|tab| tab.id))
                    .collect()
            })
        })
    }

    pub fn window_tab_count(&self, id: Id) -> usize {
        self.handler.with_state(|state| {
            state.window_index(id).map_or(0, |index| {
                state.windows[index].workspaces.iter().flat_map(|ws| ws.panes().values()).map(|p| p.tabs().len()).sum()
            })
        })
    }

    /// Keeps the terminals of `tabs` alive after they close, for Undo Close.
    pub fn keep_for_undo(&self, tabs: &[Id]) {
        self.handler.update(|_, frontend, _| frontend.keep_for_undo(tabs));
    }

    /// Closes a tab (its pane goes with its last tab); the agents hear of it.
    pub fn close_tab(&self, tab: Id) {
        self.handler.update(|state, _, _| state.close_tab(tab));
    }

    /// Shows tab `index` of `pane` and focuses the pane.
    pub fn select_tab(&self, pane: Id, index: usize) {
        self.handler.update(|state, _, events| {
            let Some(ws) = state.active_workspace_mut() else { return };
            let Some(p) = ws.pane_mut(pane) else { return };
            if index < p.tabs().len() {
                p.set_active_tab(index);
            }
            let changed = ws.active_pane_id() != pane;
            // A minimised pane comes back to be shown; a floating one comes to the top.
            ws.restore_minimised(pane);
            ws.raise_floating(pane);
            ws.set_active_pane_id(pane);
            if changed {
                events.focus_changed(pane);
            }
        });
    }

    /// Moves the focused pane's active tab by `delta`, wrapping around.
    pub fn cycle_tab(&self, delta: isize) {
        self.handler.update(|state, _, _| {
            if let Some(ws) = state.active_workspace_mut() {
                crate::actions::cycle_tab(ws, delta);
            }
        });
    }

    /// Replaces the active workspace's split tree, e.g. after a divider drag.
    pub fn set_split_tree(&self, tree: boo_core::split_tree::SplitTree) {
        self.handler.with_state(|state| {
            if let Some(ws) = state.active_workspace_mut() {
                ws.set_split_tree(tree);
            }
        });
    }

    /// A pane in any window or workspace, with its workspace's id and the
    /// running terminals of its tabs: a detached pane draws from this while
    /// another workspace shows.
    pub fn pane_anywhere(&self, pane: Id) -> Option<(Id, boo_core::pane::Pane, HashMap<Id, Arc<Session>>)> {
        self.handler.with_frontend(|state, frontend| {
            let ws = state.windows.iter().flat_map(|w| &w.workspaces).find(|ws| ws.pane(pane).is_some())?;
            let found = ws.pane(pane)?.clone();
            let sessions = found.tabs().iter().filter_map(|tab| Some((tab.id, frontend.session(tab.id)?))).collect();
            Some((ws.id, found, sessions))
        })
    }

    /// Picks a pane's tab in any workspace, without moving focus or switching
    /// workspaces (unlike [`GuiCore::select_tab`]).
    pub fn set_active_tab_anywhere(&self, pane: Id, index: usize) {
        self.handler.update(|state, _, _| {
            let found = state.windows.iter_mut().flat_map(|w| &mut w.workspaces).find_map(|ws| ws.pane_mut(pane));
            if let Some(p) = found.filter(|p| index < p.tabs().len()) {
                p.set_active_tab(index);
            }
        });
        self.shared.wake();
    }

    /// Hands the frontend the Undo Close window from the settings.
    fn apply_retention(handler: &AppHandler) {
        handler.with_frontend(|state, frontend| {
            let seconds = u64::try_from(state.settings.undo_close_seconds()).unwrap_or(0);
            frontend.set_close_retention(std::time::Duration::from_secs(seconds));
        });
    }

    /// Reads terminal reports into the model; true when something changed.
    pub fn tick(&self) -> bool {
        Self::apply_retention(&self.handler);
        self.handler.tick()
    }

    /// Stops serving the socket and saves when `--save` was given.
    pub fn shutdown(&self) -> std::io::Result<()> {
        self.close_approvals();
        self.handler.with_frontend(|_, frontend| frontend.discard_retired());
        if let Some(mut server) = lock(&self.server).take() {
            server.stop();
        }
        if self.save {
            self.handler.save()?;
        }
        #[cfg(unix)]
        boo_app::remote_hosts::shutdown_all();
        Ok(())
    }
}

impl Drop for GuiCore {
    fn drop(&mut self) {
        self.close_approvals();
        self.handler.with_frontend(|_, frontend| frontend.discard_retired());
        if let Some(mut server) = lock(&self.server).take() {
            server.stop();
        }
        if let Some(remote) = lock(&self.remote).take() {
            remote.stop();
        }
        // Remote tunnels end with the app; their shells keep running on the hosts.
        #[cfg(unix)]
        boo_app::remote_hosts::shutdown_all();
    }
}

/// Whether a server answers on `path`: Server::start would take it over.
#[cfg(unix)]
fn socket_in_use(path: &std::path::Path) -> bool {
    std::os::unix::net::UnixStream::connect(path).is_ok()
}

#[cfg(not(unix))]
fn socket_in_use(_path: &std::path::Path) -> bool {
    false
}

/// Screen lines searched for the last command's output.
const CAPTURE_LINES: usize = 5000;

/// The output of the last command `log` saw in `tab`, read off `screen`.
fn last_output(log: &[boo_app::CommandRecord], tab: Id, screen: &str) -> Option<boo_plugin::Capture> {
    let last = log.iter().rev().find(|record| record.tab == tab)?;
    let finished = last.end.is_some();
    let text = boo_core::agents::handoff::output(&last.command, screen, finished)?;
    Some(boo_plugin::Capture {
        text,
        command: Some(last.command.clone()),
        exit_code: last.end.and_then(|(code, _)| code),
        finished,
    })
}

/// Plugin support: settings access and content tabs.
impl GuiCore {
    /// Shell-integration command starts and ends after `seq`.
    pub fn command_log_since(&self, seq: u64) -> Vec<boo_app::CommandRecord> {
        self.handler.with_state(|state| state.command_log_since(seq))
    }

    /// The selection of terminal `tab`, else the output of its last
    /// command (Swift's `selectionOrLastOutput`).
    pub fn capture(&self, tab: Id) -> Option<boo_plugin::Capture> {
        let (selection, screen) = self.handler.with_frontend(|_, frontend| {
            let selection = frontend.session(tab).and_then(|session| session.selection_text());
            (selection, frontend.read_screen(tab, Some(CAPTURE_LINES)))
        });
        if let Some(text) = selection.filter(|text| !text.trim().is_empty()) {
            return Some(boo_plugin::Capture::selection(text));
        }
        last_output(&self.command_log_since(0), tab, &screen?)
    }

    /// Reads the app settings.
    pub fn read_settings<T>(&self, f: impl FnOnce(&AppSettings<MemoryStore>) -> T) -> T {
        self.handler.with_state(|state| f(&state.settings))
    }

    /// Replaces tab `tab`'s content with `state` when both have the same type.
    pub fn set_content(&self, tab: Id, state: ContentState) {
        self.handler.with_state(|app| {
            let Some(at) = app.locate_tab(tab) else { return };
            let Some(pane) = app.windows[at.window].workspaces[at.workspace].pane_mut(at.pane) else { return };
            let same = pane
                .tabs()
                .get(at.tab_index)
                .is_some_and(|t| t.state.content_state.content_type() == state.content_type());
            if same && pane.tabs()[at.tab_index].state.content_state != state {
                pane.update_content_state(at.tab_index, state, |_| None);
            }
        });
        self.shared.wake();
    }

    /// Shows tab `tab`: its window, workspace, pane and the tab itself.
    pub fn focus_tab(&self, tab: Id) -> bool {
        let found = self.handler.update(|state, _, events| {
            let Some(at) = state.locate_tab(tab) else { return false };
            state.active_window = at.window;
            let window = &mut state.windows[at.window];
            if window.active_workspace != Some(at.workspace) {
                window.active_workspace = Some(at.workspace);
                events.workspace_switched(window.workspaces[at.workspace].id);
            }
            let workspace = &mut window.workspaces[at.workspace];
            let changed = workspace.active_pane_id() != at.pane;
            // A minimised pane comes back to be shown; a floating one comes to the top.
            workspace.restore_minimised(at.pane);
            workspace.raise_floating(at.pane);
            workspace.set_active_pane_id(at.pane);
            if changed {
                events.focus_changed(at.pane);
            }
            if let Some(pane) = workspace.pane_mut(at.pane) {
                pane.set_active_tab(at.tab_index);
            }
            true
        });
        self.shared.wake();
        found
    }

    /// Opens `path` in an editor tab with the cursor on `line` (1-based).
    pub fn open_file_at(&self, path: &str, line: usize) -> Option<Id> {
        let tab = self.open_tab(ContentType::Editor, path)?;
        let state = self.handler.with_state(|app| {
            let at = app.locate_tab(tab)?;
            let pane = app.windows[at.window].workspaces[at.workspace].pane(at.pane)?;
            Some(pane.tabs().get(at.tab_index)?.state.content_state.clone())
        });
        if let Some(ContentState::Editor(mut editor)) = state {
            editor.cursor_line = i64::try_from(line.max(1)).unwrap_or(1);
            editor.cursor_column = 1;
            self.set_content(tab, ContentState::Editor(editor));
        }
        Some(tab)
    }

    /// Changes the app settings; every setter writes `settings.json` when saving is on.
    pub fn write_settings<T>(&self, f: impl FnOnce(&mut AppSettings<MemoryStore>) -> T) -> T {
        let result = self.handler.with_state(|state| {
            let result = f(&mut state.settings);
            // Cheap, and keeps new browser tabs on the current home page.
            state.settings.publish_new_tab_url();
            result
        });
        self.shared.wake();
        result
    }

    /// Opens a `kind` tab for `target` in the focused pane, or focuses the tab
    /// of the active workspace already showing it. Returns the tab.
    pub fn open_tab(&self, kind: ContentType, target: &str) -> Option<Id> {
        let tab = self.handler.update(|state, _, events| {
            let ws = state.active_workspace_mut()?;
            for (pane_id, pane) in ws.panes() {
                if let Some(index) = pane
                    .tabs()
                    .iter()
                    .position(|tab| tab.state.content_type == kind && shows(&tab.state.content_state, target))
                {
                    let (pane_id, id) = (*pane_id, pane.tabs()[index].id);
                    let p = ws.pane_mut(pane_id)?;
                    p.set_active_tab(index);
                    if ws.active_pane_id() != pane_id {
                        ws.set_active_pane_id(pane_id);
                        events.focus_changed(pane_id);
                    }
                    return Some(id);
                }
            }
            let pane_id = ws.active_pane_id();
            let folder = std::path::Path::new(target).parent().map(|p| p.to_string_lossy().into_owned());
            let pane = ws.pane_mut(pane_id)?;
            let index = pane.add_tab_of(kind, folder.as_deref().unwrap_or("/"), None);
            let tab = pane.tabs().get(index)?.id;
            let state = match kind {
                ContentType::Browser => ContentState::Browser(BrowserContentState {
                    title: target.to_string(),
                    url: target.to_string(),
                    ..BrowserContentState::default()
                }),
                _ => ContentState::for_file(target, kind)?,
            };
            let t = pane.tab_mut(index)?;
            t.state.title = state.title().to_string();
            t.state.content_state = state;
            Some(tab)
        });
        self.shared.wake();
        tab
    }

    /// Opens `url` in a new browser tab of the focused pane, even when another
    /// tab shows it (Swift's New Browser Tab), and selects it.
    pub fn new_browser_tab(&self, url: &str) -> Option<Id> {
        let tab = self.handler.update(|state, _, _| {
            let ws = state.active_workspace_mut()?;
            let pane_id = ws.active_pane_id();
            let pane = ws.pane_mut(pane_id)?;
            let index = pane.add_tab_of(ContentType::Browser, "/", None);
            let t = pane.tab_mut(index)?;
            t.state.content_state = ContentState::Browser(BrowserContentState {
                title: ContentType::Browser.default_tab_title().to_string(),
                url: url.to_string(),
                ..BrowserContentState::default()
            });
            t.state.title = t.state.content_state.title().to_string();
            Some(t.id)
        });
        self.shared.wake();
        tab
    }
}

/// Opens a Recently Closed item again. Some with the tab to focus when it
/// came back, None when it cannot (its folder is gone).
fn reopen_item(
    state: &mut AppState,
    frontend: &mut dyn Frontend,
    events: &Events,
    item: &ClosedItem,
) -> Option<Option<Id>> {
    if let ClosedItem::Workspace { window, index, group, .. } = item {
        let mut ws = item.reopen_workspace(&|path| std::path::Path::new(path).exists())?;
        if state.windows.iter().flat_map(|w| &w.workspaces).any(|open| open.id == ws.id) {
            ws.id = Id::new();
        }
        let id = ws.id;
        let tab = ws.pane(ws.active_pane_id()).and_then(|pane| pane.active_tab_id());
        if let Some(place) = state.windows.iter().position(|w| w.id == *window) {
            state.active_window = place;
        }
        let w = state.window_mut()?;
        let at = (*index).min(w.workspaces.len());
        w.workspaces.insert(at, ws);
        w.active_workspace = Some(at);
        if let Some(group) = group.as_deref().filter(|g| state.settings.workspace_group(g).is_some()) {
            state.settings.assign_workspace(&id.to_string(), Some(group));
        }
        events.workspace_switched(id);
        return Some(tab);
    }
    let workspace = item.workspace();
    let open = state.windows.iter().position(|w| w.workspaces.iter().any(|ws| ws.id == workspace));
    let ws = match open {
        Some(place) => {
            state.active_window = place;
            let w = &mut state.windows[place];
            let at = w.workspaces.iter().position(|ws| ws.id == workspace)?;
            if w.active_workspace != Some(at) {
                w.active_workspace = Some(at);
                events.workspace_switched(workspace);
            }
            &mut w.workspaces[at]
        }
        // Its workspace closed as well: the tab comes back in the focused one.
        None => state.active_workspace_mut()?,
    };
    let tab = item.reopen(ws)?;
    // Terminals kept alive since the close come back with their processes.
    for id in item.tab_ids() {
        frontend.revive_terminal(id);
    }
    Some(Some(tab))
}

/// Whether `state` shows `target` (its file, or its URL).
fn shows(state: &ContentState, target: &str) -> bool {
    match state {
        ContentState::Browser(b) => b.url == target,
        other => other.file_path().as_deref() == Some(target),
    }
}

/// The `list_shortcuts` reply: every command with its menu and the shortcut it
/// has now in the live keymap (`shortcut` empty when unbound), for `boo shortcuts`.
fn list_shortcuts() -> Message {
    let mac = cfg!(target_os = "macos");
    let rows: Vec<Value> = crate::keymap::current()
        .entries()
        .into_iter()
        .map(|entry| {
            let label = boo_plugin::Shortcut::parse(&entry.spec).map(|s| s.label(mac)).unwrap_or_default();
            serde_json::json!({
                "id": entry.id,
                "title": entry.title,
                "menu": entry.menu,
                "shortcut": entry.spec,
                "label": label,
                "default": entry.default_spec,
            })
        })
        .collect();
    let mut reply = Message::new();
    reply.insert("ok".into(), Value::Bool(true));
    reply.insert("shortcuts".into(), Value::Array(rows));
    reply
}

#[cfg(test)]
mod capture_tests {
    use super::*;

    #[test]
    fn last_output_reads_the_tabs_last_command() {
        let tab = Id::new();
        let other = Id::new();
        let log = vec![
            boo_app::CommandRecord { seq: 1, tab, command: "make".into(), end: None },
            boo_app::CommandRecord { seq: 2, tab, command: "make".into(), end: Some((Some(2), 0.5)) },
            boo_app::CommandRecord { seq: 3, tab: other, command: "ls".into(), end: None },
        ];
        let screen = "$ make\nerror: boom\n$";
        let captured = last_output(&log, tab, screen).unwrap();
        assert_eq!(captured.text, "error: boom");
        assert_eq!(captured.command.as_deref(), Some("make"));
        assert_eq!(captured.exit_code, Some(2));
        assert!(captured.finished);
        assert!(last_output(&log, Id::new(), screen).is_none());
    }
}
