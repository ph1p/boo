//! The app behind the window: a [`boo_app::AppHandler`] serving the Boo socket,
//! with real terminals. The window draws from it and routes its own actions
//! through it, so the socket and the GUI see one model. Runs without a window
//! too, which is how the tests drive it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use boo_app::integration::Integration;
use boo_app::pty::Waker;
use boo_app::remote_control::RemoteControl;
use boo_app::{AppHandler, AppState, BooPaths, Events, Frontend, LoadOptions, PtyFrontend, TerminalEvent};
use boo_core::closed::{self, ClosedItem, ClosedKind};
use boo_core::content::{BrowserContentState, ContentState, ContentType};
use boo_core::settings::{AppSettings, MemoryStore, SidebarPosition, WorkspaceBranch, WorkspacesSlot};
use boo_core::sidebar_layout::{SidebarLayout, WORKSPACES};
use boo_core::workspace::Workspace;
use boo_core::{Id, Size};
use boo_ipc::server::{Config, Handler, Server};
use boo_ipc::Message;
use boo_term::{Session, TermSize};
use serde_json::Value;

use crate::workspaces::{self, parse_agent_rows, AgentRow, CloseRefusal, WorkspaceInfo};

mod frontend;
mod pace;
mod tabs;
#[cfg(test)]
mod tests;
mod windows;
mod workspace_ops;

use pace::Pacer;
use tabs::list_shortcuts;
pub use tabs::TerminalShell;
use workspace_ops::shows;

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
    /// Write settings and the session back. `boo-gui` turns it on unless it
    /// runs from a cargo build folder, so a dev build never overwrites the
    /// installed app's session.
    pub save: bool,
    /// The shell to run instead of the user's default.
    pub shell: Option<String>,
}

impl Options {
    pub fn new(paths: BooPaths) -> Self {
        Self { paths, socket: None, session: None, save: false, shell: None }
    }
}

/// Asks for a frame after the given delay.
type Repaint = Arc<dyn Fn(Duration) + Send + Sync>;

/// State the window and the core's threads share.
struct Shared {
    /// Redraws the window after a delay; unset until the window exists.
    repaint: Mutex<Option<Repaint>>,
    /// Spreads out the redraws programs cause.
    pacer: Mutex<Pacer>,
    /// No Boo window has the keyboard.
    away: AtomicBool,
    /// The panes' area, for directional focus and `get_layout` frames.
    container: Mutex<Size>,
    /// The grid new shells start with: the focused pane's last size.
    grid: Mutex<TermSize>,
    /// Text programs copied (OSC 52), for the window's clipboard.
    clipboard: Mutex<Vec<String>>,
    /// Tabs whose program asked to read the clipboard (OSC 52).
    clipboard_reads: Mutex<Vec<Id>>,
    /// The last tab's program exited: the window closes.
    quit: AtomicBool,
}

impl Shared {
    /// Redraws at once: the user did something.
    fn wake(&self) {
        self.repaint_after(Duration::ZERO);
    }

    /// Redraws for terminal output or a model change, which can come far
    /// faster than anyone can see: at most [`pace::FOCUSED`] apart.
    fn wake_paced(&self) {
        let interval = if self.away.load(Ordering::Relaxed) { pace::AWAY } else { pace::FOCUSED };
        let delay = lock(&self.pacer).delay(Instant::now(), interval);
        self.repaint_after(delay);
    }

    fn repaint_after(&self, delay: Duration) {
        if let Some(repaint) = lock(&self.repaint).as_ref() {
            repaint(delay);
        }
    }
}

/// Writes the hooks and shell integration off the main thread: the files
/// are small, but a home on a network drive can be slow.
fn sync_integration(integration: Integration, agents_enabled: bool) {
    std::thread::spawn(move || {
        for problem in integration.sync(agents_enabled) {
            eprintln!("boo-gui: agent integration: {problem}");
        }
    });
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
    /// When the session was last checked for an autosave.
    autosaved: Mutex<std::time::Instant>,
    agents: Mutex<AgentCache>,
    /// The Remote Control server while it runs.
    remote: Mutex<Option<RemoteControl>>,
    /// Why the socket is not served, if it is not.
    pub socket_error: Option<String>,
    /// Hooks and shell integration, kept in step with the agents switch.
    /// None for a socket other than the installed app's: a dev build must
    /// not point `~/.boo/bin/boo` at itself.
    integration: Option<Integration>,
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
            pacer: Mutex::default(),
            away: AtomicBool::new(false),
            container: Mutex::new(Size::new(1000.0, 1000.0)),
            grid: Mutex::new(TermSize::default()),
            clipboard: Mutex::new(Vec::new()),
            clipboard_reads: Mutex::new(Vec::new()),
            quit: AtomicBool::new(false),
        });
        let wake_shared = Arc::clone(&shared);
        let waker: Waker = Arc::new(move || wake_shared.wake_paced());
        let load = LoadOptions { save: options.save, session_file: options.session.clone() };
        // Only the unix daemon setup below changes it.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut state = AppState::load(options.paths.clone(), &load);
        // Also synced every frame; set here so startup logs before the first.
        boo_core::log::set_enabled(state.settings.debug_logging());
        boo_core::debug_log!("startup", "state loaded at {}ms", boo_core::log::since_start());
        let mut pty = PtyFrontend::new(Some(socket.clone())).with_waker(waker);
        if let Some(shell) = &options.shell {
            pty = pty.with_shell(shell.clone());
        }
        // New browser tabs open on the home page.
        state.settings.publish_new_tab_url();
        // Terminals run in the background boo-server, next to this executable, so they outlive the app.
        #[cfg(unix)]
        if state.settings.persistent_terminals() {
            if let Some(daemon) =
                std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join("boo-server")))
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
        let integration = (socket == options.paths.socket_path()).then(|| {
            let programs = std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from));
            Integration::new(options.paths.home(), programs)
                .with_copilot_home(std::env::var_os("COPILOT_HOME").map(PathBuf::from))
        });
        if let Some(integration) = &integration {
            sync_integration(integration.clone(), handler.with_state(|s| s.settings.agents_enabled()));
        }
        let observer_shared = Arc::clone(&shared);
        handler.observe(move || observer_shared.wake_paced());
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
        boo_core::debug_log!("startup", "core ready at {}ms", boo_core::log::since_start());
        Ok(GuiCore {
            handler,
            server: Mutex::new(server),
            shared,
            socket,
            save: options.save,
            autosaved: Mutex::new(Instant::now()),
            agents: Mutex::default(),
            remote: Mutex::new(None),
            socket_error,
            integration,
        })
    }

    pub fn handler(&self) -> &Arc<AppHandler> {
        &self.handler
    }

    /// The socket path the terminals get as `BOO_SOCK`.
    pub fn socket(&self) -> &std::path::Path {
        &self.socket
    }

    /// Redraws the window after terminal output and model changes, once the
    /// delay it is given has passed.
    pub fn set_repaint(&self, repaint: impl Fn(Duration) + Send + Sync + 'static) {
        *lock(&self.shared.repaint) = Some(Arc::new(repaint));
    }

    /// Whether no Boo window has the keyboard: output then redraws less often.
    pub fn set_away(&self, away: bool) {
        self.shared.away.store(away, Ordering::Relaxed);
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

    /// Tabs whose program asked to read the clipboard since the last call.
    pub fn take_clipboard_reads(&self) -> Vec<Id> {
        std::mem::take(&mut *lock(&self.shared.clipboard_reads))
    }

    /// Answers the clipboard read of `tab`: `Some(text)` allows it, `None`
    /// denies it with an empty clipboard.
    pub fn answer_clipboard_read(&self, tab: Id, text: Option<&str>) {
        self.handler.with_frontend(|_, frontend| frontend.answer_clipboard_read(tab, text));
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
            let own = workspace.as_ref().map(|ws| &ws.settings);
            let sidebar_left = state.settings.effective_settings(own).sidebar_position == SidebarPosition::Left;
            let mode = state.settings.workspace_branch();
            // One cache lock for every workspace; none at all with branches off.
            let mut git = (mode != WorkspaceBranch::Off).then(crate::workspaces::branch::lookup).flatten();
            let pull_requests = state.settings.pull_request_status();
            let info = |ws| {
                let mut branch = git.as_mut().and_then(|git| crate::workspaces::Branch::of(ws, mode, git));
                if let Some(branch) = branch.as_mut().filter(|_| pull_requests) {
                    let shared = Arc::clone(&self.shared);
                    branch.pull_request =
                        crate::workspaces::pull_request::lookup(&branch.folder, &branch.name, move || shared.wake());
                }
                WorkspaceInfo::of(ws, branch)
            };
            Snapshot {
                workspace,
                sessions,
                workspaces: window.map(|w| w.workspaces.iter().map(info).collect()).unwrap_or_default(),
                active: window.and_then(|w| w.active_workspace),
                sidebar_visible: window.is_some_and(|w| w.sidebar_visible),
                sidebar_width: state.settings.sidebar_width() as f32,
                sidebar_left,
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
}

impl Drop for GuiCore {
    fn drop(&mut self) {
        // tmux sessions outlive the app: detach, so tmux keeps them.
        boo_app::tmux::detach_all();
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
