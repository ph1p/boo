//! Agent tasks, recipes and agent reads: `new_agent_task`,
//! `run_recipe`, `list_recipes`, `get_view`, `agent_timeline` and
//! `wait_for_events`. Reply keys and error texts match Swift's.
//!
//! A new agent always opens beside its caller, in the caller's folder:
//! branches, worktrees and merging stay with the user.

use crate::agents::{event_data, AgentRuntime, Host};
use crate::events::Events;
use crate::frontend::Frontend;
use crate::state::AppState;
use boo_core::agents::kind::ShellSyntax;
use boo_core::agents::{AgentCrew, AgentKind, Board, CardStart, Catalog};
use boo_core::orchestrator_events::wait_arguments;
use boo_core::path::expanding_tilde;
use boo_core::recipe::{self, PlanTab};
use boo_core::workspace::Workspace;
use boo_core::{Id, PaneDirection, SplitDirection, SplitTree};
use boo_ipc::server::{error_reply, ok_reply};
use boo_ipc::{Message, MessageExt};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Starts the members the boards ask for (`Agents::board_work`), each
/// in a tab beside its lead, as `new_agent_task` would with the lead as
/// caller.
pub(crate) fn start_card_members(
    runtime: &mut AgentRuntime,
    state: &mut AppState,
    frontend: &mut dyn Frontend,
    events: &Events,
) {
    if runtime.agents.boards.is_empty() {
        return;
    }
    let starts = runtime.agents.board_work(&mut Host { state: &mut *state, frontend: &mut *frontend, events });
    let mut tasks = Tasks { runtime, state, frontend, events };
    for start in starts {
        let started = tasks.start_card_member(&start);
        tasks.runtime.agents.card_started(start.lead, start.card, started);
    }
}

/// The commands [`dispatch`] answers.
pub const COMMANDS: &[&str] =
    &["new_agent_task", "run_recipe", "list_recipes", "crews", "get_view", "agent_timeline", "wait_for_events"];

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
            "crews" => self.crews(message),
            _ => {
                if self.state.window().is_none() {
                    return Err(fail("no window"));
                }
                match cmd {
                    "new_agent_task" => self.new_agent_task(message),
                    "run_recipe" => self.run_recipe(message),
                    "list_recipes" => Ok(self.list_recipes()),
                    _ => Ok(self.get_view(message)),
                }
            }
        }
    }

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

    /// A handle (`t3`, `parent`) in `tab_id` as the tab's id.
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
            self.state.settings.plugin_string(boo_core::settings::AGENTS_PLUGIN_ID, "taskProfile", "")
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

    /// `new_agent_task`: checks the arguments and opens the agent beside its
    /// caller. Boo leaves branches, worktrees and merging to the user.
    fn new_agent_task(&mut self, message: &Message) -> Reply {
        if let Some(crew) = message.str("crew").filter(|crew| !crew.is_empty()) {
            return self.start_crew(message, crew);
        }
        let name = message.str("name").unwrap_or_default();
        let prompt = message.str("prompt").unwrap_or_default();
        if name.is_empty() && prompt.is_empty() {
            return Err(fail("missing name or prompt"));
        }
        let Some(kind) = AgentKind::from_ipc_name(message.str("agent").unwrap_or("claude")) else {
            return Err(fail(format!("agent must be one of {}", AgentKind::ipc_name_list())));
        };
        let caller = self.caller(message);
        self.new_helper_agent(message, kind, name, prompt, caller, Place::Helper)
    }

    /// Starts the lead of the crew file `name` in a new tab, in `cwd` or the
    /// caller's folder, on a fresh board, with the prompt Boo builds from
    /// the crew; the request's prompt is the goal.
    fn start_crew(&mut self, message: &Message, name: &str) -> Reply {
        let caller = self.caller(message);
        let folder = match message.str("cwd").filter(|cwd| !cwd.is_empty()) {
            Some(cwd) => expanding_tilde(cwd, &self.home()),
            None => caller
                .and_then(|tab| self.state.tab_folder(tab))
                .or_else(|| self.state.window().and_then(|window| window.active()).map(|w| w.folder_path.clone()))
                .ok_or_else(|| fail("no folder: pass cwd"))?,
        };
        let catalog = Catalog::load(Path::new(&folder), Some(&self.state.paths.config_dir()));
        let Some(crew) = catalog.crew(name) else {
            let known: Vec<&str> = catalog.crews.iter().map(|crew| crew.name.as_str()).collect();
            return Err(fail(if known.is_empty() {
                format!("no crew {name}: {folder} has no .boo/crews, and ~/.boo/crews has none")
            } else {
                format!("no crew {name}; the crews are {}", known.join(", "))
            }));
        };
        let max_members = crew.max_members.map_or(Board::DEFAULT_MAX_MEMBERS, |max| max as usize);
        let prompt = catalog.lead_prompt(crew, max_members, message.str("prompt")).map_err(fail)?;
        let lead = catalog.agent(&crew.lead).ok_or_else(|| fail("no lead"))?;
        let agent = message.str("agent").or(lead.agent.as_deref()).unwrap_or("claude");
        let kind = AgentKind::infer(agent, Some(agent))
            .ok_or_else(|| fail(format!("agent must be one of {}", AgentKind::ipc_name_list())))?;
        let mut launch = message.clone();
        launch.insert("cwd".into(), json!(folder));
        launch.insert("agent".into(), json!(kind.ipc_name()));
        if let Some(model) = message.str("model").or(lead.model.as_deref()) {
            launch.insert("model".into(), json!(model));
        }
        let title = message.str("name").filter(|name| !name.is_empty()).unwrap_or(&crew.lead);
        let mut reply = self.new_helper_agent(&launch, kind, title, &prompt, caller, Place::Tab)?;
        let tab = reply.str("tab_id").and_then(|id| id.parse::<Id>().ok()).ok_or_else(|| fail("no tab"))?;
        self.runtime.agents.boards.open(tab, &crew.name, crew.members.clone(), max_members);
        reply.insert("crew".into(), json!(crew.name));
        Ok(reply)
    }

    /// An agent beside the caller, in its folder.
    fn new_helper_agent(
        &mut self,
        message: &Message,
        kind: AgentKind,
        name: &str,
        prompt: &str,
        caller: Option<Id>,
        place: Place,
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
        let opened = match (place, caller, &location) {
            _ if workspace.tmux_window_id.is_some() => split_helper_pane(workspace, anchor, &cwd),
            (Place::Tab, ..) => open_tab(workspace, anchor, &cwd),
            (Place::Helper, Some(caller), Some(_)) => open_helper_tab(workspace, anchor, caller, &cwd),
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

    /// Opens a member for a card: the card's agent, else its lead's,
    /// told to read its agent file when the lead's folder has one.
    fn start_card_member(&mut self, start: &CardStart) -> Result<Id, String> {
        let member = self.state.tab_folder(start.lead).and_then(|folder| self.member_file(&folder, &start.owner));
        let lead_agent = self.runtime.agents.inbox.items.get(&start.lead).map(|item| item.agent.clone());
        // A card's --agent and --model win over the member's file.
        let name = start
            .agent
            .clone()
            .or_else(|| member.as_ref().and_then(|member| member.agent.clone()))
            .or(lead_agent)
            .unwrap_or_else(|| "claude".into());
        let model = start.model.clone().or_else(|| member.as_ref().and_then(|member| member.model.clone()));
        let kind = AgentKind::infer(&name, Some(&name))
            .ok_or_else(|| format!("agent must be one of {}", AgentKind::ipc_name_list()))?;
        let mut prompt = start.prompt.clone();
        if let Some(member) = &member {
            let mut role = format!("You are {}: read {} and follow it.", start.owner, member.file);
            if !member.writes.is_empty() {
                role.push_str(&format!(" Edit only: {}.", member.writes.join(", ")));
            }
            prompt = format!("{role}\n{prompt}");
        }
        let mut message = Message::new();
        message.insert("agent".into(), json!(kind.ipc_name()));
        if let Some(model) = &model {
            message.insert("model".into(), json!(model));
        }
        match self.new_helper_agent(&message, kind, &start.owner, &prompt, Some(start.lead), Place::Helper) {
            Ok(reply) => reply.str("tab_id").and_then(|id| id.parse().ok()).ok_or_else(|| "no tab".to_string()),
            Err(error) => Err(error.str("error").unwrap_or("could not open a tab").to_string()),
        }
    }

    /// The agent file for a member named `owner`, from the crew catalog of
    /// `folder`.
    fn member_file(&self, folder: &str, owner: &str) -> Option<MemberFile> {
        let folder = Path::new(folder);
        let catalog = Catalog::load(folder, Some(&self.state.paths.config_dir()));
        let def = catalog.agent(owner)?;
        Some(MemberFile {
            file: def.path.strip_prefix(folder).unwrap_or(&def.path).display().to_string(),
            agent: def.agent.clone(),
            model: def.model.clone(),
            writes: def.writes.clone(),
        })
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
        let (mut workspace, planned) = plan.workspace();
        let launches = launches(planned, self.frontend.shell_syntax());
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

    /// The crews and agent files of `cwd`, else of the caller's folder,
    /// with the global ones of `~/.boo`.
    fn crews(&self, message: &Message) -> Reply {
        let folder = match message.str("cwd").filter(|cwd| !cwd.is_empty()) {
            Some(cwd) => expanding_tilde(cwd, &self.home()),
            None => self
                .caller(message)
                .and_then(|tab| self.state.tab_folder(tab))
                .ok_or_else(|| fail("no folder: pass cwd"))?,
        };
        let catalog = Catalog::load(Path::new(&folder), Some(&self.state.paths.config_dir()));
        let mut reply = ok_reply();
        reply.insert("folder".into(), json!(folder));
        if let Value::Object(map) = catalog.to_json() {
            reply.extend(map);
        }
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

    /// `get_view`. `known` maps a pane id to the `hash` the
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

    /// `agent_timeline`: `{tab_id | session_id, turns?}`, what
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

/// A helper tab in `pane`, nested in `caller`'s tab (its crew); the shown
/// tab stays, so the helper waits in its tab's crew menu. Falls back to a
/// split when the pane or the caller is gone.
fn open_helper_tab(workspace: &mut Workspace, pane_id: Id, caller: Id, cwd: &str) -> Option<(Id, Id)> {
    match workspace.pane_mut(pane_id).and_then(|pane| pane.add_helper(cwd, caller)) {
        Some(tab) => Some((pane_id, tab)),
        None => split_helper_pane(workspace, pane_id, cwd),
    }
}

/// Where a new agent's tab opens.
#[derive(Clone, Copy)]
enum Place {
    /// Nested in its caller's tab (its crew menu), else a split.
    Helper,
    /// A tab of its own in the anchor pane, shown.
    Tab,
}

/// What a crew member's agent file sets for its cards: the file (relative to
/// the project), harness, model and the areas it may edit.
struct MemberFile {
    file: String,
    agent: Option<String>,
    model: Option<String>,
    writes: Vec<String>,
}

/// A new shown tab in `pane_id`; falls back to a split when the pane is gone.
fn open_tab(workspace: &mut Workspace, pane_id: Id, cwd: &str) -> Option<(Id, Id)> {
    match workspace.pane_mut(pane_id) {
        Some(pane) => {
            let index = pane.add_tab(cwd, None);
            Some((pane_id, pane.tabs().get(index)?.id))
        }
        None => split_helper_pane(workspace, pane_id, cwd),
    }
}

/// A pane to the right of `anchor`, unfocused.
fn split_helper_pane(workspace: &mut Workspace, anchor: Id, cwd: &str) -> Option<(Id, Id)> {
    let pane = workspace.split_pane_toward(anchor, PaneDirection::Right, false, Some(cwd), false)?;
    let tab = workspace.pane(pane)?.active_tab()?.id;
    Some((pane, tab))
}

/// The shell launches of a planned workspace: tab, pane, cwd and command line.
pub(crate) fn launches(planned: Vec<(Id, Id, PlanTab)>, syntax: ShellSyntax) -> Vec<(Id, Id, String, String)> {
    planned
        .into_iter()
        .filter_map(|(tab, pane, planned)| {
            let command = recipe_launch(&planned, syntax)?;
            Some((tab, pane, planned.cwd, command))
        })
        .collect()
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

/// `get_view`'s `hash` of a pane: hex, since a JS number can't hold 64 bits.
fn view_hash(cols: u16, rows: u16, body: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (cols, rows, body).hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

/// The split tree for `get_view`: `{id}` leaves, `{dir, ratio, a, b}` splits.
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
                "started_at": item.started_at,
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
        let tab = PlanTab {
            cwd: "/x".into(),
            command: Some("npm run dev".into()),
            env: vec![("A".into(), "it's".into())],
            panel: None,
        };
        let posix = ShellSyntax::Posix;
        assert_eq!(recipe_launch(&tab, posix).as_deref(), Some("export A='it'\\''s'; npm run dev"));
        assert_eq!(recipe_launch(&tab, ShellSyntax::PowerShell).as_deref(), Some("$env:A='it''s'; npm run dev"));
        assert_eq!(recipe_launch(&tab, ShellSyntax::Cmd).as_deref(), Some("set \"A=it's\" & npm run dev"));
        let plain = PlanTab { cwd: "/x".into(), command: None, env: Vec::new(), panel: None };
        assert_eq!(recipe_launch(&plain, posix), None);
        let env_only = PlanTab { cwd: "/x".into(), command: None, env: vec![("B".into(), "1".into())], panel: None };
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
