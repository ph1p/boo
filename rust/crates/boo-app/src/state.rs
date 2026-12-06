//! The application model: windows of workspaces, the settings, profiles and
//! rules, and the session file they are restored from and saved to.

use crate::events::{serialize_remote_session, Events};
use crate::frontend::Frontend;
use crate::paths::BooPaths;
use crate::status::StatusRegistry;
use crate::themes::{self, Theme};
use boo_core::closed::{self, ClosedItems};
use boo_core::content::ContentType;
use boo_core::pane::Pane;
use boo_core::profile::{Profile, ProfileFile};
use boo_core::remote::RemoteSessionType;
use boo_core::rule_engine::FileStamp;
use boo_core::rules::RuleSet;
use boo_core::session::{self, SessionSnapshot, SessionWindow, SideWindows};
use boo_core::session_convert::{
    build_window, resolved_active_index, workspaces_from_window, RestoreOptions, TabExtras,
};
use boo_core::settings::{AppSettings, MemoryStore, SettingsStore};
use boo_core::workspace::{SidebarWorkspaceState, Workspace};
use boo_core::Id;
use boo_ipc::Message;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// One window: its workspaces (sidebar order) and which one shows.
#[derive(Clone, Debug, Default)]
pub struct Window {
    /// Stable for the life of the process (not saved): what a UI binds its
    /// OS window to, as indices shift when windows close or merge.
    pub id: Id,
    pub workspaces: Vec<Workspace>,
    pub active_workspace: Option<usize>,
    pub sidebar_visible: bool,
    /// The non-fullscreen frame as the session stores it, `[x, y, width,
    /// height]` (on macOS Cocoa screen points, origin bottom-left).
    pub frame: Option<[f64; 4]>,
    pub full_screen: bool,
}

impl Window {
    pub fn new(workspaces: Vec<Workspace>, active_workspace: Option<usize>) -> Self {
        let active_workspace = active_workspace.filter(|index| *index < workspaces.len());
        Self { id: Id::new(), workspaces, active_workspace, sidebar_visible: true, frame: None, full_screen: false }
    }

    pub fn active(&self) -> Option<&Workspace> {
        self.active_workspace.and_then(|index| self.workspaces.get(index))
    }

    pub fn active_mut(&mut self) -> Option<&mut Workspace> {
        self.active_workspace.and_then(|index| self.workspaces.get_mut(index))
    }

    /// Index of the workspace holding pane `id`.
    pub fn workspace_containing_pane(&self, id: Id) -> Option<usize> {
        self.workspaces.iter().position(|workspace| workspace.pane(id).is_some())
    }
}

/// Where a tab lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabLocation {
    pub window: usize,
    pub workspace: usize,
    pub pane: Id,
    pub tab_index: usize,
}

/// How [`AppState::load`] treats the files under `~/.boo/`.
#[derive(Clone, Debug, Default)]
pub struct LoadOptions {
    /// Write session and settings changes back. Off: nothing is written.
    pub save: bool,
    /// Session file other than `~/.boo/session.json`.
    pub session_file: Option<PathBuf>,
}

/// The whole application model.
pub struct AppState {
    pub paths: BooPaths,
    pub windows: Vec<Window>,
    pub active_window: usize,
    pub settings: AppSettings<MemoryStore>,
    pub profiles: Vec<Profile>,
    pub rules: RuleSet,
    /// Problems found reading profiles and rules.
    pub problems: Vec<String>,
    pub status: StatusRegistry,
    /// The quick terminal and the detached panes: read from the session on
    /// load, kept current by the frontend that draws them, written on save.
    pub side_windows: SideWindows,
    /// The sidebar panels a frontend offers as (id, name, icon symbol), for
    /// `open_panel` to resolve a name; empty without one (any id goes).
    pub panels: Vec<boo_core::content::PanelInfo>,
    /// Recently closed tabs, panes and workspaces: read from the session on
    /// load, without the expired ones, and written on save.
    pub closed: ClosedItems,
    session_file: PathBuf,
    writable: bool,
    /// The command each tab runs now, and since when (shell integration reports).
    commands: HashMap<Id, (String, Instant)>,
    /// The last shell-integration command starts and ends, for frontends
    /// that follow them (the egui plugins); see [`AppState::command_log_since`].
    command_log: std::collections::VecDeque<CommandRecord>,
    command_seq: u64,
    /// The log sequence of the command each tab started last (see [`AppState::command_block`]).
    command_blocks: HashMap<Id, u64>,
    /// profiles.json and rules.json as last read.
    profile_stamps: (FileStamp, FileStamp),
    /// The agent session each tab runs (`{"kind", "sessionID"}`), kept current
    /// by the agent runtime and saved with the session.
    agent_sessions: HashMap<Id, Value>,
    /// Agents the loaded session had running, until the agent runtime has
    /// resumed them: see [`AppState::take_pending_resumes`].
    pending_resumes: Vec<(Value, Id)>,
    /// (daemon terminal id, new tab id) the loaded session ran in, until
    /// [`AppState::adopt_terminals`] has matched them with live terminals.
    restored_terminals: Vec<(String, Id)>,
}

impl AppState {
    /// An empty model with in-memory settings that never touches disk.
    pub fn new(paths: BooPaths) -> Self {
        let home = paths.home().to_string_lossy().into_owned();
        let session_file = paths.session_file();
        Self {
            paths,
            windows: Vec::new(),
            active_window: 0,
            settings: AppSettings::new(MemoryStore::new(), None, home),
            profiles: Vec::new(),
            rules: RuleSet::default(),
            problems: Vec::new(),
            status: StatusRegistry::new(),
            side_windows: SideWindows::default(),
            panels: Vec::new(),
            session_file,
            writable: false,
            commands: HashMap::new(),
            command_log: std::collections::VecDeque::new(),
            command_seq: 0,
            command_blocks: HashMap::new(),
            profile_stamps: (FileStamp::default(), FileStamp::default()),
            agent_sessions: HashMap::new(),
            pending_resumes: Vec::new(),
            restored_terminals: Vec::new(),
            closed: ClosedItems::default(),
        }
    }

    /// Reads settings, profiles, rules and the session. Without
    /// `options.save` nothing under `~/.boo/` is ever written.
    pub fn load(paths: BooPaths, options: &LoadOptions) -> Self {
        let mut state = Self::new(paths);
        state.session_file = options.session_file.clone().unwrap_or_else(|| state.paths.session_file());
        state.writable = options.save;
        state.settings = open_settings(&state.paths, options.save);
        state.load_profiles_and_rules();
        match session::load(&state.session_file) {
            Ok(snapshot) => state.restore(&snapshot, &|path| Path::new(path).exists()),
            Err(_) => state.ensure_window(),
        }
        state
    }

    /// Whether changes are saved to disk.
    pub fn is_writable(&self) -> bool {
        self.writable
    }

    pub fn session_file(&self) -> &Path {
        &self.session_file
    }

    fn load_profiles_and_rules(&mut self) {
        self.problems.clear();
        self.profile_stamps = (FileStamp::of(&self.paths.profiles_file()), FileStamp::of(&self.paths.rules_file()));
        match fs::read_to_string(self.paths.profiles_file()) {
            Ok(text) => match ProfileFile::load(&text) {
                Ok((profiles, problems)) => {
                    self.profiles = profiles;
                    self.problems.extend(problems);
                }
                // A broken file keeps the profiles last read.
                Err(error) => self.problems.push(format!("profiles.json: {error}")),
            },
            Err(_) => self.profiles.clear(),
        }
        match fs::read_to_string(self.paths.rules_file()) {
            Ok(text) => match RuleSet::parse(&text) {
                Ok((rules, problems)) => {
                    self.rules = rules;
                    self.problems.extend(problems);
                }
                Err(error) => self.problems.push(format!("rules.json: {error}")),
            },
            Err(_) => self.rules = RuleSet::default(),
        }
    }

    /// Re-reads profiles.json and rules.json when either changed on disk
    /// (Swift's file watchers); true when they were read again.
    pub fn reload_profiles_and_rules(&mut self) -> bool {
        let (mut profiles, mut rules) = self.profile_stamps;
        let changed = profiles.refresh(&self.paths.profiles_file()) | rules.refresh(&self.paths.rules_file());
        if changed {
            self.load_profiles_and_rules();
        }
        changed
    }

    /// The command block a tab is in: changes each time a command starts there.
    pub fn command_block(&self, tab: Id) -> u64 {
        self.command_blocks.get(&tab).copied().unwrap_or(0)
    }

    /// Replaces the windows with the snapshot's; workspaces whose folder is
    /// gone are skipped. With nothing left, one window opens on the default folder.
    pub fn restore(&mut self, snapshot: &SessionSnapshot, exists: &dyn Fn(&str) -> bool) {
        let options = RestoreOptions { exists, default_sidebar: SidebarWorkspaceState::default() };
        let key = snapshot.resolved_key_window_index();
        self.windows.clear();
        self.active_window = 0;
        self.side_windows = snapshot.side_windows();
        let lifetime = self.settings.closed_items_lifetime();
        self.closed = snapshot
            .recently_closed
            .as_ref()
            .map(|value| ClosedItems::from_value(value, closed::now(), lifetime))
            .unwrap_or_default();
        self.pending_resumes.clear();
        self.restored_terminals.clear();
        let groups = self.settings.workspace_groups();
        for (index, saved) in snapshot.all_windows().iter().enumerate() {
            let restored = workspaces_from_window(saved, &options);
            if restored.workspaces.is_empty() {
                continue;
            }
            self.pending_resumes.extend(restored.agents);
            self.restored_terminals.extend(restored.terminals);
            for (host, terminal, tab) in restored.remotes {
                // They reattach through a tunnel, so their agents are not resumed again.
                self.pending_resumes.retain(|(_, resumed)| *resumed != tab);
                crate::pty::set_remote_spec(tab, crate::pty::RemoteSpec { host, cwd: None });
                crate::pty::set_terminal_id(tab, terminal);
            }
            let ids: Vec<Id> = restored.workspaces.iter().map(|workspace| workspace.id).collect();
            let active = resolved_active_index(saved, &ids);
            if index == key {
                self.active_window = self.windows.len();
            }
            let mut window = Window::new(restored.workspaces, Some(active));
            // Older sessions may split a group.
            crate::workspace_order::cluster(&mut window, &groups);
            window.frame = saved.frame_rect().map(|rect| [rect.x, rect.y, rect.width, rect.height]);
            window.full_screen = saved.is_full_screen.unwrap_or(false);
            self.windows.push(window);
        }
        self.ensure_window();
    }

    /// At least one window with one workspace.
    fn ensure_window(&mut self) {
        if self.windows.is_empty() {
            let workspace = Workspace::new(self.settings.default_folder(), SidebarWorkspaceState::default());
            self.windows.push(Window::new(vec![workspace], Some(0)));
            self.active_window = 0;
        }
        if self.active_window >= self.windows.len() {
            self.active_window = 0;
        }
    }

    /// Replaces the agent sessions saved with each tab (tab to `{"kind","sessionID"}`).
    pub fn set_agent_sessions(&mut self, sessions: HashMap<Id, Value>) {
        self.agent_sessions = sessions;
    }

    /// Matches the terminals the loaded session ran in with those `alive` in
    /// the daemon. Returns (tab, terminal id) for each match: those tabs
    /// reattach, so their agents keep running and are no longer pending a
    /// resume. Terminals that are gone stay unmatched and start fresh.
    pub fn adopt_terminals(&mut self, alive: &std::collections::HashSet<String>) -> Vec<(Id, String)> {
        let adopted: Vec<(Id, String)> = std::mem::take(&mut self.restored_terminals)
            .into_iter()
            .filter(|(id, _)| alive.contains(id))
            .map(|(id, tab)| (tab, id))
            .collect();
        self.pending_resumes.retain(|(_, tab)| !adopted.iter().any(|(adopted_tab, _)| adopted_tab == tab));
        adopted
    }

    /// The agents the loaded session had running, each with its new tab id;
    /// empty after the first call.
    pub fn take_pending_resumes(&mut self) -> Vec<(Value, Id)> {
        std::mem::take(&mut self.pending_resumes)
    }

    /// The session snapshot of every window.
    pub fn snapshot(&mut self) -> SessionSnapshot {
        // Agents not yet resumed stay in the file, so a second quit keeps them.
        let mut agents = self.agent_sessions.clone();
        for (agent, tab) in &self.pending_resumes {
            agents.entry(*tab).or_insert_with(|| agent.clone());
        }
        let extras = TabExtras { agents, terminals: crate::pty::terminal_ids(), remotes: crate::pty::remote_hosts() };
        let windows: Vec<SessionWindow> = self
            .windows
            .iter_mut()
            .map(|window| {
                let mut saved = build_window(&mut window.workspaces, window.active_workspace, &extras);
                saved.frame = window.frame.map(|frame| frame.to_vec());
                saved.is_full_screen = window.full_screen.then_some(true);
                saved
            })
            .collect();
        let mut snapshot = SessionSnapshot::from_windows(windows, self.active_window);
        snapshot.set_side_windows(&self.side_windows);
        // Items that live until quit are not saved.
        let lifetime = self.settings.closed_items_lifetime();
        self.closed.expire(closed::now(), lifetime);
        if lifetime.is_some() && !self.closed.is_empty() {
            snapshot.recently_closed = Some(self.closed.to_value());
        }
        snapshot
    }

    /// Writes the session when writable. Ok(false) when read-only.
    pub fn save(&mut self) -> io::Result<bool> {
        if !self.writable {
            return Ok(false);
        }
        let snapshot = self.snapshot();
        if let Some(parent) = self.session_file.parent() {
            fs::create_dir_all(parent)?;
        }
        session::save(&snapshot, &self.session_file)?;
        Ok(true)
    }

    /// Removes the window `id` with its workspaces (their tabs close when
    /// the caller settles), as Swift tears a closed window down. The last
    /// window stays: closing it quits the app instead. True when removed.
    pub fn close_window(&mut self, id: Id) -> bool {
        let Some(index) = self.window_index(id) else { return false };
        if self.windows.len() <= 1 {
            return false;
        }
        self.windows.remove(index);
        if self.active_window > index || self.active_window >= self.windows.len() {
            self.active_window = self.active_window.saturating_sub(1);
        }
        true
    }

    // MARK: Lookup

    /// Index of the window `id`.
    pub fn window_index(&self, id: Id) -> Option<usize> {
        self.windows.iter().position(|window| window.id == id)
    }

    pub fn window(&self) -> Option<&Window> {
        self.windows.get(self.active_window)
    }

    pub fn window_mut(&mut self) -> Option<&mut Window> {
        self.windows.get_mut(self.active_window)
    }

    pub fn active_workspace(&self) -> Option<&Workspace> {
        self.window().and_then(Window::active)
    }

    pub fn active_workspace_mut(&mut self) -> Option<&mut Workspace> {
        self.window_mut().and_then(Window::active_mut)
    }

    /// The tab `id` in any window.
    pub fn locate_tab(&self, id: Id) -> Option<TabLocation> {
        for (window_index, window) in self.windows.iter().enumerate() {
            for (workspace_index, workspace) in window.workspaces.iter().enumerate() {
                for (pane_id, pane) in workspace.panes() {
                    if let Some(tab_index) = pane.index_of(id) {
                        return Some(TabLocation {
                            window: window_index,
                            workspace: workspace_index,
                            pane: *pane_id,
                            tab_index,
                        });
                    }
                }
            }
        }
        None
    }

    /// Ids of every tab in every window.
    pub fn tab_ids(&self) -> Vec<Id> {
        self.windows
            .iter()
            .flat_map(|window| &window.workspaces)
            .flat_map(|workspace| workspace.panes().values())
            .flat_map(|pane| pane.tabs().iter().map(|tab| tab.id))
            .collect()
    }

    /// Closes the tab `id`. Its pane closes with its last tab, and the
    /// workspace with its last pane; a window's only tab is replaced by a
    /// fresh one in the workspace folder. False when no window holds it.
    pub fn close_tab(&mut self, id: Id) -> bool {
        let Some(location) = self.locate_tab(id) else { return false };
        let window = &mut self.windows[location.window];
        let count = window.workspaces.len();
        let workspace = &mut window.workspaces[location.workspace];
        let tabs = workspace.pane(location.pane).map_or(0, |pane| pane.tabs().len());
        if tabs > 1 {
            if let Some(pane) = workspace.pane_mut(location.pane) {
                pane.remove_tab(location.tab_index);
            }
        } else if workspace.can_close_pane(location.pane) {
            workspace.close_pane(location.pane, true);
        } else if count > 1 {
            window.workspaces.remove(location.workspace);
            window.active_workspace = window.active_workspace.map(|active| {
                if active > location.workspace {
                    active - 1
                } else {
                    active.min(window.workspaces.len() - 1)
                }
            });
        } else {
            let folder = workspace.folder_path.clone();
            if let Some(pane) = workspace.pane_mut(location.pane) {
                pane.add_tab(&folder, None);
                pane.remove_tab(location.tab_index);
            }
        }
        true
    }

    /// (window, workspace) holding pane `id`.
    pub fn locate_pane(&self, id: Id) -> Option<(usize, usize)> {
        self.windows
            .iter()
            .enumerate()
            .find_map(|(index, window)| window.workspace_containing_pane(id).map(|workspace| (index, workspace)))
    }

    // MARK: Theme

    /// The selected theme (built-in, custom or Ghostty catalog) at the
    /// chrome contrast setting.
    pub fn theme(&self) -> Theme {
        themes::resolve(&self.settings)
    }

    /// Stores a theme and emits `settings_changed` (topic theme) then
    /// `theme_changed`, as Swift's settings observer does. Accepts a
    /// built-in, a saved custom theme or a Ghostty catalog theme. A pick
    /// turns auto theme off, so the next appearance change keeps it.
    pub fn set_theme(&mut self, name: &str, events: &Events) -> bool {
        let known = themes::exists(name)
            || themes::custom_themes(&self.settings.custom_themes()).iter().any(|theme| theme.name == name)
            || themes::catalog::Catalog::shared().theme(name).is_some();
        if !known {
            return false;
        }
        if self.settings.auto_theme() {
            self.settings.set_auto_theme(false);
        }
        self.settings.set_theme_name(name);
        self.announce_theme(events);
        true
    }

    /// Follows the system appearance when auto theme is on; announces the
    /// switch. Returns whether the theme changed.
    pub fn apply_system_appearance(&mut self, dark: bool, events: &Events) -> bool {
        if !self.settings.apply_system_appearance(dark) {
            return false;
        }
        self.announce_theme(events);
        true
    }

    /// Picks up theme keys edited in settings.json outside the app; announces
    /// a change. Returns whether any changed.
    pub fn reload_theme_settings(&mut self, events: &Events) -> bool {
        if !self.settings.reload_keys_from_file(themes::SETTINGS_KEYS) {
            return false;
        }
        self.announce_theme(events);
        true
    }

    fn announce_theme(&self, events: &Events) {
        events.settings_changed("theme");
        let theme = self.theme();
        events.theme_changed(&theme.name, theme.is_dark());
    }

    // MARK: Context

    /// `get_context`'s `context` object for the focused terminal.
    pub fn context(&self) -> Message {
        let workspace = self.active_workspace();
        let pane = workspace.and_then(|workspace| workspace.pane(workspace.active_pane_id()));
        let tab = pane.and_then(|pane| pane.active_tab());
        let terminal_id = tab.map(|tab| tab.id).or(pane.map(|pane| pane.id)).unwrap_or_default();
        let state = tab.map(|tab| &tab.state);
        let remote = state.and_then(|state| state.remote_session.as_ref());
        let metadata = state.map(|state| state.foreground_process_metadata.clone()).unwrap_or_default();
        let mut context = Message::new();
        context.insert("terminal_id".into(), json!(terminal_id.to_string()));
        context.insert("pane_id".into(), json!(terminal_id.to_string()));
        context.insert("cwd".into(), json!(state.map_or("", |state| state.working_directory.as_str())));
        context.insert("process_name".into(), json!(state.map_or("", |state| state.foreground_process.as_str())));
        context.insert("process_metadata".into(), json!(metadata));
        context.insert("pane_count".into(), json!(workspace.map_or(0, |workspace| workspace.panes().len())));
        context.insert("tab_count".into(), json!(pane.map_or(1, |pane| pane.tabs().len())));
        context.insert("is_remote".into(), json!(remote.is_some()));
        context.insert("environment".into(), json!(environment_label(remote)));
        if let Some(pid) = state.and_then(|state| state.foreground_process_pid) {
            context.insert("process_pid".into(), json!(pid));
        }
        if let Some(category) = state.and_then(|state| state.foreground_process_category.as_ref()) {
            context.insert("process_category".into(), json!(category));
        }
        if let Some(remote) = remote {
            context.insert("remote_session".into(), Value::Object(serialize_remote_session(remote)));
        }
        if let Some(cwd) = state.and_then(|state| state.remote_working_directory.as_ref()) {
            context.insert("remote_cwd".into(), json!(cwd));
        }
        context
    }

    // MARK: Reports from the terminal

    /// A terminal's working directory changed: update the tab, emit `cwd_changed`.
    pub fn report_cwd(&mut self, tab: Id, path: &str, events: &Events) -> bool {
        let Some((pane, (changed, is_remote))) = self.with_tab(tab, |pane, index| {
            let is_remote = pane.tabs()[index].state.remote_session.is_some();
            (pane.update_working_directory(index, path), is_remote)
        }) else {
            return false;
        };
        if changed {
            events.cwd_changed(path, is_remote, pane);
        }
        changed
    }

    /// A terminal's title changed: update the tab, emit `title_changed`.
    pub fn report_title(&mut self, tab: Id, title: &str, events: &Events) -> bool {
        let Some((pane, ())) = self.with_tab(tab, |pane, index| pane.update_title(index, title)) else {
            return false;
        };
        events.title_changed(title, pane);
        true
    }

    /// A terminal reset its title: back to its folder name, emit `title_changed`.
    /// Marks the tab busy and emits `cmd_started`. False when no tab has that id.
    pub fn report_command_started(&mut self, tab: Id, command: String, events: &Events) -> bool {
        let Some((pane, ())) = self.with_tab(tab, |pane, index| pane.set_command_running(true, index)) else {
            return false;
        };
        events.command_started(&command, pane);
        self.log_command(tab, command.clone(), None);
        self.commands.insert(tab, (command, Instant::now()));
        true
    }

    fn log_command(&mut self, tab: Id, command: String, end: Option<(Option<i32>, f64)>) {
        const KEEP: usize = 256;
        self.command_seq += 1;
        if end.is_none() {
            self.command_blocks.insert(tab, self.command_seq);
        }
        self.command_log.push_back(CommandRecord { seq: self.command_seq, tab, command, end });
        while self.command_log.len() > KEEP {
            self.command_log.pop_front();
        }
    }

    /// The command starts and ends logged after `seq`, oldest first.
    pub fn command_log_since(&self, seq: u64) -> Vec<CommandRecord> {
        self.command_log.iter().filter(|r| r.seq > seq).cloned().collect()
    }

    /// Marks the tab idle and emits `cmd_ended` with the command and how long it ran. A missing
    /// exit code counts as 0. False when no tab has that id or no command was running there.
    pub fn report_command_ended(&mut self, tab: Id, exit_code: Option<i32>, events: &Events) -> bool {
        let Some((command, started)) = self.commands.remove(&tab) else {
            return false;
        };
        let Some((pane, ())) = self.with_tab(tab, |pane, index| pane.set_command_running(false, index)) else {
            return false;
        };
        let seconds = started.elapsed().as_secs_f64();
        events.command_ended(&command, exit_code.unwrap_or(0), seconds, pane);
        self.log_command(tab, command, Some((exit_code, seconds)));
        true
    }

    pub fn reset_title(&mut self, tab: Id, events: &Events) -> bool {
        let Some((pane, Some(title))) = self.with_tab(tab, |pane, index| {
            let tab = pane.tab_mut(index)?;
            let title = boo_core::path::last_path_component(tab.working_directory()).to_string();
            if tab.title() == title {
                return None;
            }
            tab.set_title(title.clone());
            Some(title)
        }) else {
            return false;
        };
        events.title_changed(&title, pane);
        true
    }

    /// Reads every running terminal's foreground process from the frontend
    /// (the local process table, or a remote host's daemon) and reports the
    /// ones that changed. An agent gets the `ai` category for its tab icon.
    pub fn report_processes(&mut self, frontend: &dyn Frontend, events: &Events) -> bool {
        let tabs: Vec<Id> = self
            .windows
            .iter()
            .flat_map(|window| &window.workspaces)
            .flat_map(|workspace| workspace.panes().values())
            .flat_map(|pane| pane.tabs())
            .filter(|tab| tab.content_type() == ContentType::Terminal && frontend.has_terminal(tab.id))
            .map(|tab| tab.id)
            .collect();
        let mut changed = false;
        for tab in tabs {
            let process = frontend.foreground_process(tab).unwrap_or_default();
            let category = process.agent_kind().map(|_| "ai");
            changed |= self.report_process(tab, &process.name, process.pid, category, BTreeMap::new(), events);
        }
        changed
    }

    /// The foreground process changed: update the tab, emit `process_changed`.
    pub fn report_process(
        &mut self,
        tab: Id,
        name: &str,
        pid: Option<i32>,
        category: Option<&str>,
        metadata: BTreeMap<String, String>,
        events: &Events,
    ) -> bool {
        let Some((pane, changed)) = self.with_tab(tab, |pane, index| {
            pane.update_foreground_process(index, name, pid, category.map(str::to_string), metadata.clone())
        }) else {
            return false;
        };
        if changed {
            events.process_changed(name, category, pane, pid, &metadata);
        }
        changed
    }

    /// The remote session started or ended: update the tab, emit `remote_session_changed`.
    pub fn report_remote_session(&mut self, tab: Id, session: Option<RemoteSessionType>, events: &Events) -> bool {
        let Some((pane, changed)) =
            self.with_tab(tab, |pane, index| pane.update_remote_session(index, session.clone()))
        else {
            return false;
        };
        if changed {
            events.remote_session_changed(session.as_ref(), pane);
        }
        changed
    }

    /// Runs `change` on the pane holding `tab`; returns the pane id and the result.
    pub fn with_tab<T>(&mut self, tab: Id, change: impl FnOnce(&mut Pane, usize) -> T) -> Option<(Id, T)> {
        let location = self.locate_tab(tab)?;
        let pane = self.windows[location.window].workspaces[location.workspace].pane_mut(location.pane)?;
        Some((location.pane, change(pane, location.tab_index)))
    }
}

/// Swift's `TerminalContext.environmentLabel`.
pub fn environment_label(session: Option<&RemoteSessionType>) -> String {
    match session {
        None => "local".into(),
        Some(session) => {
            let kind = match session {
                RemoteSessionType::Ssh { .. } => "ssh",
                RemoteSessionType::Mosh { .. } => "mosh",
                RemoteSessionType::Container { tool, .. } => tool.label(),
            };
            format!("{kind}: {}", session.display_name())
        }
    }
}

/// Whether a tab shows a terminal.
pub fn is_terminal(kind: ContentType) -> bool {
    kind == ContentType::Terminal
}

/// Settings from `~/.boo/settings.json`. Writable: every change is mirrored
/// back. Read-only: the file is copied into memory and never written.
fn open_settings(paths: &BooPaths, writable: bool) -> AppSettings<MemoryStore> {
    let home = paths.home().to_string_lossy().into_owned();
    if writable {
        return AppSettings::open(MemoryStore::new(), Some(paths.settings_file()), home);
    }
    let mut store = MemoryStore::new();
    if let Ok(bytes) = fs::read(paths.settings_file()) {
        if let Ok(Value::Object(dict)) = serde_json::from_slice::<Value>(&bytes) {
            for (key, value) in dict {
                if !value.is_null() {
                    store.set(&key, value);
                }
            }
        }
    }
    AppSettings::open(store, None, home)
}

/// One shell-integration command start (`end: None`) or end.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandRecord {
    /// Increases by one per record.
    pub seq: u64,
    pub tab: Id,
    pub command: String,
    /// The exit code and the run time in seconds, for an end.
    pub end: Option<(Option<i32>, f64)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_core::session::{QuickTerminalSession, SessionDetachedPane};
    use boo_core::workspace::WorkspaceGroup;

    /// A tab whose daemon terminal still runs reattaches and is not resumed again; the other resumes.
    #[test]
    fn adopted_terminals_skip_the_agent_resume() {
        let folder = std::env::temp_dir().to_string_lossy().into_owned();
        let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
        let mut workspace = Workspace::new(&folder, SidebarWorkspaceState::default());
        let pane = workspace.pane_mut(workspace.active_pane_id()).unwrap();
        pane.add_tab(&folder, None);
        let (kept, lost) = (pane.tabs()[0].id, pane.tabs()[1].id);
        state.windows = vec![Window::new(vec![workspace], Some(0))];
        let agent = |id: &str| json!({ "kind": "claude", "sessionID": id });
        state.set_agent_sessions(HashMap::from([(kept, agent("a")), (lost, agent("b"))]));
        crate::pty::set_terminal_id(kept, "term-kept".into());
        crate::pty::set_terminal_id(lost, "term-lost".into());
        let saved = state.snapshot();
        crate::pty::forget_terminal(kept);
        crate::pty::forget_terminal(lost);

        let mut restored = AppState::new(BooPaths::new(std::env::temp_dir()));
        restored.restore(&saved, &|_| true);
        let alive = std::collections::HashSet::from(["term-kept".to_string()]);
        let adopted = restored.adopt_terminals(&alive);
        assert_eq!(adopted.len(), 1);
        assert_eq!(adopted[0].1, "term-kept");
        let resumes = restored.take_pending_resumes();
        assert_eq!(resumes.len(), 1);
        assert_eq!(resumes[0].0["sessionID"], "b");
        assert_ne!(resumes[0].1, adopted[0].0);
        assert!(restored.adopt_terminals(&alive).is_empty(), "matches are taken once");
    }

    /// An older session that splits a group loads in the one top-level
    /// order: each group together, a pinned workspace where it was.
    #[test]
    fn restore_migrates_a_split_group_into_one_run() {
        let base = std::env::temp_dir().to_string_lossy().into_owned();
        let named = |name: &str, pinned: bool| {
            let mut ws = Workspace::new(format!("{base}/{name}"), SidebarWorkspaceState::default());
            ws.is_pinned = pinned;
            ws
        };
        let list = vec![named("a1", false), named("x", false), named("a2", false), named("p", true)];
        let group = WorkspaceGroup::new("A", vec![list[0].id.to_string(), list[2].id.to_string()]);
        let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
        state.settings.set_workspace_groups(&[group]);
        state.windows = vec![Window::new(list, Some(1))];
        let saved = state.snapshot();

        state.restore(&saved, &|_| true);
        let names: Vec<&str> =
            state.windows[0].workspaces.iter().map(|ws| ws.folder_path.rsplit('/').next().unwrap()).collect();
        assert_eq!(names, ["a1", "a2", "x", "p"]);
        assert_eq!(state.windows[0].active_workspace, Some(2), "the shown workspace stays shown");
    }

    #[test]
    fn side_windows_go_from_load_to_save() {
        let side = SideWindows {
            quick_terminal: Some(QuickTerminalSession { tabs: vec!["/tmp".into()], ..Default::default() }),
            detached_panes: vec![SessionDetachedPane {
                pane_id: Id::new(),
                workspace_id: Id::new(),
                frame: None,
                extra: Default::default(),
            }],
        };
        let mut saved = SessionSnapshot::new(0, Vec::new());
        saved.set_side_windows(&side);
        let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
        state.restore(&saved, &|_| true);
        assert_eq!(state.side_windows, side);
        assert_eq!(state.snapshot().side_windows(), side);

        state.side_windows = SideWindows::default();
        let snapshot = state.snapshot();
        assert_eq!((snapshot.quick_terminal, snapshot.detached_panes), (None, None));
    }

    #[test]
    fn recently_closed_items_go_from_load_to_save_unless_expired() {
        use boo_core::closed::ClosedItem;
        let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
        // The setting is pinned on this state's own in-memory settings.
        state.settings.set_keep_closed_minutes(10);
        let ws = Workspace::new("/w", SidebarWorkspaceState::default());
        let tab = ws.pane(ws.active_pane_id()).unwrap().tabs()[0].id;
        let item = ClosedItem::closing_tab(&ws, tab).unwrap();
        let now = closed::now();
        state.closed.push_at(item.clone(), now - 3_600);
        state.closed.push_at(item, now);

        let saved = state.snapshot();
        assert_eq!(
            saved.recently_closed.as_ref().and_then(Value::as_array).map(Vec::len),
            Some(1),
            "the old one expired"
        );
        let mut loaded = AppState::new(BooPaths::new(std::env::temp_dir()));
        loaded.settings.set_keep_closed_minutes(10);
        loaded.restore(&saved, &|_| true);
        assert_eq!(loaded.closed.len(), 1);

        loaded.settings.set_keep_closed_minutes(0);
        assert_eq!(loaded.snapshot().recently_closed, None, "until quit is not saved");
        loaded.restore(&saved, &|_| true);
        assert!(loaded.closed.is_empty(), "nor loaded");
    }

    #[test]
    fn every_window_keeps_its_frame_and_the_key_window() {
        let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
        let folder = std::env::temp_dir().to_string_lossy().into_owned();
        let workspace = || Workspace::new(&folder, SidebarWorkspaceState::default());
        let mut first = Window::new(vec![workspace()], Some(0));
        first.frame = Some([10.0, 20.0, 800.0, 600.0]);
        let mut second = Window::new(vec![workspace(), workspace()], Some(1));
        second.frame = Some([400.0, 300.0, 1000.0, 700.0]);
        second.full_screen = true;
        state.windows = vec![first, second];
        state.active_window = 1;

        let saved = state.snapshot();
        let mut restored = AppState::new(BooPaths::new(std::env::temp_dir()));
        restored.restore(&saved, &|_| true);
        assert_eq!(restored.windows.len(), 2);
        assert_eq!(restored.active_window, 1);
        assert_eq!(restored.windows[0].frame, Some([10.0, 20.0, 800.0, 600.0]));
        assert_eq!(restored.windows[1].frame, Some([400.0, 300.0, 1000.0, 700.0]));
        assert!(restored.windows[1].full_screen && !restored.windows[0].full_screen);
        assert_eq!((restored.windows[1].workspaces.len(), restored.windows[1].active_workspace), (2, Some(1)));
        assert_ne!(restored.windows[0].id, restored.windows[1].id);
    }

    #[test]
    fn closing_a_window_keeps_the_key_window_and_never_the_last() {
        let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
        let folder = std::env::temp_dir().to_string_lossy().into_owned();
        let window = || Window::new(vec![Workspace::new(&folder, SidebarWorkspaceState::default())], Some(0));
        state.windows = vec![window(), window(), window()];
        let ids: Vec<Id> = state.windows.iter().map(|window| window.id).collect();
        state.active_window = 2;
        assert!(state.close_window(ids[0]));
        assert_eq!((state.windows.len(), state.active_window), (2, 1));
        assert_eq!(state.window().map(|window| window.id), Some(ids[2]));
        assert!(state.close_window(ids[2]));
        assert_eq!((state.windows.len(), state.active_window), (1, 0));
        assert!(!state.close_window(ids[1]), "the last window quits instead");
        assert!(!state.close_window(Id::new()));
        assert_eq!(state.windows.len(), 1);
    }
}
