//! The application model: windows of workspaces, the settings, profiles and
//! rules, and the session file they are restored from and saved to.

use crate::events::Events;
use crate::paths::BooPaths;
use crate::status::StatusRegistry;
use crate::themes::{self, Theme};
use boo_core::agents::Boards;
use boo_core::closed::{self, ClosedItems};
use boo_core::content::ContentType;
use boo_core::path::beside;
use boo_core::profile::{Profile, ProfileFile};
use boo_core::recent::RecentWorkspaces;
use boo_core::remote::RemoteSessionType;
use boo_core::rule_engine::FileStamp;
use boo_core::rules::RuleSet;
use boo_core::session::{self, SessionCrewLink, SessionSnapshot, SessionWindow, SideWindows};
use boo_core::session_convert::{
    build_window, resolved_active_index, workspaces_from_window, RestoreOptions, TabExtras,
};
use boo_core::settings::{AppSettings, MemoryStore, SettingsStore};
use boo_core::workspace::{SidebarWorkspaceState, Workspace};
use boo_core::Id;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod reports;
mod workspace_settings;

/// A replacement shell that ends this soon after its tab opened is held back
/// for [`RESTART_HOLD`], so a shell that cannot start does not respawn nonstop.
const RESTART_WINDOW: Duration = Duration::from_secs(2);
const RESTART_HOLD: Duration = Duration::from_secs(5);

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

    /// Takes out workspace `index`, not the only one. When it was shown, a
    /// neighbour is.
    fn remove_workspace(&mut self, index: usize) -> Workspace {
        let removed = self.workspaces.remove(index);
        let last = self.workspaces.len().saturating_sub(1);
        self.active_workspace =
            self.active_workspace.map(|active| if active > index { active - 1 } else { active.min(last) });
        removed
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
    /// Open Recent: the workspaces closed last, kept beside the session in
    /// `recent-workspaces.json` and never expired.
    pub recent: RecentWorkspaces,
    session_file: PathBuf,
    writable: bool,
    /// Hash of the session bytes last read or written, so an autosave skips
    /// a session that has not changed.
    saved_hash: Option<u64>,
    /// The workspaces in the session file as last read or written, with a
    /// label for the log: one missing from the next save is a removal.
    saved_workspaces: HashMap<Id, String>,
    /// This run already kept the session from before its first removal.
    backed_up: bool,
    /// When a tab that replaced an exited shell may start its terminal.
    replacements: HashMap<Id, Instant>,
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
    /// Each helper agent's parent tab and name, kept current by the agent
    /// runtime and saved with the session.
    crew_links: HashMap<Id, SessionCrewLink>,
    /// (helper tab, parent tab, name) the loaded session had, until the agent
    /// runtime has linked them: see [`AppState::take_pending_links`].
    pending_links: Vec<(Id, Id, String)>,
    /// The crew boards as the agent runtime last saw them, saved with the session.
    boards: Option<Value>,
    /// The boards the loaded session had, already on the new tab ids, until
    /// the agent runtime takes them: see [`AppState::take_pending_boards`].
    pending_boards: Option<Value>,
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
            saved_hash: None,
            saved_workspaces: HashMap::new(),
            backed_up: false,
            replacements: HashMap::new(),
            commands: HashMap::new(),
            command_log: std::collections::VecDeque::new(),
            command_seq: 0,
            command_blocks: HashMap::new(),
            profile_stamps: (FileStamp::default(), FileStamp::default()),
            agent_sessions: HashMap::new(),
            pending_resumes: Vec::new(),
            restored_terminals: Vec::new(),
            crew_links: HashMap::new(),
            pending_links: Vec::new(),
            boards: None,
            pending_boards: None,
            closed: ClosedItems::default(),
            recent: RecentWorkspaces::default(),
        }
    }

    /// Reads settings, profiles, rules and the session. Without
    /// `options.save` nothing under `~/.boo/` is ever written.
    pub fn load(paths: BooPaths, options: &LoadOptions) -> Self {
        let mut state = Self::new(paths);
        state.session_file = options.session_file.clone().unwrap_or_else(|| state.paths.session_file());
        state.writable = options.save;
        state.settings = open_settings(&state.paths, options.save);
        crate::program_resume::set_mode(state.settings.program_resume());
        state.load_profiles_and_rules();
        match session::load(&state.session_file) {
            Ok(snapshot) => {
                state.restore(&snapshot, &|path| Path::new(path).exists());
                state.note_skipped(&snapshot);
            }
            Err(error) => {
                state.set_unreadable_aside(&error);
                state.ensure_window();
            }
        }
        if let Some(value) = fs::read(state.recent_file()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()) {
            state.recent = RecentWorkspaces::from_value(&value);
        }
        state
    }

    /// Logs the saved workspaces that were not restored (their folder is
    /// gone) and counts them as saved, so the next save keeps a backup.
    fn note_skipped(&mut self, snapshot: &SessionSnapshot) {
        let restored = self.workspace_labels();
        for window in snapshot.all_windows() {
            for saved in &window.workspaces {
                let label = workspace_label(saved.custom_name.as_deref(), &saved.folder_path, saved.id);
                if !restored.contains_key(&saved.id) {
                    self.log(&format!("not restored, folder missing: {label}"));
                }
                self.saved_workspaces.insert(saved.id, label);
            }
        }
    }

    /// Renames a session file that exists but cannot be read to
    /// `session.json.unreadable`: the next save would overwrite it.
    fn set_unreadable_aside(&mut self, error: &session::LoadError) {
        if matches!(error, session::LoadError::Io(error) if error.kind() == io::ErrorKind::NotFound) {
            return;
        }
        eprintln!("boo: {error}");
        self.log(&error.to_string());
        if !self.writable {
            return;
        }
        if let Err(error) = fs::rename(&self.session_file, beside(&self.session_file, ".unreadable")) {
            eprintln!("boo: could not set the unreadable session aside: {error}");
        }
    }

    /// Writes to `boo.log` even while debug logging is off; nothing when read-only.
    fn log(&self, message: &str) {
        if self.writable {
            boo_core::log::write_always("session", message);
        }
    }

    /// The workspaces a save keeps, each with its log label.
    fn workspace_labels(&self) -> HashMap<Id, String> {
        self.windows
            .iter()
            .flat_map(|window| &window.workspaces)
            .filter(|ws| ws.tmux_window_id.is_none())
            .map(|ws| (ws.id, workspace_label(ws.custom_name.as_deref(), &ws.folder_path, ws.id)))
            .collect()
    }

    /// The log labels of the workspaces gone since the last save.
    fn removed_since_save(&self, current: &HashMap<Id, String>) -> Vec<String> {
        let gone = self.saved_workspaces.iter().filter(|(id, _)| !current.contains_key(id));
        gone.map(|(_, label)| label.clone()).collect()
    }

    /// Keeps the session file as `session.json.bak`, once in a run.
    fn back_up(&mut self) {
        if self.backed_up {
            return;
        }
        match fs::copy(&self.session_file, beside(&self.session_file, ".bak")) {
            Ok(_) => self.backed_up = true,
            Err(error) => eprintln!("boo: could not back up the session: {error}"),
        }
    }

    /// Whether changes are saved to disk.
    pub fn is_writable(&self) -> bool {
        self.writable
    }

    pub fn session_file(&self) -> &Path {
        &self.session_file
    }

    /// Where Open Recent is kept: `recent-workspaces.json` beside the session.
    pub fn recent_file(&self) -> PathBuf {
        self.session_file.with_file_name("recent-workspaces.json")
    }

    fn load_profiles_and_rules(&mut self) {
        self.problems.clear();
        self.profile_stamps = (FileStamp::of(&self.paths.profiles_file()), FileStamp::of(&self.paths.rules_file()));
        match fs::read_to_string(self.paths.profiles_file()) {
            Ok(text) => match ProfileFile::load(&text) {
                Ok((profiles, problems)) => {
                    self.profiles = boo_core::profile::with_builtins(profiles);
                    self.problems.extend(problems);
                }
                // A broken file keeps the profiles last read.
                Err(error) => self.problems.push(format!("profiles.json: {error}")),
            },
            Err(_) => self.profiles = boo_core::profile::with_builtins(Vec::new()),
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

    /// Re-reads profiles.json and rules.json when either changed on disk;
    /// true when they were read again.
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
        self.pending_links.clear();
        // Saved tab id to new tab id, across windows: a link may cross them.
        let mut new_ids: HashMap<Id, Id> = HashMap::new();
        let mut crews: Vec<(Id, String, Id)> = Vec::new();
        let groups = self.settings.workspace_groups();
        for (index, saved) in snapshot.all_windows().iter().enumerate() {
            let restored = workspaces_from_window(saved, &options);
            if restored.workspaces.is_empty() {
                continue;
            }
            self.pending_resumes.extend(restored.agents);
            self.restored_terminals.extend(restored.terminals);
            new_ids.extend(restored.scrollback.iter().copied());
            crews.extend(restored.crews);
            for (resume, tab) in restored.resumes {
                crate::pty::set_program_resume(tab, Some(resume));
            }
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
        self.pending_links =
            crews.into_iter().filter_map(|(parent, name, tab)| Some((tab, *new_ids.get(&parent)?, name))).collect();
        self.boards = None;
        self.pending_boards = snapshot.boards.as_ref().and_then(|saved| {
            let mut boards = Boards::default();
            boards.restore(saved, &|tab| new_ids.get(&tab).copied());
            boards.to_session()
        });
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

    /// Replaces the crew links saved with each helper tab (tab to its parent and name).
    pub fn set_crew_links(&mut self, links: HashMap<Id, SessionCrewLink>) {
        self.crew_links = links;
    }

    /// The boards of the loaded session, on the new tab ids, once.
    pub fn take_pending_boards(&mut self) -> Option<Value> {
        self.pending_boards.take()
    }

    /// Replaces the crew boards saved with the session.
    pub fn set_boards(&mut self, boards: Option<Value>) {
        self.boards = boards;
    }

    /// The (helper tab, parent tab, name) links of the loaded session, once.
    pub fn take_pending_links(&mut self) -> Vec<(Id, Id, String)> {
        std::mem::take(&mut self.pending_links)
    }

    /// The session snapshot of every window.
    pub fn snapshot(&mut self) -> SessionSnapshot {
        // Agents not yet resumed stay in the file, so a second quit keeps them.
        let mut agents = self.agent_sessions.clone();
        for (agent, tab) in &self.pending_resumes {
            agents.entry(*tab).or_insert_with(|| agent.clone());
        }
        let mut crews = self.crew_links.clone();
        for (tab, parent, name) in &self.pending_links {
            crews.entry(*tab).or_insert_with(|| SessionCrewLink { parent: *parent, name: name.clone() });
        }
        let extras = TabExtras {
            crews,
            agents,
            terminals: crate::pty::terminal_ids(),
            remotes: crate::pty::remote_hosts(),
            resumes: crate::pty::program_resumes(),
        };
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
        // Boards the runtime has not taken yet stay in the file, so a second quit keeps them.
        snapshot.boards = self.boards.clone().or_else(|| self.pending_boards.clone());
        snapshot
    }

    /// Writes the session when writable. Ok(false) when read-only.
    pub fn save(&mut self) -> io::Result<bool> {
        self.write_session(true)
    }

    /// Writes the session when writable and changed since it was last
    /// written. For autosave: the app may end without a clean quit (a crash,
    /// a kill, macOS ending it from the Dock or at logout).
    pub fn save_if_changed(&mut self) -> io::Result<bool> {
        self.write_session(false)
    }

    fn write_session(&mut self, always: bool) -> io::Result<bool> {
        if !self.writable {
            return Ok(false);
        }
        let data = serde_json::to_vec(&self.snapshot()).map_err(io::Error::other)?;
        let hash = hash_bytes(&data);
        let changed = self.saved_hash != Some(hash);
        if always || changed {
            let current = self.workspace_labels();
            let removed = self.removed_since_save(&current);
            if !removed.is_empty() {
                self.back_up();
            }
            session::save_bytes(&data, &self.session_file)?;
            for label in removed {
                self.log(&format!("workspace removed: {label}"));
            }
            self.saved_workspaces = current;
            self.saved_hash = Some(hash);
        }
        self.save_recent()?;
        Ok(always || changed)
    }

    /// Writes Open Recent when writable and changed since it was last written.
    fn save_recent(&mut self) -> io::Result<()> {
        if !self.writable || !self.recent.take_changed() {
            return Ok(());
        }
        let bytes = serde_json::to_vec_pretty(&self.recent.to_value()).map_err(io::Error::other)?;
        if let Some(parent) = self.session_file.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(self.recent_file(), bytes)
    }

    /// Writes Open Recent now, so a crash keeps it; a no-op when read-only.
    pub fn save_recent_now(&mut self) {
        if let Err(error) = self.save_recent() {
            eprintln!("boo: could not save Open Recent: {error}");
        }
    }

    /// Takes workspace `index` out of `window` and its group (see
    /// [`Window::remove_workspace`]).
    pub(crate) fn remove_workspace(&mut self, window: usize, index: usize) -> Workspace {
        let removed = self.windows[window].remove_workspace(index);
        self.settings.remove_workspaces_from_groups(&[removed.id.to_string()]);
        removed
    }

    /// Removes the window `id` with its workspaces, which leave their groups
    /// (their tabs close when the caller settles). The last window stays:
    /// closing it quits the app instead. True when removed.
    pub fn close_window(&mut self, id: Id) -> bool {
        let Some(index) = self.window_index(id) else { return false };
        if self.windows.len() <= 1 {
            return false;
        }
        let removed = self.windows.remove(index);
        let members: Vec<String> = removed.workspaces.iter().map(|ws| ws.id.to_string()).collect();
        self.settings.remove_workspaces_from_groups(&members);
        if self.active_window > index || self.active_window >= self.windows.len() {
            self.active_window = self.active_window.saturating_sub(1);
        }
        true
    }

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

    /// The working folder of the tab `id`, in any window.
    pub fn tab_folder(&self, id: Id) -> Option<String> {
        let location = self.locate_tab(id)?;
        let workspace = &self.windows[location.window].workspaces[location.workspace];
        Some(workspace.pane(location.pane)?.tabs().get(location.tab_index)?.working_directory().to_string())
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
    /// fresh one in the workspace folder. A workspace closed this way goes to
    /// Open Recent and leaves its group. False when no window holds it.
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
            let closed = self.remove_workspace(location.window, location.workspace);
            self.recent.record(&closed);
            self.save_recent_now();
        } else {
            self.replace_tab(location);
        }
        true
    }

    /// Closes the tab `id` whose shell ended by itself. As
    /// [`close_tab`](Self::close_tab), but a workspace never goes with its
    /// last shell (at logout every shell ends): it gets a fresh tab. A tmux
    /// window does go, as its panes are the server's.
    pub fn shell_exited(&mut self, id: Id) -> bool {
        let now = Instant::now();
        let ready = self.replacements.remove(&id);
        let Some(location) = self.locate_tab(id) else { return false };
        let workspace = &self.windows[location.window].workspaces[location.workspace];
        let tabs = workspace.pane(location.pane).map_or(0, |pane| pane.tabs().len());
        if tabs > 1 || workspace.can_close_pane(location.pane) || workspace.tmux_window_id.is_some() {
            return self.close_tab(id);
        }
        if let Some(fresh) = self.replace_tab(location) {
            let quick = ready.is_some_and(|ready| now < ready + RESTART_WINDOW);
            self.replacements.insert(fresh, if quick { now + RESTART_HOLD } else { now });
        }
        true
    }

    /// Puts a fresh terminal tab in the workspace folder in place of the tab
    /// at `location`; its id.
    fn replace_tab(&mut self, location: TabLocation) -> Option<Id> {
        let workspace = &mut self.windows[location.window].workspaces[location.workspace];
        let folder = workspace.folder_path.clone();
        let pane = workspace.pane_mut(location.pane)?;
        let fresh = pane.add_tab(&folder, None);
        let id = pane.tabs()[fresh].id;
        pane.remove_tab(location.tab_index);
        Some(id)
    }

    /// Whether the terminal of tab `id` has to wait: its shell keeps ending
    /// right after it starts.
    pub(crate) fn is_held_back(&self, id: Id) -> bool {
        self.replacements.get(&id).is_some_and(|ready| Instant::now() < *ready)
    }

    /// Whether the tab is on screen: its pane's active tab, in the workspace
    /// its window shows.
    pub fn is_tab_shown(&self, id: Id) -> bool {
        let Some(location) = self.locate_tab(id) else { return false };
        let Some(window) = self.windows.get(location.window) else { return false };
        window.active_workspace == Some(location.workspace)
            && window.workspaces[location.workspace].pane(location.pane).and_then(|pane| pane.active_tab_index())
                == Some(location.tab_index)
    }

    /// (window, workspace) holding pane `id`.
    pub fn locate_pane(&self, id: Id) -> Option<(usize, usize)> {
        self.windows
            .iter()
            .enumerate()
            .find_map(|(index, window)| window.workspace_containing_pane(id).map(|workspace| (index, workspace)))
    }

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
}

/// The `environment` label of `get_context`: `local`, or the remote kind and its name.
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

/// How the log names a workspace.
fn workspace_label(name: Option<&str>, folder: &str, id: Id) -> String {
    match name {
        Some(name) => format!("\"{name}\" in {folder} ({id})"),
        None => format!("{folder} ({id})"),
    }
}

/// Settings from `~/.boo/settings.json`. Writable: every change is mirrored
/// back. Read-only: the file is copied into memory and never written.
/// A hash of session bytes, to tell whether they changed since last written.
fn hash_bytes(data: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hasher);
    hasher.finish()
}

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
mod tests;
