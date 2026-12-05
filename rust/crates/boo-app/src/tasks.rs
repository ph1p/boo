//! Agent tasks, recipes and the orchestrator's reads: `new_agent_task`,
//! `task_status`, `task_diff`, `merge_task`, `discard_task`, `run_recipe`,
//! `list_recipes`, `get_view`, `agent_timeline` and `wait_for_events`, as
//! Swift's `MainWindowController+AgentTasks`, `+TaskIPC`, `+Recipes` and
//! `WindowManager+Orchestrator` answer them. Reply keys and error texts
//! match Swift's.
//!
//! The [`STAGED_COMMANDS`] run git between short model steps
//! ([`run_staged`]): the socket handler locks the core per step, so other
//! clients are answered while git works. `merge_task` and `discard_task` ask the user
//! through [`Frontend::confirm`] with the card text Swift shows; a refusal
//! (the default for a frontend that can't ask) changes nothing.

use crate::agents::{event_data, AgentRuntime, Host};
use crate::events::Events;
use crate::frontend::Frontend;
use crate::state::AppState;
use boo_core::agents::kind::{with_task_setup, ShellSyntax};
use boo_core::agents::{AgentCrew, AgentKind};
use boo_core::orchestrator_events::wait_arguments;
use boo_core::pane::Pane;
use boo_core::path::{expanding_tilde, last_path_component};
use boo_core::recipe::{self, PlanTab};
use boo_core::review;
use boo_core::workspace::{SidebarWorkspaceState, Workspace};
use boo_core::worktree::{self, Info, Snapshot};
use boo_core::{Id, PaneDirection, SplitDirection, SplitTree};
use boo_ipc::server::{error_reply, ok_reply};
use boo_ipc::{Message, MessageExt};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The commands [`dispatch`] answers.
pub const COMMANDS: &[&str] = &[
    "new_agent_task",
    "task_status",
    "task_diff",
    "merge_task",
    "discard_task",
    "run_recipe",
    "list_recipes",
    "get_view",
    "agent_timeline",
    "wait_for_events",
];

/// Swift's `MainWindowController.taskCommands`.
pub const TASK_COMMANDS: &[&str] = &["task_status", "task_diff", "merge_task", "discard_task"];

type Reply = Result<Message, Message>;

fn fail(text: impl Into<String>) -> Message {
    error_reply(text)
}

/// Answers one of [`COMMANDS`]; None for other commands. A frontend's
/// [`Frontend::handle_command`] goes first. `wait_for_events` answers at
/// once here; the socket handler holds it until an event comes.
pub fn dispatch(
    runtime: &mut AgentRuntime,
    state: &mut AppState,
    frontend: &mut dyn Frontend,
    events: &Events,
    cmd: &str,
    message: &Message,
) -> Option<Message> {
    if !COMMANDS.contains(&cmd) {
        return None;
    }
    if let Some(reply) = frontend.handle_command(cmd, message) {
        return Some(reply);
    }
    let mut tasks = Tasks { runtime, state, frontend, events };
    Some(tasks.run(cmd, message).unwrap_or_else(|error| error))
}

struct Tasks<'a> {
    runtime: &'a mut AgentRuntime,
    state: &'a mut AppState,
    frontend: &'a mut dyn Frontend,
    events: &'a Events,
}

/// What `new_agent_task` opened.
struct Launch {
    tab: Option<Id>,
    workspace: Id,
}

impl Tasks<'_> {
    fn run(&mut self, cmd: &str, message: &Message) -> Reply {
        let message = self.resolve_handle(message)?;
        let message = &message;
        match cmd {
            "wait_for_events" => {
                let (since, _) = wait_arguments(message, self.runtime.log.seq());
                Ok(event_data(self.runtime.log.response(since)))
            }
            "agent_timeline" => self.agent_timeline(message),
            _ if STAGED_COMMANDS.contains(&cmd) => {
                let (runtime, state, frontend, events) =
                    (&mut *self.runtime, &mut *self.state, &mut *self.frontend, self.events);
                let mut lock = |access: &mut ModelAccess<'_>| access(runtime, state, frontend);
                Ok(run_staged(events, cmd, message, false, &mut lock))
            }
            _ => {
                if self.state.window().is_none() {
                    return Err(fail("no window"));
                }
                match cmd {
                    "run_recipe" => self.run_recipe(message),
                    "list_recipes" => Ok(self.list_recipes()),
                    _ => Ok(self.get_view(message)),
                }
            }
        }
    }

    // MARK: Callers and handles

    /// The tab a command came from: its `token`'s tab, else the active tab
    /// of its `pane_id`. Unlike the agent commands, never the active tab:
    /// a plain `boo run` from outside Boo has no caller.
    fn caller(&self, message: &Message) -> Option<Id> {
        if let Some(tab) = message.str("token").and_then(|token| self.frontend.tab_for_token(token)) {
            return Some(tab);
        }
        let pane = message.str("pane_id").and_then(|raw| raw.parse::<Id>().ok())?;
        let (window, workspace) = self.state.locate_pane(pane)?;
        self.state.windows[window].workspaces[workspace].pane(pane)?.active_tab().map(|tab| tab.id)
    }

    /// A handle (`t3`, `parent`) in `tab_id` as the tab's id, as Swift's
    /// `dispatchGated` resolves it.
    fn resolve_handle(&self, message: &Message) -> Result<Message, Message> {
        let mut json = message.clone();
        if let Some(reference) = message.str("tab_id") {
            if reference.parse::<Id>().is_err() {
                let caller = self.caller(message);
                let Some(tab) = self.runtime.agents.crew.resolve(reference, caller) else {
                    return Err(fail(format!("no agent {reference} (list_agents shows handles)")));
                };
                json.insert("tab_id".into(), json!(tab.to_string()));
            }
        }
        Ok(json)
    }

    /// The profile a task starts with: the `profile` argument, else the agents
    /// plugin's `taskProfile`; none (or empty) leaves the normal resolution.
    fn task_profile(&self, message: &Message) -> Option<String> {
        let asked = message.str("profile").unwrap_or_default().trim();
        let name = if asked.is_empty() {
            self.state.settings.plugin_string("agents", "taskProfile", "")
        } else {
            asked.to_string()
        };
        let name = name.trim().to_string();
        (!name.is_empty()).then_some(name)
    }

    fn home(&self) -> String {
        self.state.paths.home().to_string_lossy().into_owned()
    }

    fn post(&mut self, kind: &str, data: Value) {
        self.runtime.log.post(kind, event_data(data));
    }

    // MARK: new_agent_task (MainWindowController+AgentTasks)

    /// `new_agent_task` up to git: checks the arguments and reads what the
    /// worktree needs. A helper (`worktree: false`) opens here and is done.
    fn agent_task_plan(&mut self, message: &Message) -> Result<TaskPlan, Message> {
        let message = self.resolve_handle(message)?;
        if self.state.window().is_none() {
            return Err(fail("no window"));
        }
        let name = message.str("name").unwrap_or_default().to_string();
        let prompt = message.str("prompt").unwrap_or_default().to_string();
        if name.is_empty() && prompt.is_empty() {
            return Err(fail("missing name or prompt"));
        }
        let Some(kind) = AgentKind::from_ipc_name(message.str("agent").unwrap_or("claude")) else {
            return Err(fail(format!("agent must be one of {}", AgentKind::ipc_name_list())));
        };
        let caller = self.caller(&message);
        if message.bool("worktree") == Some(false) {
            return Err(self.new_helper_agent(&message, kind, &name, &prompt, caller).unwrap_or_else(|error| error));
        }
        let home = self.home();
        let repo = message.str("repo").filter(|repo| !repo.is_empty()).map(|repo| expanding_tilde(repo, &home));
        if self.state.active_workspace().is_none() && repo.is_none() {
            return Err(fail("missing repo"));
        }
        let folders = if repo.is_some() { Vec::new() } else { self.candidate_folders() };
        let title = if name.is_empty() { AgentCrew::short_name(&prompt, AgentCrew::SHORT_NAME_LIMIT) } else { name };
        let root = worktree::default_root(
            &self.state.settings.plugin_string("agents", "worktreeFolder", ""),
            &self.state.paths.worktrees_dir().to_string_lossy(),
            &home,
        );
        let profile = self.task_profile(&message);
        let setup = self.state.settings.plugin_string("agents", "taskSetup", "");
        let syntax = self.frontend.shell_syntax();
        let launch = with_task_setup(&kind.start_command(message.str("model"), &prompt, syntax), &setup, syntax);
        Ok(TaskPlan { message, kind, caller, title, repo, folders, root, home, launch, profile })
    }

    /// `new_agent_task` after git: opens the task's terminal on `info`.
    fn open_agent_task(&mut self, plan: &TaskPlan, info: &Info) -> Message {
        let (caller, title) = (plan.caller, &plan.title);
        let opened = match caller
            .and_then(|caller| self.open_beside_caller(caller, &info.path, &plan.launch, plan.profile.as_deref()))
        {
            Some(opened) => opened,
            None => self.open_task_workspace(&info.path, title, &plan.launch, plan.profile.as_deref()),
        };
        if let (Some(caller), Some(tab)) = (caller, opened.tab) {
            self.runtime.owned.insert(tab);
            self.runtime.agents.link(tab, caller, title);
            self.runtime.return_to_caller(caller, opened.workspace);
        }
        let handle = opened.tab.map(|tab| self.runtime.agents.crew.handle(tab));
        let task = json!({
            "tab_id": opened.tab.map(|tab| tab.to_string()),
            "handle": handle,
            "workspace_id": opened.workspace.to_string(),
            "path": info.path,
            "branch": info.branch,
            "name": title,
            "agent": plan.message.str("agent").unwrap_or("claude"),
        });
        self.post("task_spawned", task.clone());
        let mut reply = event_data(task);
        reply.insert("ok".into(), json!(true));
        reply
    }

    /// Swift's `agentTaskCandidateFolders`: the active tab's folder when it is
    /// inside the workspace folder, else both.
    fn candidate_folders(&self) -> Vec<String> {
        let Some(workspace) = self.state.active_workspace() else {
            return vec![self.state.settings.default_folder()];
        };
        let folder = workspace.folder_path.clone();
        let Some(cwd) = workspace.active_working_directory().map(|cwd| expanding_tilde(cwd, &self.home())) else {
            return vec![folder];
        };
        let inside = cwd == folder || Path::new(&cwd).starts_with(Path::new(&folder));
        if inside {
            vec![cwd]
        } else {
            vec![cwd, folder]
        }
    }

    /// Swift's `openTaskBesideCaller`: a tab behind the caller's in its pane.
    fn open_beside_caller(&mut self, caller: Id, cwd: &str, launch: &str, profile: Option<&str>) -> Option<Launch> {
        let location = self.state.locate_tab(caller)?;
        let workspace = &mut self.state.windows[location.window].workspaces[location.workspace];
        if workspace.tmux_window_id.is_some() {
            return None;
        }
        let workspace_id = workspace.id;
        let (pane, tab) = open_helper_tab(workspace, location.pane, caller, cwd)?;
        crate::launch::prepare_task(self.state, self.frontend, tab, cwd, profile);
        self.frontend.open_terminal_in(tab, pane, cwd, Some(launch));
        Some(Launch { tab: Some(tab), workspace: workspace_id })
    }

    /// Swift's `openWorkspace(path:name:initialLaunch:)`.
    fn open_task_workspace(&mut self, path: &str, title: &str, launch: &str, profile: Option<&str>) -> Launch {
        let mut workspace = Workspace::new(path, SidebarWorkspaceState::default());
        let name = if title.is_empty() { last_path_component(path).to_string() } else { title.to_string() };
        workspace.custom_name = Some(name);
        let pane = workspace.active_pane_id();
        let tab = workspace.pane(pane).and_then(|pane| pane.tabs().last()).map(|tab| tab.id);
        let id = workspace.id;
        self.push_workspace(workspace);
        if let Some(tab) = tab {
            crate::launch::prepare_task(self.state, self.frontend, tab, path, profile);
            self.frontend.open_terminal_in(tab, pane, path, Some(launch));
        }
        Launch { tab, workspace: id }
    }

    fn push_workspace(&mut self, workspace: Workspace) {
        let id = workspace.id;
        let Some(window) = self.state.window_mut() else { return };
        window.workspaces.push(workspace);
        let index = window.workspaces.len() - 1;
        let changed = window.active_workspace != Some(index);
        window.active_workspace = Some(index);
        if changed {
            self.events.workspace_switched(id);
        }
    }

    /// Swift's `ipcNewHelperAgent`: an agent beside the caller, in its folder.
    fn new_helper_agent(
        &mut self,
        message: &Message,
        kind: AgentKind,
        name: &str,
        prompt: &str,
        caller: Option<Id>,
    ) -> Reply {
        let location = caller.and_then(|caller| self.state.locate_tab(caller));
        let (window, index) = match &location {
            Some(location) => (location.window, location.workspace),
            None => {
                let window = self.state.active_window;
                let index = self
                    .state
                    .window()
                    .and_then(|window| window.active_workspace)
                    .ok_or_else(|| fail("no workspace"))?;
                (window, index)
            }
        };
        let home = self.home();
        let workspace = &mut self.state.windows[window].workspaces[index];
        let anchor = location.as_ref().map_or_else(|| workspace.active_pane_id(), |location| location.pane);
        let cwd = match message.str("cwd") {
            Some(cwd) => expanding_tilde(cwd, &home),
            None => location
                .as_ref()
                .and_then(|location| workspace.pane(location.pane)?.tabs().get(location.tab_index))
                .map_or_else(|| workspace.folder_path.clone(), |tab| tab.working_directory().to_string()),
        };
        let launch = kind.start_command(message.str("model"), prompt, self.frontend.shell_syntax());
        let opened = match (caller, &location) {
            (Some(caller), Some(_)) if workspace.tmux_window_id.is_none() => {
                open_helper_tab(workspace, anchor, caller, &cwd)
            }
            _ => split_helper_pane(workspace, anchor, &cwd),
        };
        let Some((pane, tab)) = opened else {
            return Err(fail("could not open a pane for the helper"));
        };
        let workspace_id = workspace.id;
        let profile = self.task_profile(message);
        crate::launch::prepare_task(self.state, self.frontend, tab, &cwd, profile.as_deref());
        self.frontend.open_terminal_in(tab, pane, &cwd, Some(&launch));
        let title =
            if name.is_empty() { AgentCrew::short_name(prompt, AgentCrew::SHORT_NAME_LIMIT) } else { name.into() };
        if let Some(caller) = caller {
            self.runtime.owned.insert(tab);
            self.runtime.agents.link(tab, caller, &title);
        }
        let task = json!({
            "tab_id": tab.to_string(),
            "handle": self.runtime.agents.crew.handle(tab),
            "pane_id": pane.to_string(),
            "workspace_id": workspace_id.to_string(),
            "path": cwd,
            "name": title,
            "agent": message.str("agent").unwrap_or("claude"),
        });
        self.post("task_spawned", task.clone());
        let mut reply = event_data(task);
        reply.insert("ok".into(), json!(true));
        Ok(reply)
    }

    // MARK: Task commands (MainWindowController+TaskIPC)

    /// The tab, folders and ids a task command needs, read under the lock.
    fn task_target(&self, message: &Message) -> Result<TaskTarget, Message> {
        let message = self.resolve_handle(message)?;
        let tab = message.str("tab_id").and_then(|raw| raw.parse::<Id>().ok()).ok_or_else(|| fail("missing tab_id"))?;
        let location = self.state.locate_tab(tab).ok_or_else(|| fail("no tab with that tab_id"))?;
        let workspace = &self.state.windows[location.window].workspaces[location.workspace];
        let mut folders = Vec::new();
        // A task opened beside its caller shares the caller's workspace, so its
        // worktree is the tab's directory, not the workspace folder.
        if let Some(tab) = workspace.pane(location.pane).and_then(|pane| pane.tabs().get(location.tab_index)) {
            folders.push(tab.working_directory().to_string());
        }
        folders.push(workspace.folder_path.clone());
        Ok(TaskTarget { tab, folders, workspace: workspace.id, home: self.home(), message })
    }

    /// The approval card's text (Swift's `prepareTaskCard`) with the agent's
    /// `summary` after it; true when the user approved.
    fn approve(&mut self, cmd: &str, tab: Id, card: String, message: &Message) -> bool {
        let summary = message.str("summary").map(str::trim).unwrap_or_default();
        let text = if summary.is_empty() { card } else { format!("{card}\n\nAgent: {summary}") };
        let approved = self.frontend.confirm(&text);
        if !approved {
            self.resolved(cmd, tab, "denied", None);
        }
        approved
    }

    /// Swift's `OrchestratorEvents.approvalResolved`.
    fn resolved(&mut self, cmd: &str, tab: Id, outcome: &str, reply: Option<&Message>) {
        let mut data = json!({
            "approval_id": Id::new().to_string(),
            "cmd": cmd,
            "outcome": outcome,
            "tab_ids": [tab.to_string()],
        });
        if let Some(reply) = reply {
            data["result"] = json!(if reply.bool("ok") == Some(false) { "error" } else { "ok" });
            if let Some(error) = reply.str("error") {
                data["error"] = json!(error);
            }
        }
        self.post("approval_resolved", data);
    }

    /// Swift's `closeAndRemoveAgentTask`: the task's tab when it runs beside
    /// its caller, else its whole workspace.
    fn close_task(&mut self, info: &Info, tab: Id) {
        let Some(location) = self.state.locate_tab(tab) else { return };
        let window = &mut self.state.windows[location.window];
        let owns_workspace = worktree::standardized(&window.workspaces[location.workspace].folder_path) == info.path;
        if !owns_workspace {
            self.frontend.close_terminal(tab);
            self.state.close_tab(tab);
            return;
        }
        if window.workspaces.len() == 1 {
            let folder = self.state.settings.default_folder();
            let window = &mut self.state.windows[location.window];
            window.workspaces[0] = Workspace::new(folder, SidebarWorkspaceState::default());
            window.active_workspace = Some(0);
            return;
        }
        window.workspaces.remove(location.workspace);
        let count = window.workspaces.len();
        window.active_workspace =
            window.active_workspace.map(
                |active| {
                    if active > location.workspace {
                        active - 1
                    } else {
                        active.min(count - 1)
                    }
                },
            );
    }

    // MARK: Recipes (MainWindowController+Recipes)

    fn run_recipe(&mut self, message: &Message) -> Reply {
        let home = self.home();
        let directory = self.state.paths.recipes_dir();
        let path = match (message.str("path").filter(|path| !path.is_empty()), message.str("name")) {
            (Some(path), _) => expanding_tilde(path, &home),
            (None, Some(name)) if !name.is_empty() => {
                recipe::entry(name, &directory).map_err(|error| fail(error.message(Some(&home))))?.path
            }
            _ => return Err(fail("run_recipe needs name or path")),
        };
        let fallback = Path::new(&path).file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
        let loaded = recipe::load(&path).map_err(|error| fail(error.message(Some(&home))))?;
        let plan = loaded.plan(&home).map_err(|error| fail(error.message(Some(&home))))?;
        let mut workspace = Workspace::restored(plan.folder.clone(), Id::new(), plan.tree.clone(), plan.first_pane);
        let mut launches = Vec::new();
        let syntax = self.frontend.shell_syntax();
        for id in plan.tree.leaf_ids() {
            let mut pane = Pane::new(id);
            for tab in plan.panes.get(&id).map(Vec::as_slice).unwrap_or_default() {
                let index = pane.add_tab(&tab.cwd, None);
                if let Some(command) = recipe_launch(tab, syntax) {
                    launches.push((pane.tabs()[index].id, id, tab.cwd.clone(), command));
                }
            }
            pane.set_active_tab(0);
            workspace.restore_pane(pane);
        }
        workspace.custom_name = Some(loaded.name.filter(|name| !name.is_empty()).unwrap_or(fallback));
        let id = workspace.id;
        let name = workspace.display_name();
        self.push_workspace(workspace);
        for (tab, pane, cwd, command) in launches {
            self.frontend.open_terminal_in(tab, pane, &cwd, Some(&command));
        }
        let mut reply = ok_reply();
        reply.insert("workspace_id".into(), json!(id.to_string()));
        reply.insert("name".into(), json!(name));
        Ok(reply)
    }

    fn list_recipes(&self) -> Message {
        let recipes: Vec<Value> = recipe::list(&self.state.paths.recipes_dir())
            .into_iter()
            .map(|entry| {
                let folder = recipe::load(&entry.path).ok().map(|recipe| recipe.folder);
                json!({"name": entry.name, "path": entry.path, "folder": folder})
            })
            .collect();
        let mut reply = ok_reply();
        reply.insert("recipes".into(), json!(recipes));
        reply
    }

    // MARK: Orchestrator reads (WindowManager+Orchestrator)

    /// Swift's `remoteGetView`. `known` maps a pane id to the `hash` the
    /// client has: that pane's body is left out while unchanged. A pane in
    /// `streamed` (the client gets its output live) sends only its size. The
    /// body is `vt` when the frontend reads styled screens, else `text`; a
    /// frontend that knows no grid sizes sends `text` always.
    fn get_view(&self, message: &Message) -> Message {
        let mut reply = ok_reply();
        let Some(workspace) = self.state.active_workspace() else {
            reply.insert("layout".into(), Value::Null);
            reply.insert("panes".into(), json!({}));
            reply.insert("active".into(), json!(""));
            return reply;
        };
        let tree = workspace.displayed_tree();
        let mut panes = Message::new();
        for id in tree.leaf_ids() {
            let Some(pane) = workspace.pane(id) else { continue };
            let tab = pane.active_tab();
            let mut entry = Message::new();
            entry.insert("title".into(), json!(tab.map(|tab| tab.title()).unwrap_or_default()));
            entry.insert("cwd".into(), json!(tab.map(|tab| tab.working_directory()).unwrap_or_default()));
            entry.insert("kind".into(), json!(tab.map_or("terminal", |tab| tab.content_type().raw())));
            entry.insert("tabs".into(), json!(pane.tabs().len()));
            if let Some(tab) = tab {
                entry.insert("tab".into(), json!(tab.id.to_string()));
                self.view_screen(tab.id, &id.to_string(), message, &mut entry);
            }
            panes.insert(id.to_string(), Value::Object(entry));
        }
        reply.insert("layout".into(), view_layout(&tree));
        reply.insert("panes".into(), Value::Object(panes));
        reply.insert("active".into(), json!(workspace.active_pane_id().to_string()));
        reply.insert("zoomed".into(), json!(workspace.zoomed_pane_id().is_some()));
        reply
    }

    /// A pane's screen in its `get_view` entry (see [`Self::get_view`]).
    fn view_screen(&self, tab: Id, key: &str, message: &Message, entry: &mut Message) {
        let grid = self.frontend.grid_size(tab).filter(|(cols, rows)| *cols > 0 && *rows > 0);
        let Some((cols, rows)) = grid else {
            if let Some(text) = self.frontend.read_screen(tab, None) {
                entry.insert("text".into(), json!(text));
            }
            return;
        };
        entry.insert("cols".into(), json!(cols));
        entry.insert("rows".into(), json!(rows));
        let streamed = message.get("streamed").and_then(Value::as_array);
        if streamed.is_some_and(|panes| panes.iter().any(|pane| pane.as_str() == Some(key))) {
            entry.insert("live".into(), json!(true));
            return;
        }
        let vt = self.frontend.read_styled(tab);
        let key_name = if vt.is_some() { "vt" } else { "text" };
        let body = vt.or_else(|| self.frontend.read_screen(tab, None)).unwrap_or_default();
        let hash = view_hash(cols, rows, &body);
        let known = message.get("known").and_then(|known| known.get(key)).and_then(Value::as_str);
        if known != Some(hash.as_str()) {
            entry.insert(key_name.into(), json!(body));
        }
        entry.insert("hash".into(), json!(hash));
    }

    /// Swift's `AgentInbox.timeline`: `{tab_id | session_id, turns?}`, what
    /// the session did, with its last `turns` (default 10) prompts. `open`
    /// (show it in a tab) has no timeline view here.
    fn agent_timeline(&mut self, message: &Message) -> Reply {
        let tab = message.str("tab_id").and_then(|raw| raw.parse::<Id>().ok());
        let session = message.str("session_id").filter(|id| !id.is_empty()).map(str::to_string).or_else(|| {
            tab.and_then(|tab| self.runtime.agents.inbox.items.get(&tab)).and_then(|item| item.session_id.clone())
        });
        let Some(session) = session else {
            return Err(fail(if tab.is_none() { "missing tab_id or session_id" } else { "no session for this tab" }));
        };
        let turns = message.int("turns").map_or(10, |turns| turns.max(0) as usize);
        let timeline = transcript(&session, &self.home()).and_then(|path| self.runtime.timelines.load(&path));
        let Some(timeline) = timeline else {
            return Err(fail(format!("no transcript for session {session}")));
        };
        Ok(timeline.serialize(turns))
    }
}

/// What `new_agent_task` needs once the lock is let go.
struct TaskPlan {
    message: Message,
    kind: AgentKind,
    caller: Option<Id>,
    title: String,
    /// The `repo` argument; else the repo is found among `folders`.
    repo: Option<String>,
    folders: Vec<String>,
    root: String,
    home: String,
    launch: String,
    /// The profile the task's tab starts with; none leaves the normal rules.
    profile: Option<String>,
}

/// The commands [`run_staged`] answers.
pub const STAGED_COMMANDS: &[&str] = &["new_agent_task", "task_status", "task_diff", "merge_task", "discard_task"];

/// `new_agent_task` or one of [`TASK_COMMANDS`], with git run outside `lock`
/// (see [`run_task_command`]). `ask_frontend` lets
/// [`Frontend::handle_command`] answer first.
pub fn run_staged(events: &Events, cmd: &str, message: &Message, ask_frontend: bool, lock: &mut Lock<'_>) -> Message {
    if cmd != "new_agent_task" {
        return run_task_command(events, cmd, message, ask_frontend, lock);
    }
    let plan = locked(lock, events, |tasks| {
        if ask_frontend {
            if let Some(reply) = tasks.frontend.handle_command(cmd, message) {
                return Err(reply);
            }
        }
        tasks.agent_task_plan(message)
    });
    let plan = match plan {
        Ok(plan) => plan,
        Err(reply) => return reply,
    };
    let repo = plan.repo.clone().unwrap_or_else(|| {
        plan.folders
            .iter()
            .filter(|folder| Path::new(folder).exists())
            .find_map(|folder| worktree::main_root(folder))
            .unwrap_or_else(|| plan.folders[0].clone())
    });
    let home = Some(plan.home.as_str());
    let info = match worktree::create(&repo, &plan.title, plan.message.str("base"), &plan.root, home) {
        Ok(info) => info,
        Err(error) => return fail(error.0),
    };
    worktree::record_agent_kind(plan.kind.ipc_name(), &info.path);
    locked(lock, events, |tasks| tasks.open_agent_task(&plan, &info))
}

// MARK: Task commands in stages (MainWindowController+TaskIPC)

/// Runs `f` on the model: what [`run_task_command`]'s `lock` hands over.
pub type ModelAccess<'a> = dyn FnMut(&mut AgentRuntime, &mut AppState, &mut dyn Frontend) + 'a;

/// Gives a [`ModelAccess`] the model, e.g. by locking the app core first.
pub type Lock<'a> = dyn FnMut(&mut ModelAccess<'_>) + 'a;

/// Runs `f` with the model under `lock` and returns what it returns.
fn locked<R>(lock: &mut Lock<'_>, events: &Events, f: impl FnOnce(&mut Tasks<'_>) -> R) -> R {
    let mut f = Some(f);
    let mut out = None;
    lock(&mut |runtime, state, frontend| {
        if let Some(f) = f.take() {
            let mut tasks = Tasks { runtime, state, frontend, events };
            out = Some(f(&mut tasks));
        }
    });
    out.expect("the lock runs its closure")
}

/// What a task command acts on, read from the model.
struct TaskTarget {
    message: Message,
    tab: Id,
    folders: Vec<String>,
    workspace: Id,
    home: String,
}

/// One of [`TASK_COMMANDS`] as Swift's `handleTaskCommand` runs it: the model
/// is read and changed under `lock`, git runs between those steps without it
/// (Swift's `Task.detached`), so a slow repository blocks no other command.
/// The approval question is asked under `lock`, since the frontend lives
/// there. `ask_frontend` lets [`Frontend::handle_command`] answer first.
pub fn run_task_command(
    events: &Events,
    cmd: &str,
    message: &Message,
    ask_frontend: bool,
    lock: &mut Lock<'_>,
) -> Message {
    let target = locked(lock, events, |tasks| {
        if ask_frontend {
            if let Some(reply) = tasks.frontend.handle_command(cmd, message) {
                return Err(reply);
            }
        }
        tasks.task_target(message)
    });
    let target = match target {
        Ok(target) => target,
        Err(reply) => return reply,
    };
    let mut reply = task_git(events, cmd, &target, lock).unwrap_or_else(|error| error);
    // Swift merges the ids in, the reply's own keys first.
    for (key, value) in [("tab_id", target.tab), ("workspace_id", target.workspace)] {
        reply.entry(key).or_insert_with(|| json!(value.to_string()));
    }
    reply
}

fn task_git(events: &Events, cmd: &str, target: &TaskTarget, lock: &mut Lock<'_>) -> Reply {
    let home = Some(target.home.as_str());
    let Some(info) = target.folders.iter().find_map(|folder| worktree::info(folder)) else {
        let folder = worktree::abbreviate(&target.folders[0], home);
        return Err(fail(format!("{folder} is not an agent task worktree")));
    };
    let (message, tab) = (&target.message, target.tab);
    match cmd {
        "task_status" => Ok(status_reply(&info, home)),
        "task_diff" => {
            let changes = review::changes(&info.path, home).map_err(|error| fail(error.0))?;
            Ok(diff_reply(&changes, message.bool("stat_only").unwrap_or(false)))
        }
        "merge_task" => {
            let cleanup = message.bool("cleanup").unwrap_or(true);
            let (card, head) = worktree::merge_card(&info, cleanup, home);
            if !locked(lock, events, |tasks| tasks.approve(cmd, tab, card, message)) {
                return Err(fail("The user denied merge_task"));
            }
            let reply = merge_approved(events, &info, head.as_deref(), cleanup, tab, home, lock);
            locked(lock, events, |tasks| tasks.resolved(cmd, tab, "allowed", Some(&reply)));
            Ok(reply)
        }
        _ => {
            let status = worktree::status(&info);
            let card = worktree::discard_summary(&info, &status);
            let pinned = worktree::snapshot(&info);
            if !locked(lock, events, |tasks| tasks.approve(cmd, tab, card, message)) {
                return Err(fail("The user denied discard_task"));
            }
            let reply = discard_approved(events, &info, &pinned, tab, lock);
            locked(lock, events, |tasks| tasks.resolved(cmd, tab, "allowed", Some(&reply)));
            Ok(reply)
        }
    }
}

fn merge_approved(
    events: &Events,
    info: &Info,
    head: Option<&str>,
    cleanup: bool,
    tab: Id,
    home: Option<&str>,
    lock: &mut Lock<'_>,
) -> Message {
    let check = worktree::merge_check(info);
    if let Some(blocker) = check.blocker() {
        let mut reply = fail(check.blocker_message(info, home).unwrap_or_default());
        reply.insert("blocker".into(), json!(blocker));
        return reply;
    }
    if let Err(error) = worktree::merge(info, head, home) {
        return fail(error.0);
    }
    let mut reply = ok_reply();
    reply.insert("merged".into(), json!(check.status.ahead));
    reply.insert("target".into(), json!(check.status.target));
    if cleanup {
        locked(lock, events, |tasks| tasks.close_task(info, tab));
        if let Some(kept) = worktree::remove_merged(info, home) {
            reply.insert("kept".into(), json!(kept));
        }
    }
    reply
}

fn discard_approved(events: &Events, info: &Info, approved: &Snapshot, tab: Id, lock: &mut Lock<'_>) -> Message {
    // Checked before the agent's tab closes, and again before deleting.
    if let Some(change) = worktree::changes(approved, &worktree::snapshot(info), info) {
        return fail(format!(
            "The task changed since the user approved discarding it: {change}. Nothing was deleted; ask again."
        ));
    }
    locked(lock, events, |tasks| tasks.close_task(info, tab));
    match worktree::discard(info, Some(approved), SystemTime::now()) {
        Ok(restore) => {
            let mut reply = ok_reply();
            reply.insert("restore".into(), json!(restore));
            reply
        }
        Err(error) => fail(error.0),
    }
}

/// `get_state`'s `agents`: those waiting for the user.
pub fn remote_agents(
    runtime: &mut AgentRuntime,
    state: &mut AppState,
    frontend: &mut dyn Frontend,
    events: &Events,
) -> Value {
    let host = Host { state, frontend, events };
    json!(runtime.agents.inbox.remote_items(&host))
}

/// Swift's `openHelperTab` on the model: a tab behind the shown one in
/// `pane`, in `caller`'s crew. Falls back to a split when the pane is gone.
fn open_helper_tab(workspace: &mut Workspace, pane_id: Id, caller: Id, cwd: &str) -> Option<(Id, Id)> {
    let Some(pane) = workspace.pane_mut(pane_id) else {
        return split_helper_pane(workspace, pane_id, cwd);
    };
    let shown = pane.active_tab_index();
    let index = pane.add_tab(cwd, None);
    let tab = pane.tabs()[index].id;
    if let Some(shown) = shown {
        let shown_id = pane.tabs()[shown].id;
        pane.join_crew(tab, caller);
        if let Some(shown) = pane.index_of(shown_id) {
            pane.set_active_tab(shown);
        }
    } else {
        pane.join_crew(tab, caller);
    }
    Some((pane_id, tab))
}

/// Swift's `splitHelperPane`: a pane to the right of `anchor`, unfocused.
fn split_helper_pane(workspace: &mut Workspace, anchor: Id, cwd: &str) -> Option<(Id, Id)> {
    let pane = workspace.split_pane_toward(anchor, PaneDirection::Right, false, Some(cwd), false)?;
    let tab = workspace.pane(pane)?.active_tab()?.id;
    Some((pane, tab))
}

/// What a recipe tab types into its shell: the environment, then the command.
fn recipe_launch(tab: &PlanTab, syntax: ShellSyntax) -> Option<String> {
    if !tab.has_launch() {
        return None;
    }
    let mut parts: Vec<String> = tab.env.iter().map(|(key, value)| syntax.set_env(key, value)).collect();
    parts.extend(tab.command.clone());
    parts.into_iter().reduce(|line, next| syntax.then(&line, &next))
}

/// `task_status`'s reply.
fn status_reply(info: &Info, home: Option<&str>) -> Message {
    let check = worktree::merge_check(info);
    event_data(json!({
        "ok": true,
        "path": info.path,
        "branch": info.branch,
        "target": check.status.target,
        "ahead": check.status.ahead,
        "behind": check.behind,
        "dirty": check.status.is_dirty,
        "target_dirty": check.target_dirty,
        "conflicts": check.conflicts,
        "mergeable": check.blocker().is_none(),
        "blocker": check.blocker(),
        "hint": check.blocker_message(info, home),
    }))
}

/// `task_diff`'s reply; `stat_only` leaves out the text.
fn diff_reply(changes: &review::Changes, stat_only: bool) -> Message {
    let files: Vec<Value> = changes
        .files
        .iter()
        .map(|file| {
            let mut entry = json!({
                "path": file.path,
                "status": file.status.name(),
                "additions": file.additions(),
                "deletions": file.deletions(),
            });
            if let Some(old) = &file.old_path {
                entry["old_path"] = json!(old);
            }
            if file.is_binary {
                entry["binary"] = json!(true);
            }
            entry
        })
        .collect();
    let mut reply = event_data(json!({
        "ok": true,
        "base": changes.base,
        "branch": changes.branch,
        "files": files,
        "additions": changes.files.iter().map(review::FileDiff::additions).sum::<usize>(),
        "deletions": changes.files.iter().map(review::FileDiff::deletions).sum::<usize>(),
    }));
    if !stat_only {
        let text = review::unified_text(&changes.files);
        let count = text.chars().count();
        let diff: String = text.chars().take(review::TASK_DIFF_LIMIT).collect();
        reply.insert("diff".into(), json!(diff));
        reply.insert("truncated".into(), json!(count > review::TASK_DIFF_LIMIT));
    }
    reply
}

/// `get_view`'s `hash` of a pane: hex, since a JS number can't hold 64 bits.
fn view_hash(cols: u16, rows: u16, body: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (cols, rows, body).hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

/// Swift's `ipcTree` for `get_view`: `{id}` leaves, `{dir, ratio, a, b}` splits.
fn view_layout(tree: &SplitTree) -> Value {
    match tree {
        SplitTree::Leaf(id) => json!({ "id": id.to_string() }),
        SplitTree::Split { direction, first, second, ratio } => json!({
            "dir": if *direction == SplitDirection::Horizontal { "h" } else { "v" },
            "ratio": ratio,
            "a": view_layout(first),
            "b": view_layout(second),
        }),
    }
}

/// The Claude Code transcript of `session`: `projects/*/<id>.jsonl` under
/// `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
fn transcript(session: &str, home: &str) -> Option<PathBuf> {
    if session.is_empty() || session.contains('/') || session.contains('\\') {
        return None;
    }
    let config = std::env::var("CLAUDE_CONFIG_DIR")
        .ok()
        .map(|dir| expanding_tilde(&dir, home))
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(home).join(".claude"));
    let file = format!("{session}.jsonl");
    std::fs::read_dir(config.join("projects"))
        .ok()?
        .flatten()
        .map(|entry| entry.path().join(&file))
        .find(|path| path.is_file())
}

/// Adds agent data to a `get_layout` reply: every tab an agent runs in gets
/// its `handle` (`t3`) and Swift's `agent` object `{agent, state, message,
/// tool, updated_at, owned}`, where `owned` marks tabs `new_agent_task`
/// opened. An app-scope reply's `attention` counts the agents that wait.
pub fn decorate_layout(runtime: &mut AgentRuntime, reply: &mut Message) {
    if reply.contains_key("attention") {
        let waiting = runtime.agents.inbox.items.values().filter(|item| item.needs_attention()).count();
        reply.insert("attention".into(), json!(waiting));
    }
    for key in ["windows", "panes"] {
        if let Some(value) = reply.get_mut(key) {
            decorate_tabs(runtime, value);
        }
    }
}

/// Walks `windows`, `workspaces` and `panes` down to each tab entry.
fn decorate_tabs(runtime: &mut AgentRuntime, value: &mut Value) {
    let Some(entries) = value.as_array_mut() else { return };
    for entry in entries {
        let Some(object) = entry.as_object_mut() else { continue };
        if let Some(tabs) = object.get_mut("tabs").and_then(Value::as_array_mut) {
            for tab in tabs.iter_mut().filter_map(Value::as_object_mut) {
                decorate_tab(runtime, tab);
            }
        }
        for key in ["workspaces", "panes"] {
            if let Some(nested) = object.get_mut(key) {
                decorate_tabs(runtime, nested);
            }
        }
    }
}

fn decorate_tab(runtime: &mut AgentRuntime, tab: &mut Message) {
    let Some(id) = tab.get("id").and_then(Value::as_str).and_then(|raw| raw.parse::<Id>().ok()) else { return };
    let agents = &mut runtime.agents;
    if let Some(item) = agents.inbox.items.get(&id) {
        tab.insert(
            "agent".into(),
            json!({
                "agent": item.agent,
                "state": item.state.raw_value(),
                "message": item.message,
                "tool": item.tool,
                "updated_at": item.updated_at,
                "owned": runtime.owned.contains(&id),
            }),
        );
        tab.insert("handle".into(), json!(agents.crew.handle(id)));
    } else if agents.crew.handles().contains_key(&id) {
        tab.insert("handle".into(), json!(agents.crew.handle(id)));
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_launch_exports_env_before_the_command() {
        let tab =
            PlanTab { cwd: "/x".into(), command: Some("npm run dev".into()), env: vec![("A".into(), "it's".into())] };
        let posix = ShellSyntax::Posix;
        assert_eq!(recipe_launch(&tab, posix).as_deref(), Some("export A='it'\\''s'; npm run dev"));
        assert_eq!(recipe_launch(&tab, ShellSyntax::PowerShell).as_deref(), Some("$env:A='it''s'; npm run dev"));
        assert_eq!(recipe_launch(&tab, ShellSyntax::Cmd).as_deref(), Some("set \"A=it's\" & npm run dev"));
        let plain = PlanTab { cwd: "/x".into(), command: None, env: Vec::new() };
        assert_eq!(recipe_launch(&plain, posix), None);
        let env_only = PlanTab { cwd: "/x".into(), command: None, env: vec![("B".into(), "1".into())] };
        assert_eq!(recipe_launch(&env_only, posix).as_deref(), Some("export B='1'"));
    }

    #[test]
    fn view_layout_names_splits() {
        let a = Id::new();
        let b = Id::new();
        let tree = SplitTree::Split {
            direction: SplitDirection::Horizontal,
            first: Box::new(SplitTree::Leaf(a)),
            second: Box::new(SplitTree::Leaf(b)),
            ratio: 0.5,
        };
        assert_eq!(
            view_layout(&tree),
            json!({"dir": "h", "ratio": 0.5, "a": {"id": a.to_string()}, "b": {"id": b.to_string()}})
        );
    }

    #[test]
    fn transcript_rejects_paths() {
        assert_eq!(transcript("../x", "/nonexistent-home"), None);
        assert_eq!(transcript("", "/nonexistent-home"), None);
    }
}
