//! The socket's control commands (`Command::Control`), as Swift's
//! `WindowManager.dispatchAppWide` and `MainWindowController.handleIPCCommand`
//! run them. Reply keys and error texts match Swift's.

use crate::events::Events;
use crate::frontend::Frontend;
use crate::state::{AppState, Window};
use crate::themes;
use boo_core::content::ContentType;
use boo_core::path::expanding_tilde;
use boo_core::settings::NewTabCwdMode;
use boo_core::workspace::groups::group_for_member;
use boo_core::workspace::{SidebarWorkspaceState, Workspace};
use boo_core::{Id, PaneDirection, Rect, SplitDirection, SplitTree};
use boo_ipc::server::{error_reply, ok_reply};
use boo_ipc::{Message, MessageExt};
use serde_json::{json, Value};
use std::collections::HashSet;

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
    "close_pane",
    "focus_pane",
    "resize_pane",
    "swap_pane",
    "zoom_pane",
    "equalize_splits",
    "get_layout",
    "move_workspace_to_new_window",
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
        if self.state.window().is_none() {
            return Err(fail("no window"));
        }
        match cmd {
            "set_theme" => self.set_theme(message),
            "toggle_sidebar" => self.toggle_sidebar(),
            "switch_workspace" => self.switch_workspace(message),
            "new_tab" => self.new_tab(message),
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
            "close_pane" => self.close_pane(message),
            "focus_pane" => self.focus_pane(message),
            "resize_pane" => self.resize_pane(message),
            "swap_pane" => self.swap_pane(message),
            "zoom_pane" => self.zoom_pane(message),
            "equalize_splits" => self.equalize_splits(message),
            "get_layout" => self.get_layout(message),
            "move_workspace_to_new_window" => self.move_workspace_to_new_window(message),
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
                            "agent_task": looks_like_worktree(&workspace.folder_path),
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

    fn focus(&mut self, workspace: usize, pane: Id) {
        let ws = self.workspace_mut(workspace);
        if ws.zoomed_pane_id().is_some_and(|zoomed| zoomed != pane) {
            ws.set_zoomed_pane_id(None);
        }
        let changed = ws.active_pane_id() != pane;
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
        let pane_id = workspace.active_pane_id();
        let cwd = message.str("cwd").map_or_else(|| workspace.folder_path.clone(), str::to_string);
        let command = launch_command(message);
        let pane = self.workspace_mut(index).pane_mut(pane_id).ok_or_else(|| fail("no active pane"))?;
        let tab_index = pane.add_tab(&cwd, None);
        let tab = pane.tabs()[tab_index].id;
        crate::launch::prepare(self.state, self.frontend, tab, &cwd);
        self.frontend.open_terminal_in(tab, pane_id, &cwd, command.as_deref());
        let mut reply = ok_reply();
        reply.insert("tab_id".into(), json!(tab.to_string()));
        Ok(reply)
    }

    fn new_workspace(&mut self, message: &Message) -> Reply {
        let path = message.str("path").map_or_else(|| self.home(), str::to_string);
        let workspace = Workspace::new(path, SidebarWorkspaceState::default());
        let window = self.window_mut();
        window.workspaces.push(workspace);
        let index = window.workspaces.len() - 1;
        self.activate_workspace(index);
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
            for id in workspace.split_tree().leaf_ids() {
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

    fn split_pane(&mut self, message: &Message) -> Reply {
        let edge = match message.get("direction") {
            None => PaneDirection::Right,
            Some(_) => direction(message)?,
        };
        let (index, target) = self.target_pane(message)?;
        let command = launch_command(message);
        let home = self.home();
        let cwd = message.str("cwd").map(|cwd| expanding_tilde(cwd, &home));
        let focus = message.bool("focus").unwrap_or(true);
        let inherit = self.inherit_cwd();
        let new_id = self
            .workspace_mut(index)
            .split_pane_toward(target, edge, false, cwd.as_deref(), inherit)
            .ok_or_else(|| fail("pane not found"))?;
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
        if self.workspace(index).split_tree().leaf_count() <= 1 {
            return Err(fail("cannot close the only pane"));
        }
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
                    if let Some(next) = workspace.displayed_tree().neighbor_in(active, direction, size) {
                        self.focus(index, next);
                    }
                }
            }
        }
        let mut reply = ok_reply();
        reply.insert("active_pane".into(), json!(self.workspace(index).active_pane_id().to_string()));
        Ok(reply)
    }

    fn cycle_focus(&mut self, index: usize, step: isize) {
        let workspace = self.workspace(index);
        let ids = workspace.split_tree().leaf_ids();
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
        let amount = message.get("amount").and_then(Value::as_f64).unwrap_or(10.0);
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

    fn equalize_splits(&mut self, message: &Message) -> Reply {
        let (index, _) = self.on_screen_pane(message)?;
        self.workspace_mut(index).equalize_splits();
        Ok(ok_reply())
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
            match frame.filter(|_| visible) {
                Some(rect) => {
                    info.insert("visible".into(), json!(true));
                    info.insert("frame".into(), rect_value(rect));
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
        self.state.windows.push(Window::new(vec![workspace], Some(0)));
        self.state.active_window = self.state.windows.len() - 1;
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

/// `direction` as Swift's `ipcDirection` reads it.
fn direction(message: &Message) -> Result<PaneDirection, Message> {
    let error = || fail("direction must be left, right, up or down");
    match message.str("direction").ok_or_else(error)? {
        "left" => Ok(PaneDirection::Left),
        "right" => Ok(PaneDirection::Right),
        "up" => Ok(PaneDirection::Up),
        "down" => Ok(PaneDirection::Down),
        _ => Err(error()),
    }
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

/// Panes in leaf order with their tabs, as `get_layout` lists them.
/// Swift's `AgentWorktree.looksLikeWorktree`: a linked worktree has a
/// `.git` file, not a folder.
fn looks_like_worktree(folder: &str) -> bool {
    !folder.is_empty() && std::path::Path::new(folder).join(".git").is_file()
}

fn pane_list(workspace: &Workspace, _with_frames: bool) -> Vec<Value> {
    workspace
        .split_tree()
        .leaf_ids()
        .into_iter()
        .filter_map(|id| {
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
                    if tab.content_type() == ContentType::Terminal {
                        info.insert("cwd".into(), json!(tab.working_directory()));
                        if !tab.state.foreground_process.is_empty() {
                            info.insert("process".into(), json!(tab.state.foreground_process));
                        }
                    }
                    Value::Object(info)
                })
                .collect();
            Some(json!({ "id": id.to_string(), "active": id == workspace.active_pane_id(), "tabs": tabs }))
        })
        .collect()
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
}
