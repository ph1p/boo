//! The socket's control commands (`Command::Control`), as Swift's
//! `WindowManager.dispatchAppWide` and `MainWindowController.handleIPCCommand`
//! run them. Reply keys and error texts match Swift's.

use crate::events::Events;
use crate::frontend::Frontend;
use crate::state::{AppState, Window};
use crate::themes;
use boo_core::content::{ContentType, PanelInfo, PluginViewContentState};
use boo_core::pane::{Pane, Tab, TabState};
use boo_core::path::expanding_tilde;
use boo_core::recipe;
use boo_core::settings::NewTabCwdMode;
use boo_core::sidebar_layout::WORKSPACES;
use boo_core::sync::lock;
use boo_core::workspace::groups::group_for_member;
use boo_core::workspace::{FloatRect, SidebarWorkspaceState, Workspace};
use boo_core::{Id, PaneDirection, Rect, SplitDirection, SplitTree};
use boo_ipc::server::{error_reply, ok_reply};
use boo_ipc::{Message, MessageExt};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

/// Panes and tabs opened over the socket by a caller inside Boo, mapped to
/// the tab that opened them. An agent may close only what it opened; callers
/// outside Boo (no token) are not limited.
static OPENED: LazyLock<Mutex<HashMap<Id, Id>>> = LazyLock::new(Mutex::default);

fn record_opened(id: Id, opener: Id) {
    lock(&OPENED).insert(id, opener);
}

fn opened_by(id: Id) -> Option<Id> {
    lock(&OPENED).get(&id).copied()
}

fn forget_opened(id: Id) {
    lock(&OPENED).remove(&id);
}

/// Drops entries whose pane or tab is gone.
fn prune_opened(state: &AppState) {
    let mut live = HashSet::new();
    for window in &state.windows {
        for workspace in &window.workspaces {
            for pane in workspace.panes().values() {
                live.insert(pane.id);
                live.extend(pane.tabs().iter().map(|tab| tab.id));
            }
        }
    }
    lock(&OPENED).retain(|id, _| live.contains(id));
}

/// Whether `caller` may close something `opener` opened: only its own.
fn may_close(caller: Id, opener: Option<Id>) -> bool {
    opener == Some(caller)
}

/// Most lines `get_screen` returns.
pub const MAX_SCREEN_LINES: i64 = 5000;

/// Smallest pane side when resizing, Swift's `SplitContainerView.minPaneDimension`.
pub const MIN_PANE_DIMENSION: f64 = 80.0;

/// Swift's `OrchestratorGate.browserCommands`.
pub const BROWSER_COMMANDS: &[&str] = &[
    "browser_open",
    "browser_navigate",
    "browser_read",
    "browser_screenshot",
    "browser_console",
    "browser_click",
    "browser_type",
    "browser_eval",
    "browser_list",
    "browser_close",
    "browser_viewport",
];

/// The commands [`dispatch`] implements on the model.
pub const SUPPORTED_COMMANDS: &[&str] = &[
    "set_theme",
    "toggle_sidebar",
    "switch_workspace",
    "new_tab",
    "remote_open",
    "new_workspace",
    "new_window",
    "send_text",
    "get_workspaces",
    "agent_idle",
    "get_state",
    "get_screen",
    "send_key",
    "select_pane",
    "select_tab",
    "review_changes",
    "split_pane",
    "open_panel",
    "save_layout",
    "forget_layout",
    "revert_layout",
    "close_pane",
    "focus_pane",
    "resize_pane",
    "swap_pane",
    "zoom_pane",
    "equalize_splits",
    "float_pane",
    "dock_pane",
    "minimise_pane",
    "restore_pane",
    "move_floating_pane",
    "get_layout",
    "whoami",
    "move_workspace_to_new_window",
    "move_workspace_to_window",
    "merge_all_windows",
];

type Reply = Result<Message, Message>;

fn fail(text: impl Into<String>) -> Message {
    error_reply(text)
}

/// Runs one control command and returns its reply. Terminals of tabs that
/// appeared on screen are started, those of closed tabs stopped.
pub fn dispatch(
    state: &mut AppState,
    frontend: &mut dyn Frontend,
    events: &Events,
    cmd: &str,
    message: &Message,
) -> Message {
    let message = &current_pane(state, frontend, message);
    let reply = {
        let mut control = Control { state: &mut *state, frontend: &mut *frontend, events };
        control.run(cmd, message).unwrap_or_else(|error| error)
    };
    sync_terminals(state, frontend);
    prune_opened(state);
    reply
}

/// `message` with a stale `pane_id` replaced. A shell's `BOO_PANE_ID` is fixed
/// at spawn, but Undo Close can bring its tab back in another pane (a closed
/// pane reopens under a new id), so a `pane_id` equal to the pane the caller's
/// terminal started in names the pane its tab is in now.
fn current_pane(state: &AppState, frontend: &dyn Frontend, message: &Message) -> Message {
    let caller = message.str("token").and_then(|token| frontend.tab_for_token(token));
    let spawned = caller.and_then(|tab| frontend.spawn_pane(tab));
    rebase_pane(state, caller.zip(spawned), message)
}

/// [`current_pane`] for a caller known as `(tab, pane it started in)`.
fn rebase_pane(state: &AppState, caller: Option<(Id, Id)>, message: &Message) -> Message {
    let mut message = message.clone();
    let Some((tab, spawned)) = caller else { return message };
    if message.str("pane_id").and_then(|raw| raw.parse::<Id>().ok()) != Some(spawned) {
        return message;
    }
    if let Some(location) = state.locate_tab(tab).filter(|location| location.pane != spawned) {
        message.insert("pane_id".into(), json!(location.pane.to_string()));
    }
    message
}

/// Starts a terminal for each terminal tab of every window's shown
/// workspace, and stops terminals whose tab is gone. Background workspaces
/// get theirs when next shown, as in Swift.
pub fn sync_terminals(state: &mut AppState, frontend: &mut dyn Frontend) {
    let mut live = HashSet::new();
    let mut start = Vec::new();
    for window in &state.windows {
        for (index, workspace) in window.workspaces.iter().enumerate() {
            let shown = window.active_workspace == Some(index);
            for pane in workspace.panes().values() {
                for tab in pane.tabs() {
                    live.insert(tab.id);
                    if shown && tab.content_type() == ContentType::Terminal && !frontend.has_terminal(tab.id) {
                        start.push((tab.id, pane.id, tab.working_directory().to_string()));
                    }
                }
            }
        }
    }
    for (tab, pane, cwd) in start {
        crate::launch::prepare(state, frontend, tab, &cwd);
        frontend.open_terminal_in(tab, pane, &cwd, None);
    }
    for tab in frontend.terminals() {
        if !live.contains(&tab) {
            frontend.close_terminal(tab);
        }
    }
}

struct Control<'a> {
    state: &'a mut AppState,
    frontend: &'a mut dyn Frontend,
    events: &'a Events,
}

impl Control<'_> {
    fn run(&mut self, cmd: &str, message: &Message) -> Reply {
        if let Some(reply) = self.app_wide(cmd, message) {
            return reply;
        }
        if let Some(reply) = self.frontend.handle_command(cmd, message) {
            return Ok(reply);
        }
        // A GUI frontend answers this above; headless Boo has no keymap.
        if cmd == "list_shortcuts" {
            let mut reply = Message::new();
            reply.insert("ok".into(), Value::Bool(true));
            reply.insert("shortcuts".into(), Value::Array(Vec::new()));
            reply.insert("headless".into(), Value::Bool(true));
            return Ok(reply);
        }
        if self.state.window().is_none() {
            return Err(fail("no window"));
        }
        match cmd {
            "set_theme" => self.set_theme(message),
            "toggle_sidebar" => self.toggle_sidebar(),
            "switch_workspace" => self.switch_workspace(message),
            "new_tab" => self.new_tab(message),
            "remote_open" => self.remote_open(message),
            "new_workspace" => self.new_workspace(message),
            "new_window" => self.new_window(),
            "send_text" => self.send_text(message),
            "get_workspaces" => Ok(self.workspaces()),
            "agent_idle" => self.agent_idle(message),
            "get_state" => Ok(self.get_state()),
            "get_screen" => self.get_screen(message),
            "send_key" => self.send_key(message),
            "select_pane" => self.select_pane(message),
            "select_tab" => self.select_tab(message),
            "review_changes" => self.review_changes(message),
            "split_pane" => self.split_pane(message),
            "open_panel" => self.open_panel(message),
            "save_layout" => self.save_layout(message),
            "forget_layout" => self.forget_layout(message),
            "revert_layout" => self.revert_layout(message),
            "close_pane" => self.close_pane(message),
            "focus_pane" => self.focus_pane(message),
            "resize_pane" => self.resize_pane(message),
            "swap_pane" => self.swap_pane(message),
            "zoom_pane" => self.zoom_pane(message),
            "equalize_splits" => self.equalize_splits(message),
            "float_pane" => self.float_pane(message),
            "dock_pane" => self.dock_pane(message),
            "minimise_pane" => self.minimise_pane(message),
            "restore_pane" => self.restore_pane(message),
            "move_floating_pane" => self.move_floating_pane(message),
            "get_layout" => self.get_layout(message),
            "whoami" => self.whoami(message),
            "move_workspace_to_new_window" => self.move_workspace_to_new_window(message),
            "move_workspace_to_window" => self.move_workspace_to_window(message),
            "merge_all_windows" => Ok(self.merge_all_windows()),
            _ => Err(fail(format!("unknown control command: {cmd}"))),
        }
    }

    // MARK: App-wide (WindowManager.dispatchAppWide)

    fn app_wide(&mut self, cmd: &str, message: &Message) -> Option<Reply> {
        let tab_id = message.str("tab_id").and_then(|raw| raw.parse::<Id>().ok());
        match cmd {
            "get_layout" if message.str("scope") == Some("app") => Some(Ok(self.app_layout())),
            "get_screen" => {
                let tab = tab_id?;
                Some(self.read_tab(tab, message))
            }
            _ if BROWSER_COMMANDS.contains(&cmd) => Some(Err(fail(format!("{cmd} is not available in headless Boo")))),
            _ => None,
        }
    }

    fn app_layout(&self) -> Message {
        let windows: Vec<Value> = self
            .state
            .windows
            .iter()
            .enumerate()
            .map(|(window_index, window)| {
                let workspaces: Vec<Value> = window
                    .workspaces
                    .iter()
                    .enumerate()
                    .map(|(index, workspace)| {
                        json!({
                            "id": workspace.id.to_string(),
                            "name": workspace.display_name(),
                            "folder": workspace.folder_path,
                            "active": window.active_workspace == Some(index),
                            "panes": pane_list(workspace, false),
                        })
                    })
                    .collect();
                json!({ "active": window_index == self.state.active_window, "workspaces": workspaces })
            })
            .collect();
        let mut reply = ok_reply();
        reply.insert("scope".into(), json!("app"));
        reply.insert("windows".into(), json!(windows));
        reply.insert("attention".into(), json!(0));
        reply.insert("orchestrator".into(), json!({ "running": false, "pane_id": null, "tab_id": null }));
        reply
    }

    fn read_tab(&self, tab: Id, message: &Message) -> Reply {
        if !self.frontend.has_terminal(tab) {
            return Err(fail("no open terminal tab with that tab_id"));
        }
        let lines = screen_lines(message);
        let text = self.frontend.read_screen(tab, lines).unwrap_or_default();
        let (title, cwd) = self.tab_title_and_cwd(tab);
        let mut reply = ok_reply();
        reply.insert("tab_id".into(), json!(tab.to_string()));
        reply.insert("text".into(), json!(text));
        reply.insert("title".into(), json!(title));
        reply.insert("cwd".into(), json!(cwd));
        Ok(reply)
    }

    fn tab_title_and_cwd(&self, tab: Id) -> (String, String) {
        let Some(location) = self.state.locate_tab(tab) else { return (String::new(), String::new()) };
        let workspace = &self.state.windows[location.window].workspaces[location.workspace];
        workspace
            .pane(location.pane)
            .and_then(|pane| pane.tabs().get(location.tab_index))
            .map(|tab| (tab.title().to_string(), tab.working_directory().to_string()))
            .unwrap_or_default()
    }

    // MARK: Window helpers

    fn window(&self) -> &Window {
        &self.state.windows[self.state.active_window]
    }

    fn window_mut(&mut self) -> &mut Window {
        let index = self.state.active_window;
        &mut self.state.windows[index]
    }

    fn workspace(&self, index: usize) -> &Workspace {
        &self.window().workspaces[index]
    }

    fn workspace_mut(&mut self, index: usize) -> &mut Workspace {
        &mut self.window_mut().workspaces[index]
    }

    /// The tab a request came from, by its `BOO_TOKEN`; None outside Boo.
    fn caller(&self, message: &Message) -> Option<Id> {
        message.str("token").and_then(|token| self.frontend.tab_for_token(token))
    }

    /// Side that splits `pane` along its longer edge, from its frame in the
    /// container; right when the frame is unknown.
    /// Where a new pane goes: `direction` (default right), or the roomiest
    /// side of `pane` for "auto".
    fn split_edge(&self, message: &Message, workspace: usize, pane: Id) -> Result<PaneDirection, Message> {
        match message.get("direction") {
            None => Ok(PaneDirection::Right),
            Some(_) if message.str("direction") == Some("auto") => Ok(self.best_fit(workspace, pane)),
            Some(_) => direction(message),
        }
    }

    fn best_fit(&self, workspace: usize, pane: Id) -> PaneDirection {
        let size = self.frontend.container_size();
        let frames = self.workspace(workspace).split_tree().leaf_frames(Rect::new(0.0, 0.0, size.width, size.height));
        frames.iter().find(|(id, _)| *id == pane).map_or(PaneDirection::Right, |(_, frame)| fit_direction(*frame))
    }

    /// Swift's `ipcTargetPane`: `pane_id` in any workspace of this window,
    /// else the active pane.
    fn target_pane(&self, message: &Message) -> Result<(usize, Id), Message> {
        if let Some(raw) = message.str("pane_id") {
            let id = raw.parse::<Id>().map_err(|_| fail("pane not found"))?;
            let index = self.window().workspace_containing_pane(id).ok_or_else(|| fail("pane not found"))?;
            return Ok((index, id));
        }
        let index = self.window().active_workspace.ok_or_else(|| fail("no active workspace"))?;
        Ok((index, self.workspace(index).active_pane_id()))
    }

    /// Swift's `ipcOnScreenPane`: the target, if in the shown workspace.
    fn on_screen_pane(&self, message: &Message) -> Result<(usize, Id), Message> {
        let (index, pane) = self.target_pane(message)?;
        if self.window().active_workspace != Some(index) {
            return Err(fail("pane is in a background workspace; switch to it first"));
        }
        Ok((index, pane))
    }

    fn active_tab_of(&self, workspace: usize, pane: Id) -> Option<Id> {
        self.workspace(workspace).pane(pane).and_then(|pane| pane.active_tab()).map(|tab| tab.id)
    }

    /// The running terminal of a pane's active tab.
    fn terminal_of(&self, workspace: usize, pane: Id) -> Result<Id, Message> {
        self.active_tab_of(workspace, pane)
            .filter(|tab| self.frontend.has_terminal(*tab))
            .ok_or_else(|| fail("pane has no running terminal"))
    }

    /// Focuses a pane; a minimised one comes back and a floating one to the top.
    fn focus(&mut self, workspace: usize, pane: Id) {
        let ws = self.workspace_mut(workspace);
        if ws.zoomed_pane_id().is_some_and(|zoomed| zoomed != pane) {
            ws.set_zoomed_pane_id(None);
        }
        let changed = ws.active_pane_id() != pane;
        // A minimised pane comes back to be focused; a floating one comes to the top.
        ws.restore_minimised(pane);
        ws.raise_floating(pane);
        ws.set_active_pane_id(pane);
        if changed {
            self.events.focus_changed(pane);
        }
    }

    fn activate_workspace(&mut self, index: usize) {
        let window = self.window_mut();
        let changed = window.active_workspace != Some(index);
        window.active_workspace = Some(index);
        if changed {
            let id = window.workspaces[index].id;
            self.events.workspace_switched(id);
        }
    }

    fn home(&self) -> String {
        self.state.paths.home().to_string_lossy().into_owned()
    }

    fn inherit_cwd(&self) -> bool {
        self.state.settings.new_tab_cwd_mode() == NewTabCwdMode::SamePath
    }

    // MARK: Window commands (MainWindowController+IPC)

    fn set_theme(&mut self, message: &Message) -> Reply {
        let name = message.str("name").ok_or_else(|| fail("missing theme name"))?;
        if !themes::exists(name) {
            return Err(fail(format!("unknown theme: {name}")));
        }
        self.state.set_theme(name, self.events);
        let mut reply = ok_reply();
        reply.insert("theme".into(), json!(name));
        Ok(reply)
    }

    fn toggle_sidebar(&mut self) -> Reply {
        let window = self.window_mut();
        window.sidebar_visible = !window.sidebar_visible;
        let visible = window.sidebar_visible;
        let mut reply = ok_reply();
        reply.insert("visible".into(), json!(visible));
        Ok(reply)
    }

    fn switch_workspace(&mut self, message: &Message) -> Reply {
        let index = if let Some(index) = message.int("index") {
            usize::try_from(index)
                .ok()
                .filter(|index| *index < self.window().workspaces.len())
                .ok_or_else(|| fail("index out of range"))?
        } else if let Some(id) = message.str("id") {
            self.window()
                .workspaces
                .iter()
                .position(|workspace| workspace.id.to_string() == id)
                .ok_or_else(|| fail(format!("workspace not found: {id}")))?
        } else {
            return Err(fail("missing index or id"));
        };
        self.activate_workspace(index);
        let mut reply = ok_reply();
        reply.insert("index".into(), json!(index));
        Ok(reply)
    }

    fn new_tab(&mut self, message: &Message) -> Reply {
        let index = self.window().active_workspace.ok_or_else(|| fail("no active pane"))?;
        let workspace = self.workspace(index);
        // Never into a pane of plugin panels.
        let pane_id = workspace.tab_pane_id();
        let cwd = message.str("cwd").map_or_else(|| workspace.folder_path.clone(), str::to_string);
        let command = launch_command(message);
        self.focus(index, pane_id);
        let pane = self.workspace_mut(index).pane_mut(pane_id).ok_or_else(|| fail("no active pane"))?;
        let tab_index = pane.add_tab(&cwd, None);
        let tab = pane.tabs()[tab_index].id;
        if let Some(caller) = self.caller(message) {
            record_opened(tab, caller);
        }
        crate::launch::prepare(self.state, self.frontend, tab, &cwd);
        self.frontend.open_terminal_in(tab, pane_id, &cwd, command.as_deref());
        let mut reply = ok_reply();
        reply.insert("tab_id".into(), json!(tab.to_string()));
        Ok(reply)
    }

    /// A tab whose shell runs on `host` (an SSH destination): in the terminal
    /// `terminal_id` of the host's `boo-ptyd` when given, else in a new login
    /// shell in `cwd` (the host's default directory when absent). The tunnel
    /// starts if it is not up; the tab connects as soon as it is.
    #[cfg(not(unix))]
    fn remote_open(&mut self, _message: &Message) -> Reply {
        Err(fail("remote hosts need a Unix system"))
    }

    #[cfg(unix)]
    fn remote_open(&mut self, message: &Message) -> Reply {
        let host = message.str("host").ok_or_else(|| fail("missing host"))?;
        if !crate::remote_hosts::valid_host(host) {
            return Err(fail(format!("invalid host: {host:?}")));
        }
        let index = self.window().active_workspace.ok_or_else(|| fail("no active pane"))?;
        let pane_id = self.workspace(index).tab_pane_id();
        self.focus(index, pane_id);
        let local = self.workspace(index).folder_path.clone();
        let pane = self.workspace_mut(index).pane_mut(pane_id).ok_or_else(|| fail("no active pane"))?;
        let tab_index = pane.add_tab(&local, Some(host));
        let tab = pane.tabs()[tab_index].id;
        let terminal = message.str("terminal_id").filter(|id| !id.is_empty()).map(str::to_string);
        let cwd = message.str("cwd").filter(|cwd| !cwd.is_empty()).map(str::to_string);
        crate::pty::set_remote_spec(tab, crate::pty::RemoteSpec { host: host.to_string(), cwd });
        if let Some(terminal) = terminal {
            crate::pty::set_terminal_id(tab, terminal);
        }
        if let Some(caller) = self.caller(message) {
            record_opened(tab, caller);
        }
        self.frontend.open_terminal_in(tab, pane_id, &local, None);
        let mut reply = ok_reply();
        reply.insert("tab_id".into(), json!(tab.to_string()));
        Ok(reply)
    }

    fn new_workspace(&mut self, message: &Message) -> Reply {
        let path = message.str("path").map_or_else(|| self.home(), str::to_string);
        let home = self.home();
        let use_layout = message.bool("layout") != Some(false);
        let plan = use_layout
            .then(|| recipe::saved_layout(&self.state.paths.layouts_dir(), &path, &home)?.plan_at(&path, &home).ok())
            .flatten();
        let (workspace, launches) = match plan {
            Some(plan) => {
                let (mut workspace, planned) = plan.workspace();
                // A global layout's sidebar is the settings' one: the new
                // workspace follows it instead of copying it.
                if !recipe::layout_path(&self.state.paths.layouts_dir(), Some(&path), &home).exists() {
                    workspace.sidebar_layout = None;
                }
                // Keep the folder as given, like a workspace without a layout.
                workspace.folder_path = path;
                (workspace, crate::tasks::launches(planned, self.frontend.shell_syntax()))
            }
            None => (Workspace::new(path, SidebarWorkspaceState::default()), Vec::new()),
        };
        let laid_out = workspace.panes().len() > 1 || !launches.is_empty();
        let window = self.window_mut();
        window.workspaces.push(workspace);
        let index = window.workspaces.len() - 1;
        self.activate_workspace(index);
        for (tab, pane, cwd, command) in launches {
            self.frontend.open_terminal_in(tab, pane, &cwd, Some(&command));
        }
        let mut reply = ok_reply();
        reply.insert("layout".into(), json!(laid_out));
        Ok(reply)
    }

    /// `save_layout`: new workspaces in this workspace's folder (or, with
    /// `scope: "global"`, every folder without its own) open with its
    /// layout from now on.
    fn save_layout(&mut self, message: &Message) -> Reply {
        let global = message.bool("global").unwrap_or(false);
        let (index, _) = self.target_pane(message)?;
        let home = self.home();
        let directory = self.state.paths.layouts_dir();
        // The column the workspace shows becomes part of the saved layout:
        // its own for a workspace save, the global one for a global save.
        let sidebar =
            self.workspace(index).sidebar_layout.clone().unwrap_or_else(|| self.state.settings.sidebar_layout());
        let path = recipe::Recipe::save_layout(self.workspace(index), Some(sidebar.clone()), global, &directory, &home)
            .map_err(|error| fail(format!("could not save the layout: {error}")))?;
        if global {
            self.state.settings.set_sidebar_layout(&sidebar);
        } else {
            self.workspace_mut(index).sidebar_layout = Some(sidebar);
        }
        let mut reply = ok_reply();
        reply.insert("path".into(), json!(path));
        Ok(reply)
    }

    /// `forget_layout`: new workspaces in this folder (or, with `global:
    /// true`, everywhere) open plain again. Forgetting the folder's layout
    /// also hands its sidebar back to the global one.
    fn forget_layout(&mut self, message: &Message) -> Reply {
        let global = message.bool("global").unwrap_or(false);
        let (index, _) = self.target_pane(message)?;
        let folder = (!global).then(|| self.workspace(index).folder_path.clone());
        let forgot = recipe::forget_layout(&self.state.paths.layouts_dir(), folder.as_deref(), &self.home());
        if !global {
            self.workspace_mut(index).sidebar_layout = None;
        }
        let mut reply = ok_reply();
        reply.insert("forgot".into(), json!(forgot));
        Ok(reply)
    }

    /// `revert_layout`: drops unsaved sidebar changes. The workspace takes
    /// its folder's saved column (or follows the global one), and the global
    /// column goes back to the saved default layout's.
    fn revert_layout(&mut self, message: &Message) -> Reply {
        let (index, _) = self.target_pane(message)?;
        let home = self.home();
        let directory = self.state.paths.layouts_dir();
        let saved = |folder: Option<&str>| {
            recipe::load(&recipe::layout_path(&directory, folder, &home).to_string_lossy()).ok().and_then(|r| r.sidebar)
        };
        let folder = self.workspace(index).folder_path.clone();
        let own = saved(Some(&folder));
        let global = saved(None).unwrap_or_default();
        self.workspace_mut(index).sidebar_layout = own;
        self.state.settings.set_sidebar_layout(&global);
        Ok(ok_reply())
    }

    fn new_window(&mut self) -> Reply {
        let workspace = Workspace::new(self.state.settings.default_folder(), SidebarWorkspaceState::default());
        self.state.windows.push(Window::new(vec![workspace], Some(0)));
        self.state.active_window = self.state.windows.len() - 1;
        let mut reply = ok_reply();
        reply.insert("windows".into(), json!(self.state.windows.len()));
        Ok(reply)
    }

    fn send_text(&mut self, message: &Message) -> Reply {
        let text = message.str("text").ok_or_else(|| fail("missing text"))?;
        let submit = message.bool("submit").unwrap_or(false);
        if message.get("pane_id").is_none() && !submit {
            if let Some(index) = self.window().active_workspace {
                let pane = self.workspace(index).active_pane_id();
                if let Some(tab) = self.active_tab_of(index, pane) {
                    self.frontend.send_text(tab, text, false);
                }
            }
            return Ok(ok_reply());
        }
        let (workspace, pane) = self.target_pane(message)?;
        let tab = self.terminal_of(workspace, pane)?;
        self.frontend.send_text(tab, text, submit);
        Ok(ok_reply())
    }

    fn workspaces(&self) -> Message {
        let window = self.window();
        let list: Vec<Value> = window
            .workspaces
            .iter()
            .enumerate()
            .map(|(index, workspace)| {
                json!({
                    "index": index,
                    "id": workspace.id.to_string(),
                    "path": workspace.folder_path,
                    "name": workspace.display_name(),
                    "is_active": window.active_workspace == Some(index),
                    "pane_count": workspace.panes().len(),
                })
            })
            .collect();
        let mut reply = ok_reply();
        reply.insert("workspaces".into(), json!(list));
        reply
    }

    fn agent_idle(&mut self, message: &Message) -> Reply {
        let pane =
            message.str("pane_id").and_then(|raw| raw.parse::<Id>().ok()).ok_or_else(|| fail("missing pane_id"))?;
        self.window().workspace_containing_pane(pane).ok_or_else(|| fail("pane not found"))?;
        Ok(ok_reply())
    }

    fn get_state(&self) -> Message {
        let window = self.window();
        let groups = self.state.settings.workspace_groups();
        let workspaces: Vec<Value> = window
            .workspaces
            .iter()
            .enumerate()
            .map(|(index, workspace)| {
                let mut entry = Message::new();
                entry.insert("index".into(), json!(index));
                entry.insert("name".into(), json!(workspace.display_name()));
                entry.insert("path".into(), json!(workspace.folder_path));
                entry.insert("active".into(), json!(window.active_workspace == Some(index)));
                if let Some(group) = group_for_member(&groups, &workspace.id.to_string()) {
                    entry.insert("group".into(), json!(group.name));
                }
                if let Some(color) = workspace.resolved_color() {
                    entry.insert("color".into(), json!(color.hex_string()));
                }
                Value::Object(entry)
            })
            .collect();
        let mut panes = Vec::new();
        if let Some(workspace) = window.active() {
            let ids = workspace.split_tree().leaf_ids().into_iter().chain(workspace.out_of_layout_ids());
            for id in ids {
                let Some(pane) = workspace.pane(id) else { continue };
                let tabs: Vec<Value> = pane
                    .tabs()
                    .iter()
                    .enumerate()
                    .map(|(index, tab)| {
                        json!({ "index": index, "title": tab.title(), "active": pane.active_tab_index() == Some(index) })
                    })
                    .collect();
                panes.push(json!({ "id": id.to_string(), "active": id == workspace.active_pane_id(), "tabs": tabs }));
            }
        }
        let theme = self.state.theme();
        let ansi: Vec<String> = theme.ansi.iter().map(|color| themes::hex(*color)).collect();
        let mut reply = ok_reply();
        reply.insert("workspaces".into(), json!(workspaces));
        reply.insert("panes".into(), json!(panes));
        reply.insert("agents".into(), json!([]));
        reply.insert(
            "theme".into(),
            json!({
                "name": theme.name,
                "is_dark": theme.is_dark(),
                "background": themes::hex(theme.background),
                "foreground": themes::hex(theme.foreground),
                "cursor": themes::hex(theme.cursor),
                "accent": theme.chrome().accent.hex(),
                "ansi": ansi,
            }),
        );
        reply
    }

    fn get_screen(&self, message: &Message) -> Reply {
        if message.get("pane_id").is_some() || message.get("lines").is_some() {
            let (workspace, pane) = self.target_pane(message)?;
            let tab = self.terminal_of(workspace, pane)?;
            let text = self.frontend.read_screen(tab, screen_lines(message)).unwrap_or_default();
            let (title, cwd) = self.tab_title_and_cwd(tab);
            let mut reply = ok_reply();
            reply.insert("pane_id".into(), json!(pane.to_string()));
            reply.insert("text".into(), json!(text));
            reply.insert("title".into(), json!(title));
            reply.insert("cwd".into(), json!(cwd));
            return Ok(reply);
        }
        let terminal = self.window().active_workspace.and_then(|index| {
            let pane = self.workspace(index).active_pane_id();
            self.terminal_of(index, pane).ok()
        });
        let mut reply = ok_reply();
        let Some(tab) = terminal else {
            reply.insert("text".into(), json!(""));
            reply.insert("title".into(), json!("No active terminal"));
            reply.insert("cwd".into(), json!(""));
            return Ok(reply);
        };
        let (title, cwd) = self.tab_title_and_cwd(tab);
        reply.insert("text".into(), json!(self.frontend.read_screen(tab, None).unwrap_or_default()));
        reply.insert("title".into(), json!(title));
        reply.insert("cwd".into(), json!(cwd));
        // Swift's styled snapshot for the browser-side renderer; `text` stays
        // as the fallback.
        let grid = self.frontend.grid_size(tab).filter(|(cols, rows)| *cols > 0 && *rows > 0);
        if let (Some(vt), Some((cols, rows))) = (self.frontend.read_styled(tab), grid) {
            reply.insert("vt".into(), json!(vt));
            reply.insert("cols".into(), json!(cols));
            reply.insert("rows".into(), json!(rows));
        }
        Ok(reply)
    }

    fn send_key(&mut self, message: &Message) -> Reply {
        let key = message.str("key").ok_or_else(|| fail("missing key"))?;
        let (workspace, pane) = self.target_pane(message)?;
        let tab = self.terminal_of(workspace, pane)?;
        let text = key_text(key).ok_or_else(|| fail(format!("unknown key: {key}")))?;
        self.frontend.send_text(tab, text, false);
        Ok(ok_reply())
    }

    fn select_pane(&mut self, message: &Message) -> Reply {
        let pane = message.str("id").and_then(|raw| raw.parse::<Id>().ok()).ok_or_else(|| fail("missing pane id"))?;
        let index = self
            .window()
            .active_workspace
            .filter(|index| self.workspace(*index).pane(pane).is_some())
            .ok_or_else(|| fail("pane not found"))?;
        self.focus(index, pane);
        Ok(ok_reply())
    }

    fn select_tab(&mut self, message: &Message) -> Reply {
        let index = message.int("index").ok_or_else(|| fail("missing index"))?;
        let out_of_range = || fail("tab index out of range");
        let workspace = self.window().active_workspace.ok_or_else(out_of_range)?;
        let pane_id = self.workspace(workspace).active_pane_id();
        let pane = self.workspace_mut(workspace).pane_mut(pane_id).ok_or_else(out_of_range)?;
        let index = usize::try_from(index).ok().filter(|index| *index < pane.tabs().len()).ok_or_else(out_of_range)?;
        pane.set_active_tab(index);
        Ok(ok_reply())
    }

    fn review_changes(&mut self, message: &Message) -> Reply {
        let workspace = if message.get("pane_id").is_some() {
            Some(self.target_pane(message)?.0)
        } else if let Some(id) = message.str("workspace_id").and_then(|raw| raw.parse::<Id>().ok()) {
            self.window().workspaces.iter().position(|workspace| workspace.id == id)
        } else {
            self.window().active_workspace
        };
        let state = &*self.state;
        let window = &state.windows[state.active_window];
        let opened = workspace.is_some_and(|index| self.frontend.open_review(&window.workspaces[index]));
        if opened {
            Ok(ok_reply())
        } else {
            Err(fail("no workspace"))
        }
    }

    // MARK: Layout commands (MainWindowController+IPCLayout)

    /// Shows the sidebar panel `panel` as a tab of its own (an "island"):
    /// in a new split beside the target pane, toward `direction` (default
    /// right; `auto` picks the roomier side). A tab that already shows the
    /// panel in that workspace is focused instead. With no side given (no
    /// `direction`, or `auto`), a panel pane there takes the new panel as
    /// one more card.
    fn open_panel(&mut self, message: &Message) -> Reply {
        let wanted = message.str("panel").filter(|p| !p.is_empty()).ok_or_else(|| fail("panel required"))?;
        // The workspace list is no plugin, but lands in a pane as one.
        let list = (wanted == WORKSPACES).then(|| PanelInfo {
            id: WORKSPACES.to_string(),
            name: "Workspaces".to_string(),
            icon: "square.grid.2x2".to_string(),
        });
        let known = list.or_else(|| resolve_panel(&self.state.panels, wanted).cloned());
        if known.is_none() && !self.state.panels.is_empty() {
            let names: Vec<&str> = self.state.panels.iter().map(|panel| panel.name.as_str()).collect();
            return Err(fail(format!("unknown panel {wanted}; panels: {}", names.join(", "))));
        }
        let known = known.unwrap_or_else(|| PanelInfo { id: wanted.to_string(), ..PanelInfo::default() });
        let (index, target) = self.target_pane(message)?;
        let shown = self.workspace(index).panes().iter().find_map(|(pane_id, pane)| {
            let at = pane.tabs().iter().position(|tab| tab.state.content_state.panel() == Some(known.id.as_str()));
            at.map(|at| (*pane_id, at))
        });
        let focus = message.bool("focus").unwrap_or(true);
        let (pane_id, created) = match shown {
            Some((pane_id, at)) => {
                if let Some(pane) = self.workspace_mut(index).pane_mut(pane_id) {
                    pane.set_active_tab(at);
                }
                (pane_id, false)
            }
            None => {
                let edge = self.split_edge(message, index, target)?;
                let title = message.str("title").filter(|t| !t.is_empty()).unwrap_or(&known.name);
                let icon = message.str("icon").filter(|i| !i.is_empty()).unwrap_or(&known.icon);
                let view = PluginViewContentState::panel(&known.id, title, icon);
                let ws = self.workspace_mut(index);
                let tab = Tab::new(TabState::panel(view, ws.folder_path.clone()));
                // A side asked for splits; else the panel pane takes it.
                let side = message.str("direction").is_some_and(|d| d != "auto");
                let pane_id = match ws.panel_pane().filter(|_| !side) {
                    Some(pane_id) => {
                        ws.pane_mut(pane_id).ok_or_else(|| fail("pane not found"))?.insert_tab(tab, isize::MAX);
                        pane_id
                    }
                    None => {
                        let new_id = ws
                            .split_pane_toward(target, edge, false, None, false)
                            .ok_or_else(|| fail("pane not found"))?;
                        if let Some(pane) = ws.pane_mut(new_id) {
                            *pane = Pane::with_tabs(new_id, vec![tab], 0);
                        }
                        new_id
                    }
                };
                (pane_id, true)
            }
        };
        if focus {
            self.focus(index, pane_id);
        }
        let mut reply = ok_reply();
        reply.insert("pane_id".into(), json!(pane_id.to_string()));
        reply.insert("created".into(), json!(created));
        Ok(reply)
    }

    fn split_pane(&mut self, message: &Message) -> Reply {
        let (index, target) = self.target_pane(message)?;
        let edge = self.split_edge(message, index, target)?;
        let command = launch_command(message);
        let home = self.home();
        let cwd = message.str("cwd").map(|cwd| expanding_tilde(cwd, &home));
        let focus = message.bool("focus").unwrap_or(true);
        let inherit = self.inherit_cwd();
        let new_id = self
            .workspace_mut(index)
            .split_pane_toward(target, edge, false, cwd.as_deref(), inherit)
            .ok_or_else(|| fail("pane not found"))?;
        if let Some(caller) = self.caller(message) {
            record_opened(new_id, caller);
        }
        if focus {
            self.focus(index, new_id);
        }
        let started = self.window().active_workspace == Some(index);
        if started {
            if let Some(tab) = self.active_tab_of(index, new_id) {
                let directory = self.tab_title_and_cwd(tab).1;
                crate::launch::prepare(self.state, self.frontend, tab, &directory);
                self.frontend.open_terminal_in(tab, new_id, &directory, command.as_deref());
            }
        }
        let mut reply = ok_reply();
        reply.insert("pane_id".into(), json!(new_id.to_string()));
        reply.insert("started".into(), json!(started));
        Ok(reply)
    }

    fn close_pane(&mut self, message: &Message) -> Reply {
        let (index, pane) = self.target_pane(message)?;
        if !self.workspace(index).can_close_pane(pane) {
            return Err(fail("cannot close the only pane"));
        }
        if let Some(caller) = self.caller(message) {
            let own = self.state.locate_tab(caller).is_some_and(|location| location.pane == pane);
            if own {
                return Err(fail("that is your own pane"));
            }
            if !may_close(caller, opened_by(pane)) {
                return Err(fail("that pane was not opened by you"));
            }
        }
        forget_opened(pane);
        let workspace = self.workspace_mut(index);
        workspace.close_pane(pane, true);
        let active = workspace.active_pane_id();
        let mut reply = ok_reply();
        reply.insert("active_pane".into(), json!(active.to_string()));
        Ok(reply)
    }

    fn focus_pane(&mut self, message: &Message) -> Reply {
        let (index, pane) = self.on_screen_pane(message)?;
        let name = message.str("direction");
        let mut wanted = None;
        if name != Some("next") && name != Some("previous") && (name.is_some() || message.get("pane_id").is_none()) {
            wanted = Some(direction(message)?);
        }
        if pane != self.workspace(index).active_pane_id() {
            self.focus(index, pane);
        }
        match name {
            Some("next") => self.cycle_focus(index, 1),
            Some("previous") => self.cycle_focus(index, -1),
            _ => {
                if let Some(direction) = wanted {
                    let size = self.frontend.container_size();
                    let workspace = self.workspace(index);
                    let active = workspace.active_pane_id();
                    if let Some(next) = workspace.neighbor_in(active, direction, size) {
                        self.focus(index, next);
                    }
                }
            }
        }
        let mut reply = ok_reply();
        reply.insert("active_pane".into(), json!(self.workspace(index).active_pane_id().to_string()));
        Ok(reply)
    }

    /// Next or previous pane: tiled ones, then the visible floating ones;
    /// minimised panes are skipped. The pane it lands on is raised, so the
    /// floating ones are ordered by id, not z, to visit each pane once.
    fn cycle_focus(&mut self, index: usize, step: isize) {
        let workspace = self.workspace(index);
        let ids = focus_cycle_order(workspace);
        let Some(position) = ids.iter().position(|id| *id == workspace.active_pane_id()) else { return };
        if ids.len() < 2 {
            return;
        }
        let count = ids.len() as isize;
        let next = ids[((position as isize + step + count) % count) as usize];
        self.focus(index, next);
    }

    fn resize_pane(&mut self, message: &Message) -> Reply {
        let direction = direction(message)?;
        let (index, pane) = self.on_screen_pane(message)?;
        let amount = message.float("amount").unwrap_or(10.0);
        let size = self.frontend.container_size();
        let workspace = self.workspace_mut(index);
        if workspace.zoomed_pane_id().is_none() {
            let resized = workspace.split_tree().resizing(pane, direction, amount, size, MIN_PANE_DIMENSION);
            if &resized != workspace.split_tree() {
                workspace.set_split_tree(resized);
            }
        }
        Ok(ok_reply())
    }

    fn swap_pane(&mut self, message: &Message) -> Reply {
        let direction = direction(message)?;
        let (index, pane) = self.on_screen_pane(message)?;
        let size = self.frontend.container_size();
        let workspace = self.workspace_mut(index);
        if workspace.zoomed_pane_id().is_none() {
            if let Some(other) = workspace.split_tree().neighbor_in(pane, direction, size) {
                let swapped = workspace.split_tree().swapping_leaves(pane, other);
                workspace.set_split_tree(swapped);
            }
        }
        Ok(ok_reply())
    }

    fn zoom_pane(&mut self, message: &Message) -> Reply {
        let (index, pane) = self.on_screen_pane(message)?;
        let zoomed = self.workspace(index).zoomed_pane_id();
        let wanted = message.bool("zoomed").unwrap_or(zoomed.is_none());
        if wanted {
            if pane != self.workspace(index).active_pane_id() {
                self.focus(index, pane);
            }
            let workspace = self.workspace_mut(index);
            if workspace.zoomed_pane_id() != Some(pane) && workspace.split_tree().leaf_count() > 1 {
                workspace.set_zoomed_pane_id(Some(pane));
            }
        } else if zoomed.is_some() {
            self.workspace_mut(index).set_zoomed_pane_id(None);
        }
        let mut reply = ok_reply();
        reply.insert("zoomed".into(), json!(self.workspace(index).zoomed_pane_id().is_some()));
        Ok(reply)
    }

    /// Runs a layout change on the target pane. `op` returns false to refuse
    /// with `refusal`; tells listeners when it moved focus.
    fn pane_op(&mut self, message: &Message, refusal: &str, op: impl FnOnce(&mut Workspace, Id) -> bool) -> Reply {
        let (index, pane) = self.on_screen_pane(message)?;
        self.with_focus_report(index, |this| {
            if op(this.workspace_mut(index), pane) {
                Ok(ok_reply())
            } else {
                Err(fail(refusal))
            }
        })
    }

    /// Runs `run`, then tells listeners if the workspace's active pane moved.
    fn with_focus_report(&mut self, index: usize, run: impl FnOnce(&mut Self) -> Reply) -> Reply {
        let before = self.workspace(index).active_pane_id();
        let reply = run(self);
        let after = self.workspace(index).active_pane_id();
        if after != before {
            self.events.focus_changed(after);
        }
        reply
    }

    fn float_pane(&mut self, message: &Message) -> Reply {
        let refusal = "that pane cannot float: it is the last tiled pane, floating already or minimised";
        self.pane_op(message, refusal, |ws, pane| ws.float_pane(pane))
    }

    fn dock_pane(&mut self, message: &Message) -> Reply {
        self.pane_op(message, "that pane is not floating", |ws, pane| ws.dock_pane(pane))
    }

    fn minimise_pane(&mut self, message: &Message) -> Reply {
        let refusal = "that pane cannot be minimised: it is the last tiled pane, floating or minimised";
        self.pane_op(message, refusal, |ws, pane| ws.minimise_pane(pane))
    }

    /// Brings back one minimised pane (`pane_id`), or all of them.
    fn restore_pane(&mut self, message: &Message) -> Reply {
        if message.str("pane_id").is_some() {
            return self.pane_op(message, "that pane is not minimised", |ws, pane| ws.restore_minimised(pane));
        }
        let index = self.window().active_workspace.ok_or_else(|| fail("no active workspace"))?;
        self.with_focus_report(index, |this| {
            this.workspace_mut(index).restore_all_minimised();
            Ok(ok_reply())
        })
    }

    /// Moves or resizes a floating pane; `x`, `y`, `width` and `height` are
    /// fractions of the pane area, and any left out stay as they are.
    fn move_floating_pane(&mut self, message: &Message) -> Reply {
        let (index, pane) = self.on_screen_pane(message)?;
        let workspace = self.workspace_mut(index);
        let Some(current) = workspace.floating_panes().iter().find(|f| f.id == pane).map(|f| f.rect) else {
            return Err(fail("that pane is not floating"));
        };
        let rect = FloatRect {
            x: message.float("x").unwrap_or(current.x),
            y: message.float("y").unwrap_or(current.y),
            width: message.float("width").unwrap_or(current.width),
            height: message.float("height").unwrap_or(current.height),
        };
        workspace.set_floating_rect(pane, rect);
        Ok(ok_reply())
    }

    fn equalize_splits(&mut self, message: &Message) -> Reply {
        let (index, _) = self.on_screen_pane(message)?;
        self.workspace_mut(index).equalize_splits();
        Ok(ok_reply())
    }

    /// The tab and pane the caller's terminal (by `token`) is in now; a
    /// reattached shell's `BOO_TAB_ID` can be stale.
    fn whoami(&self, message: &Message) -> Reply {
        let tab = self.caller(message).ok_or_else(|| fail("not a Boo terminal"))?;
        let location = self.state.locate_tab(tab).ok_or_else(|| fail("tab not found"))?;
        let mut reply = ok_reply();
        reply.insert("tab_id".into(), json!(tab.to_string()));
        reply.insert("pane_id".into(), json!(location.pane.to_string()));
        Ok(reply)
    }

    fn get_layout(&self, message: &Message) -> Reply {
        let (index, _) = self.target_pane(message)?;
        let workspace = self.workspace(index);
        let visible = self.window().active_workspace == Some(index);
        let size = self.frontend.container_size();
        let frames = workspace.displayed_tree().leaf_frames(Rect::new(0.0, 0.0, size.width, size.height));
        let mut panes = pane_list(workspace, true);
        for pane in &mut panes {
            let Value::Object(info) = pane else { continue };
            let id = info.get("id").and_then(Value::as_str).and_then(|raw| raw.parse::<Id>().ok());
            let frame = id.and_then(|id| frames.iter().find(|(leaf, _)| *leaf == id)).map(|(_, rect)| *rect);
            // A floating pane has no leaf frame (`float_rect` places it) but shows with its workspace.
            let floating = info.get("state").and_then(Value::as_str) == Some("floating");
            match frame.filter(|_| visible) {
                Some(rect) => {
                    info.insert("visible".into(), json!(true));
                    info.insert("frame".into(), rect_value(rect));
                }
                None if floating => {
                    info.insert("visible".into(), json!(visible));
                }
                None => {
                    info.insert("visible".into(), json!(false));
                }
            }
        }
        let windows: Vec<Value> = self
            .state
            .windows
            .iter()
            .enumerate()
            .map(
                |(i, window)| json!({ "workspaces": window.workspaces.len(), "active": i == self.state.active_window }),
            )
            .collect();
        let mut reply = ok_reply();
        reply.insert("workspace_id".into(), json!(workspace.id.to_string()));
        reply.insert("workspace_visible".into(), json!(visible));
        reply.insert("active_pane".into(), json!(workspace.active_pane_id().to_string()));
        reply.insert("zoomed_pane".into(), json!(workspace.zoomed_pane_id().map(|id| id.to_string())));
        reply.insert("container".into(), json!({ "width": size.width, "height": size.height }));
        reply.insert("tree".into(), tree_value(workspace.split_tree()));
        reply.insert("panes".into(), json!(panes));
        reply.insert("windows".into(), json!(windows));
        Ok(reply)
    }

    fn move_workspace_to_new_window(&mut self, message: &Message) -> Reply {
        let window = self.window();
        let index = message.int("index").or(window.active_workspace.map(|index| index as i64)).unwrap_or(-1);
        let movable = usize::try_from(index)
            .ok()
            .filter(|index| *index < window.workspaces.len() && window.workspaces.len() > 1)
            .filter(|index| !window.workspaces[*index].is_pinned);
        let Some(index) = movable else {
            return Err(fail("workspace cannot move (pinned, last, or out of range)"));
        };
        let window = self.window_mut();
        let workspace = window.workspaces.remove(index);
        window.active_workspace = match window.active_workspace {
            Some(active) if active > index => Some(active - 1),
            Some(active) => Some(active.min(window.workspaces.len() - 1)),
            None => Some(0),
        };
        let mut new_window = Window::new(vec![workspace], Some(0));
        // A workspace dragged out of its window opens where it was dropped:
        // `frame` is `[x, y, width, height]` in Cocoa screen coordinates.
        new_window.frame = message.get("frame").and_then(|frame| serde_json::from_value(frame.clone()).ok());
        self.state.windows.push(new_window);
        self.state.active_window = self.state.windows.len() - 1;
        let mut reply = ok_reply();
        reply.insert("windows".into(), json!(self.state.windows.len()));
        Ok(reply)
    }

    /// Moves the workspace at `index` of the active window to the end of
    /// window `window` (its id) and shows it there. A window left without
    /// workspaces closes.
    fn move_workspace_to_window(&mut self, message: &Message) -> Reply {
        let target = message
            .str("window")
            .and_then(|raw| raw.parse::<Id>().ok())
            .and_then(|id| self.state.window_index(id))
            .filter(|target| *target != self.state.active_window)
            .ok_or_else(|| fail("window not found"))?;
        let source = self.state.active_window;
        let index = message.int("index").or(self.window().active_workspace.map(|index| index as i64)).unwrap_or(-1);
        let window = self.window();
        let index = usize::try_from(index)
            .ok()
            .filter(|index| *index < window.workspaces.len() && !window.workspaces[*index].is_pinned)
            .ok_or_else(|| fail("workspace cannot move (pinned or out of range)"))?;
        let workspace = self.window_mut().workspaces.remove(index);
        let into = &mut self.state.windows[target];
        // A drop slot from the target's strip; never ahead of its pinned ones.
        let pinned = into.workspaces.iter().take_while(|ws| ws.is_pinned).count();
        let at = message
            .int("at")
            .and_then(|at| usize::try_from(at).ok())
            .map_or(into.workspaces.len(), |at| at.clamp(pinned, into.workspaces.len()));
        into.workspaces.insert(at, workspace);
        into.active_workspace = Some(at);
        self.state.active_window = target;
        let window = &mut self.state.windows[source];
        if window.workspaces.is_empty() {
            let id = window.id;
            self.state.close_window(id);
        } else {
            window.active_workspace = match window.active_workspace {
                Some(active) if active > index => Some(active - 1),
                Some(active) => Some(active.min(window.workspaces.len() - 1)),
                None => Some(0),
            };
        }
        let mut reply = ok_reply();
        reply.insert("windows".into(), json!(self.state.windows.len()));
        Ok(reply)
    }

    fn merge_all_windows(&mut self) -> Message {
        let keep = self.state.active_window;
        let mut merged = Vec::new();
        for (index, window) in self.state.windows.iter_mut().enumerate() {
            if index != keep {
                merged.append(&mut window.workspaces);
            }
        }
        let mut window = self.state.windows.swap_remove(keep);
        window.workspaces.extend(merged);
        self.state.windows = vec![window];
        self.state.active_window = 0;
        let mut reply = ok_reply();
        reply.insert("workspaces".into(), json!(self.state.windows[0].workspaces.len()));
        reply
    }
}

/// Right for a frame at least as wide as tall, else down.
fn fit_direction(frame: Rect) -> PaneDirection {
    if frame.width >= frame.height {
        PaneDirection::Right
    } else {
        PaneDirection::Down
    }
}

/// `direction` as Swift's `ipcDirection` reads it.
fn direction(message: &Message) -> Result<PaneDirection, Message> {
    let error = || fail("direction must be left, right, up or down");
    message.str("direction").and_then(PaneDirection::from_name).ok_or_else(error)
}

/// `command` of `LaunchSpec.from(json:)`; empty reads as none.
fn launch_command(message: &Message) -> Option<String> {
    message.str("command").filter(|command| !command.trim().is_empty()).map(str::to_string)
}

fn screen_lines(message: &Message) -> Option<usize> {
    message.int("lines").map(|lines| lines.clamp(0, MAX_SCREEN_LINES) as usize)
}

/// What `send_key` types for each key name.
pub fn key_text(key: &str) -> Option<&'static str> {
    Some(match key {
        "enter" => "\r",
        "tab" => "\t",
        "escape" => "\u{1b}",
        "backspace" => "\u{7f}",
        "up" => "\u{1b}[A",
        "down" => "\u{1b}[B",
        "right" => "\u{1b}[C",
        "left" => "\u{1b}[D",
        "ctrl_c" => "\u{3}",
        "ctrl_d" => "\u{4}",
        "ctrl_z" => "\u{1a}",
        "ctrl_l" => "\u{c}",
        _ => return None,
    })
}

/// Panes with their tabs, as `get_layout` lists them: tiled panes in leaf
/// order, then floating panes (bottom first, with `float_rect` as fractions
/// of the pane area), then minimised ones. `state` names which.
/// Panes in focus-cycle order: tiled in layout order, then floating bottom to
/// top. Minimised panes are left out.
fn focus_cycle_order(workspace: &Workspace) -> Vec<Id> {
    let mut ids = workspace.split_tree().leaf_ids();
    let mut floating: Vec<Id> = workspace.floating_panes().iter().map(|floating| floating.id).collect();
    floating.sort();
    ids.extend(floating);
    ids
}

fn pane_list(workspace: &Workspace, _with_frames: bool) -> Vec<Value> {
    let entry = |id: Id, state: &str, float_rect: Option<FloatRect>| -> Option<Value> {
        let pane = workspace.pane(id)?;
        let tabs: Vec<Value> = pane
            .tabs()
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let mut info = Message::new();
                info.insert("id".into(), json!(tab.id.to_string()));
                info.insert("title".into(), json!(tab.title()));
                info.insert("type".into(), json!(tab.content_type().raw()));
                info.insert("active".into(), json!(pane.active_tab_index() == Some(index)));
                if let Some(panel) = tab.state.content_state.panel() {
                    info.insert("panel".into(), json!(panel));
                }
                if tab.content_type() == ContentType::Terminal {
                    info.insert("cwd".into(), json!(tab.working_directory()));
                    if !tab.state.foreground_process.is_empty() {
                        info.insert("process".into(), json!(tab.state.foreground_process));
                    }
                }
                Value::Object(info)
            })
            .collect();
        let mut info = Message::new();
        info.insert("id".into(), json!(id.to_string()));
        info.insert("active".into(), json!(id == workspace.active_pane_id()));
        info.insert("state".into(), json!(state));
        if let Some(rect) = float_rect {
            info.insert(
                "float_rect".into(),
                json!({ "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height }),
            );
        }
        info.insert("tabs".into(), json!(tabs));
        Some(Value::Object(info))
    };
    let tiled = workspace.split_tree().leaf_ids().into_iter().filter_map(|id| entry(id, "tiled", None));
    let floating =
        workspace.floating_panes().iter().filter_map(|floating| entry(floating.id, "floating", Some(floating.rect)));
    let minimised = workspace.minimised_panes().iter().filter_map(|minimised| entry(minimised.id, "minimised", None));
    tiled.chain(floating).chain(minimised).collect()
}

/// Swift's `ipcTree`.
pub fn tree_value(tree: &SplitTree) -> Value {
    match tree {
        SplitTree::Leaf(id) => json!({ "pane": id.to_string() }),
        SplitTree::Split { direction, first, second, ratio } => json!({
            "direction": if *direction == SplitDirection::Horizontal { "horizontal" } else { "vertical" },
            "ratio": ratio,
            "first": tree_value(first),
            "second": tree_value(second),
        }),
    }
}

fn rect_value(rect: Rect) -> Value {
    json!({
        "x": rect.x.round(),
        "y": rect.y.round(),
        "width": rect.width.round(),
        "height": rect.height.round(),
    })
}

/// The panel `wanted` names, by id or by name (any case), as (id, name, icon).
fn resolve_panel<'a>(panels: &'a [PanelInfo], wanted: &str) -> Option<&'a PanelInfo> {
    panels.iter().find(|panel| panel.id == wanted || panel.name.eq_ignore_ascii_case(wanted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::BooPaths;

    fn state() -> AppState {
        let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
        let workspaces = ["/tmp/a", "/tmp/b"].map(|dir| Workspace::new(dir, SidebarWorkspaceState::default()));
        state.windows.push(Window::new(workspaces.into(), Some(0)));
        state
    }

    /// The active pane of `workspace` and its first tab.
    fn first_pane(state: &AppState, workspace: usize) -> (Id, Id) {
        let ws = &state.windows[0].workspaces[workspace];
        (ws.active_pane_id(), ws.pane(ws.active_pane_id()).unwrap().tabs()[0].id)
    }

    fn message(pane: Option<Id>) -> Message {
        let mut message = Message::new();
        if let Some(pane) = pane {
            message.insert("pane_id".into(), json!(pane.to_string()));
        }
        message
    }

    #[test]
    fn a_moved_tabs_stale_pane_id_becomes_its_current_pane() {
        let mut state = state();
        let (old, tab) = first_pane(&state, 0);
        let (new, _) = first_pane(&state, 1);
        // The shell started in `old`; the tab now lives in `new`.
        assert!(state.move_tab_to_pane(tab, new, Some(0)));
        let rebased = rebase_pane(&state, Some((tab, old)), &message(Some(old)));
        assert_eq!(rebased.str("pane_id"), Some(new.to_string().as_str()));
        // A pane that no longer exists resolves the same way.
        let gone = Id::new();
        let rebased = rebase_pane(&state, Some((tab, gone)), &message(Some(gone)));
        assert_eq!(rebased.str("pane_id"), Some(new.to_string().as_str()));
    }

    #[test]
    fn headless_has_no_shortcuts() {
        let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
        let mut frontend = crate::HeadlessFrontend::new();
        let events = crate::events::Events::default();
        let reply = dispatch(&mut state, &mut frontend, &events, "list_shortcuts", &Message::new());
        assert_eq!(reply.get("ok"), Some(&json!(true)));
        assert_eq!(reply.get("shortcuts"), Some(&json!([])));
        assert_eq!(reply.get("headless"), Some(&json!(true)));
    }

    #[test]
    fn auto_direction_splits_the_longer_edge() {
        assert_eq!(fit_direction(Rect::new(0.0, 0.0, 800.0, 600.0)), PaneDirection::Right);
        assert_eq!(fit_direction(Rect::new(0.0, 0.0, 500.0, 500.0)), PaneDirection::Right);
        assert_eq!(fit_direction(Rect::new(0.0, 0.0, 400.0, 900.0)), PaneDirection::Down);
    }

    #[test]
    fn only_the_opener_may_close() {
        let (opener, other) = (Id::new(), Id::new());
        assert!(may_close(opener, Some(opener)));
        assert!(!may_close(other, Some(opener)));
        assert!(!may_close(other, None), "not opened over the socket by anyone");
    }

    #[test]
    fn opened_registry_records_and_forgets() {
        let (pane, tab) = (Id::new(), Id::new());
        record_opened(pane, tab);
        assert_eq!(opened_by(pane), Some(tab));
        forget_opened(pane);
        assert_eq!(opened_by(pane), None);
    }

    #[test]
    fn other_pane_ids_and_unknown_callers_stay() {
        let state = state();
        let (pane, tab) = first_pane(&state, 0);
        let (spawned, explicit) = (Id::new(), Id::new());
        let id = |m: &Message| m.str("pane_id").map(str::to_string);
        let kept = rebase_pane(&state, Some((tab, spawned)), &message(Some(explicit)));
        assert_eq!(id(&kept), Some(explicit.to_string()));
        let in_place = rebase_pane(&state, Some((tab, pane)), &message(Some(pane)));
        assert_eq!(id(&in_place), Some(pane.to_string()));
        let no_caller = rebase_pane(&state, None, &message(Some(spawned)));
        assert_eq!(id(&no_caller), Some(spawned.to_string()));
        let no_pane = rebase_pane(&state, Some((tab, spawned)), &message(None));
        assert!(no_pane.get("pane_id").is_none());
        let lost_tab = rebase_pane(&state, Some((Id::new(), spawned)), &message(Some(spawned)));
        assert_eq!(id(&lost_tab), Some(spawned.to_string()));
    }

    #[test]
    fn focus_cycle_covers_tiled_then_floating_and_skips_minimised() {
        let mut ws = Workspace::new("/tmp/a", SidebarWorkspaceState::default());
        let tiled = ws.active_pane_id();
        let f1 = ws.split_pane(tiled, SplitDirection::Horizontal, None, false).unwrap();
        let f2 = ws.split_pane(tiled, SplitDirection::Vertical, None, false).unwrap();
        let hidden = ws.split_pane(tiled, SplitDirection::Vertical, None, false).unwrap();
        assert!(ws.float_pane(f1) && ws.float_pane(f2) && ws.minimise_pane(hidden));
        let order = focus_cycle_order(&ws);
        assert_eq!(order[0], tiled);
        assert_eq!(order.len(), 3);
        assert!(order.contains(&f1) && order.contains(&f2) && !order.contains(&hidden));
        ws.raise_floating(f1);
        assert_eq!(focus_cycle_order(&ws), order, "raising a pane keeps the cycle order");
        // From the last floating pane the cycle wraps to the tiled ones.
        assert_eq!(order[(2 + 1) % order.len()], tiled);
    }

    #[test]
    fn pane_list_marks_floating_and_minimised_panes() {
        let mut ws = Workspace::new("/tmp/a", SidebarWorkspaceState::default());
        let tiled = ws.active_pane_id();
        let floating = ws.split_pane(tiled, SplitDirection::Horizontal, None, false).unwrap();
        let minimised = ws.split_pane(tiled, SplitDirection::Vertical, None, false).unwrap();
        assert!(ws.float_pane(floating) && ws.minimise_pane(minimised));
        ws.set_floating_rect(floating, FloatRect { x: 0.1, y: 0.2, width: 0.5, height: 0.4 });
        let panes = pane_list(&ws, false);
        let ids: Vec<&str> = panes.iter().map(|pane| pane["id"].as_str().unwrap()).collect();
        assert_eq!(ids, [tiled, floating, minimised].map(|id| id.to_string()));
        let states: Vec<&str> = panes.iter().map(|pane| pane["state"].as_str().unwrap()).collect();
        assert_eq!(states, ["tiled", "floating", "minimised"]);
        assert!(panes[0].get("float_rect").is_none() && panes[2].get("float_rect").is_none());
        assert_eq!(panes[1]["float_rect"], json!({ "x": 0.1, "y": 0.2, "width": 0.5, "height": 0.4 }));
        assert!(panes.iter().all(|pane| !pane["tabs"].as_array().unwrap().is_empty()));
    }
}
