//! The socket's control commands (`Command::Control`). Reply keys and error
//! texts match Swift's.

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

mod layout;
#[cfg(test)]
mod tests;
mod window;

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

/// Smallest pane side when resizing.
pub const MIN_PANE_DIMENSION: f64 = 80.0;

/// Browser commands. Boo cannot drive its browser for agents yet and refuses them.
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
    "move_tab_to_new_window",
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
/// get theirs when next shown.
pub fn sync_terminals(state: &mut AppState, frontend: &mut dyn Frontend) {
    let mut live = HashSet::new();
    let mut start = Vec::new();
    for window in &state.windows {
        for (index, workspace) in window.workspaces.iter().enumerate() {
            // A tmux window's terminals come from its client (see [`crate::tmux`]).
            let shown = window.active_workspace == Some(index) && workspace.tmux_window_id.is_none();
            for pane in workspace.panes().values() {
                for tab in pane.tabs() {
                    live.insert(tab.id);
                    if shown
                        && tab.content_type() == ContentType::Terminal
                        && !frontend.has_terminal(tab.id)
                        && !state.is_held_back(tab.id)
                    {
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
            "move_tab_to_new_window" => self.move_tab_to_new_window(message),
            "move_workspace_to_window" => self.move_workspace_to_window(message),
            "merge_all_windows" => Ok(self.merge_all_windows()),
            _ => Err(fail(format!("unknown control command: {cmd}"))),
        }
    }

    fn app_wide(&mut self, cmd: &str, message: &Message) -> Option<Reply> {
        let tab_id = message.str("tab_id").and_then(|raw| raw.parse::<Id>().ok());
        match cmd {
            "get_layout" if message.str("scope") == Some("app") => Some(Ok(self.app_layout())),
            "get_screen" => {
                let tab = tab_id?;
                Some(self.read_tab(tab, message))
            }
            _ if BROWSER_COMMANDS.contains(&cmd) => {
                Some(Err(fail(format!("{cmd}: Boo cannot drive its browser for agents yet"))))
            }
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
        reply
    }

    fn read_tab(&self, tab: Id, message: &Message) -> Reply {
        if !self.frontend.has_terminal(tab) && !self.frontend.is_opening(tab) {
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

    /// Where a new pane goes: `direction` (default right), or the roomiest
    /// side of `pane` for "auto".
    fn split_edge(&self, message: &Message, workspace: usize, pane: Id) -> Result<PaneDirection, Message> {
        match message.get("direction") {
            None => Ok(PaneDirection::Right),
            Some(_) if message.str("direction") == Some("auto") => Ok(self.best_fit(workspace, pane)),
            Some(_) => direction(message),
        }
    }

    /// Side that splits `pane` along its longer edge, from its frame in the
    /// container; right when the frame is unknown.
    fn best_fit(&self, workspace: usize, pane: Id) -> PaneDirection {
        let size = self.frontend.container_size();
        let frames = self.workspace(workspace).split_tree().leaf_frames(Rect::new(0.0, 0.0, size.width, size.height));
        frames.iter().find(|(id, _)| *id == pane).map_or(PaneDirection::Right, |(_, frame)| fit_direction(*frame))
    }

    /// `pane_id` in any workspace of this window,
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

    /// The target pane, if in the shown workspace.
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

    /// The running (or opening) terminal of a pane's active tab.
    fn terminal_of(&self, workspace: usize, pane: Id) -> Result<Id, Message> {
        self.active_tab_of(workspace, pane)
            .filter(|tab| self.frontend.has_terminal(*tab) || self.frontend.is_opening(*tab))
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

    /// Whether new panes of workspace `index` open in the focused tab's
    /// folder rather than the workspace folder.
    fn inherit_cwd(&self, index: usize) -> bool {
        let settings = &self.workspace(index).settings;
        self.state.settings.effective_new_tab_cwd_mode(Some(settings)) == NewTabCwdMode::SamePath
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

/// The `direction` field as a pane direction.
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

/// A split tree as `get_layout`'s nested `pane` / `direction` JSON.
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
