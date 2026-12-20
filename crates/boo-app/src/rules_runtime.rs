//! Runs the rules: feeds the pure
//! [`RuleEngine`] each terminal tab's context and new output, switches tab
//! profiles, and performs the actions. What needs a window (notifications,
//! links, the `sendText` approval) comes out as [`RuleEffect`]s.

use crate::frontend::Frontend;
use crate::launch;
use crate::state::AppState;
use boo_core::content::ContentType;
use boo_core::git_head;
use boo_core::profile;
use boo_core::rule_engine::{
    expand, first_link, run_env, send_text_blocked, tab_context, Ambient, Approvals, FileStamp, Firing, RuleEngine,
    RuleEvent, WorkspaceInfo, RUN_LOG_LIMIT, RUN_TIMEOUT_SECS,
};
use boo_core::rules::TriggerAction;
use boo_core::Id;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How often the rules look at the tabs.
pub const TICK: Duration = Duration::from_millis(200);
/// How long a folder's git branch is reused before it is read again.
const BRANCH_TTL: f64 = 2.0;
/// Effects kept for a window that does not drain them.
const MAX_EFFECTS: usize = 64;
/// The file approved `sendText` rules are kept in, under the config folder.
pub const APPROVALS_FILE: &str = "rule-approvals.json";

/// What a rule asks of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleEffect {
    /// A desktop notification.
    Notify { tab: Id, title: String, body: String },
    /// Open a link (URL or path) the way a click on it would.
    OpenLink { tab: Id, link: String, cwd: Option<String> },
    /// A `sendText` rule wants to type into a terminal for the first time:
    /// ask, and call [`RulesRuntime::allow`] with the fingerprint on yes.
    Approve { rule_id: String, fingerprint: String },
    /// The rule fired too often and is paused.
    Suspended(String),
}

/// The rules' runtime state; lives beside the model in the app handler.
pub struct RulesRuntime {
    engine: RuleEngine,
    started: Instant,
    last_tick: Option<Instant>,
    approvals: Approvals,
    approvals_stamp: Option<FileStamp>,
    approvals_file: Option<PathBuf>,
    /// `sendText` waiting for its rule's approval, by fingerprint.
    waiting: HashMap<String, Vec<(Id, String)>>,
    effects: Vec<RuleEffect>,
    /// Folder: its branch and when it was read.
    branches: HashMap<String, (Option<String>, f64)>,
    kube: Option<(Option<String>, f64)>,
}

impl Default for RulesRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl RulesRuntime {
    pub fn new() -> Self {
        Self {
            engine: RuleEngine::new(),
            started: Instant::now(),
            last_tick: None,
            approvals: Approvals::default(),
            approvals_stamp: None,
            approvals_file: None,
            waiting: HashMap::new(),
            effects: Vec::new(),
            branches: HashMap::new(),
            kube: None,
        }
    }

    /// Runs [`RulesRuntime::tick_at`] at most every [`TICK`]; true when the
    /// model changed.
    pub fn tick(&mut self, state: &mut AppState, frontend: &mut dyn Frontend) -> bool {
        let now = Instant::now();
        if self.last_tick.is_some_and(|last| now.duration_since(last) < TICK) {
            return false;
        }
        self.last_tick = Some(now);
        let seconds = now.duration_since(self.started).as_secs_f64();
        self.tick_at(state, frontend, seconds)
    }

    /// One pass at `now` seconds: reloads changed rule files, reads each
    /// terminal tab's context and new output, and performs what fired.
    pub fn tick_at(&mut self, state: &mut AppState, frontend: &mut dyn Frontend, now: f64) -> bool {
        let mut changed = false;
        if state.reload_profiles_and_rules() {
            self.engine.rules_reloaded();
            changed = true;
        }
        self.load_approvals(state);
        let watching = state.rules.output_rules().next().is_some();
        frontend.watch_output(watching);
        let has_context_rules = state.rules.context_rules().next().is_some();

        let mut events = Vec::new();
        let mut live = HashSet::new();
        let ambient = self.ambient(state, now);
        let tabs = terminal_tabs(state, frontend);
        for found in &tabs {
            live.insert(found.tab);
            if !has_context_rules {
                continue;
            }
            let mut ambient = ambient.clone();
            if state.rules.uses_git_branch() && !found.remote {
                ambient.git_branch = self.branch(&found.cwd, now);
            }
            let Some(location) = state.locate_tab(found.tab) else { continue };
            let workspace = &state.windows[location.window].workspaces[location.workspace];
            let Some(tab) = workspace.pane(location.pane).and_then(|pane| pane.tabs().get(location.tab_index)) else {
                continue;
            };
            let info = WorkspaceInfo { name: &found.workspace_name, folder: &found.workspace_folder };
            let context = tab_context(&tab.state, Some(info), &ambient);
            if let Some(change) = self.engine.observe_context(found.tab, context, &state.rules, now, &mut events) {
                changed |= apply_profile(state, found.tab, &change.profile_matches);
            }
        }
        if watching {
            for (tab, bytes, dropped) in frontend.take_output() {
                let block = state.command_block(tab);
                self.engine.output(tab, &bytes, dropped, &state.rules, now, block, &mut events);
            }
            for found in &tabs {
                let block = state.command_block(found.tab);
                self.engine.idle(found.tab, &state.rules, now, block, &mut events);
            }
        }
        let gone: Vec<Id> = self.engine.tabs().filter(|tab| !live.contains(tab)).collect();
        for tab in gone {
            self.engine.forget_tab(tab);
        }
        for event in events {
            changed |= self.perform(event, state, frontend);
        }
        changed
    }

    /// What the window should show, oldest first.
    pub fn take_effects(&mut self) -> Vec<RuleEffect> {
        std::mem::take(&mut self.effects)
    }

    /// The user allowed the `sendText` rule with `fingerprint`: remembers it
    /// and types what it was waiting to type.
    pub fn allow(&mut self, fingerprint: &str, state: &AppState, frontend: &mut dyn Frontend) {
        self.load_approvals(state);
        if self.approvals.approve(fingerprint) {
            self.save_approvals(state);
        }
        for (tab, text) in self.waiting.remove(fingerprint).unwrap_or_default() {
            frontend.send_text(tab, &text, false);
        }
    }

    /// Forgets every approval; each `sendText` rule asks again.
    pub fn reset_approvals(&mut self, state: &AppState) {
        self.approvals.reset();
        self.waiting.clear();
        let _ = std::fs::remove_file(approvals_path(state));
        self.approvals_stamp = None;
    }

    pub fn is_approved(&self, fingerprint: &str) -> bool {
        self.approvals.is_approved(fingerprint)
    }

    /// Lets a rule the loop guard paused fire again.
    pub fn resume(&mut self, rule_id: &str) {
        self.engine.resume(rule_id);
    }

    fn load_approvals(&mut self, state: &AppState) {
        let path = approvals_path(state);
        if self.approvals_file.as_deref() != Some(path.as_path()) {
            self.approvals_file = Some(path.clone());
            self.approvals_stamp = None;
        }
        let stamp = FileStamp::of(&path);
        if self.approvals_stamp == Some(stamp) {
            return;
        }
        self.approvals_stamp = Some(stamp);
        self.approvals = std::fs::read_to_string(&path).map(|text| Approvals::parse(&text)).unwrap_or_default();
    }

    fn save_approvals(&mut self, state: &AppState) {
        let path = approvals_path(state);
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        if std::fs::write(&path, self.approvals.to_text()).is_ok() {
            self.approvals_stamp = Some(FileStamp::of(&path));
        }
    }

    fn ambient(&mut self, state: &AppState, now: f64) -> Ambient {
        let home = state.paths.home().to_string_lossy().into_owned();
        let kube_context = if state.rules.uses_kube_context() {
            match &self.kube {
                Some((context, at)) if now - at < BRANCH_TTL => context.clone(),
                _ => {
                    let context = launch::kube_context(&home);
                    self.kube = Some((context.clone(), now));
                    context
                }
            }
        } else {
            None
        };
        Ambient {
            kube_context,
            git_branch: None,
            minute_of_day: state.rules.uses_time().then(launch::local_minute),
            user: launch::local_user(),
        }
    }

    fn branch(&mut self, folder: &str, now: f64) -> Option<String> {
        if folder.is_empty() {
            return None;
        }
        if let Some((branch, at)) = self.branches.get(folder) {
            if now - at < BRANCH_TTL {
                return branch.clone();
            }
        }
        if self.branches.len() > 256 {
            self.branches.clear();
        }
        let branch = git_head::branch_at(Path::new(folder));
        self.branches.insert(folder.to_string(), (branch.clone(), now));
        branch
    }

    fn push(&mut self, effect: RuleEffect) {
        if self.effects.len() >= MAX_EFFECTS {
            self.effects.remove(0);
        }
        self.effects.push(effect);
    }

    fn perform(&mut self, event: RuleEvent, state: &mut AppState, frontend: &mut dyn Frontend) -> bool {
        let firing = match event {
            RuleEvent::Suspended(rule_id) => {
                eprintln!("boo: [Rules] {rule_id} suspended: fired too often");
                self.push(RuleEffect::Suspended(rule_id));
                return false;
            }
            RuleEvent::Fire(firing) => firing,
        };
        let mut changed = false;
        for action in &firing.actions {
            match action {
                TriggerAction::Notify { title, body } => {
                    let (title, body) = firing.notification(title.as_deref(), body.as_deref());
                    self.push(RuleEffect::Notify { tab: firing.tab, title, body });
                }
                TriggerAction::MarkTab => changed |= mark_tab(state, &firing),
                TriggerAction::Run(command) => run(command, &firing, tab_cwd(state, firing.tab)),
                TriggerAction::SendText(template) => {
                    self.send_text(expand(template, &firing.captures), &firing, state, frontend);
                }
                TriggerAction::OpenLink(template) => {
                    let text = expand(template, &firing.captures);
                    match first_link(&text) {
                        Some(link) => {
                            let cwd = tab_cwd(state, firing.tab);
                            self.push(RuleEffect::OpenLink { tab: firing.tab, link, cwd });
                        }
                        None => eprintln!("boo: [Rules] {}: no link in \"{text}\"", firing.rule_id),
                    }
                }
            }
        }
        changed
    }

    fn send_text(&mut self, text: String, firing: &Firing, state: &AppState, frontend: &mut dyn Frontend) {
        let process = state
            .locate_tab(firing.tab)
            .and_then(|at| {
                let pane = state.windows[at.window].workspaces[at.workspace].pane(at.pane)?;
                pane.tabs().get(at.tab_index).map(|tab| tab.state.foreground_process.clone())
            })
            .unwrap_or_default();
        if send_text_blocked(&process) {
            eprintln!("boo: [Rules] {}: not typing into {process}", firing.rule_id);
            return;
        }
        if frontend.echoes(firing.tab) == Some(false) {
            eprintln!("boo: [Rules] {}: not typing at a hidden-input prompt", firing.rule_id);
            return;
        }
        if self.approvals.is_approved(&firing.fingerprint) {
            frontend.send_text(firing.tab, &text, false);
            return;
        }
        let waiting = self.waiting.entry(firing.fingerprint.clone()).or_default();
        let first = waiting.is_empty();
        waiting.push((firing.tab, text));
        waiting.truncate(8);
        if first {
            self.push(RuleEffect::Approve { rule_id: firing.rule_id.clone(), fingerprint: firing.fingerprint.clone() });
        }
    }
}

/// `rule-approvals.json` in the config folder.
pub fn approvals_path(state: &AppState) -> PathBuf {
    state.paths.config_dir().join(APPROVALS_FILE)
}

struct TerminalTab {
    tab: Id,
    cwd: String,
    remote: bool,
    workspace_name: String,
    workspace_folder: String,
}

/// Every terminal tab with a running terminal.
fn terminal_tabs(state: &AppState, frontend: &dyn Frontend) -> Vec<TerminalTab> {
    let mut found = Vec::new();
    for workspace in state.windows.iter().flat_map(|window| &window.workspaces) {
        for pane in workspace.panes().values() {
            for tab in pane.tabs() {
                if tab.content_type() != ContentType::Terminal || !frontend.has_terminal(tab.id) {
                    continue;
                }
                found.push(TerminalTab {
                    tab: tab.id,
                    cwd: tab.state.working_directory.clone(),
                    remote: tab.state.remote_session.is_some(),
                    workspace_name: workspace.display_name(),
                    workspace_folder: workspace.folder_path.clone(),
                });
            }
        }
    }
    found
}

/// Records the profile the rules (or the defaults) give `tab` now.
fn apply_profile(state: &mut AppState, tab: Id, matches: &[boo_core::rules::ProfileMatch]) -> bool {
    let Some(at) = state.locate_tab(tab) else { return false };
    let global_default = state.settings.default_profile();
    let workspace = &state.windows[at.window].workspaces[at.workspace];
    let workspace_default = workspace.settings.default_profile.clone();
    let Some(current) = workspace.pane(at.pane).and_then(|pane| pane.tabs().get(at.tab_index)) else {
        return false;
    };
    let override_ = current.state.profile_override.clone();
    let resolved = profile::resolve(
        override_.as_deref(),
        matches,
        workspace_default.as_deref(),
        global_default.as_deref(),
        &state.profiles,
    );
    let (name, source) = match resolved {
        Some(found) => (Some(found.profile.name), Some(found.source)),
        None => (None, None),
    };
    state.with_tab(tab, |pane, index| pane.set_profile(index, override_, name, source)).is_some_and(|(_, c)| c)
}

/// Whether `tab` is the focused tab of the active window.
fn is_focused(state: &AppState, tab: Id) -> bool {
    let Some(workspace) = state.active_workspace() else { return false };
    workspace.pane(workspace.active_pane_id()).and_then(|pane| pane.active_tab_id()) == Some(tab)
}

/// `markTab`: only a tab the user is not looking at gets the mark.
fn mark_tab(state: &mut AppState, firing: &Firing) -> bool {
    if is_focused(state, firing.tab) {
        return false;
    }
    let rule_id = firing.rule_id.clone();
    state
        .with_tab(firing.tab, |pane, index| {
            let marked = pane.set_trigger_mark(Some(rule_id), index);
            pane.set_activity(true, index) | marked
        })
        .is_some_and(|(_, changed)| changed)
}

/// The folder a tab's shell is in (local tabs only).
fn tab_cwd(state: &AppState, tab: Id) -> Option<String> {
    let at = state.locate_tab(tab)?;
    let pane = state.windows[at.window].workspaces[at.workspace].pane(at.pane)?;
    let tab = pane.tabs().get(at.tab_index)?;
    let cwd = if tab.state.remote_session.is_some() {
        tab.state.remote_working_directory.clone()?
    } else {
        tab.state.working_directory.clone()
    };
    (!cwd.is_empty()).then_some(cwd)
}

/// `run`: `/bin/sh -c command` (`cmd /C` on Windows) on a background thread with the captures in
/// `BOO_MATCH_0`…`BOO_MATCH_9`, stopped after [`RUN_TIMEOUT_SECS`]; its
/// exit status and the start of its output are logged.
fn run(command: &str, firing: &Firing, cwd: Option<String>) {
    let mut process = shell_command(command);
    process.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    process.envs(run_env(&firing.captures, &firing.rule_id, &firing.tab.to_string()));
    if let Some(cwd) = cwd.filter(|cwd| Path::new(cwd).is_dir()) {
        process.current_dir(cwd);
    }
    let rule_id = firing.rule_id.clone();
    std::thread::spawn(move || {
        let line = match run_capturing(process, Duration::from_secs(RUN_TIMEOUT_SECS)) {
            Some((status, text)) if text.is_empty() => format!("run exited {status}"),
            Some((status, text)) => format!("run exited {status}: {text}"),
            None => format!("run failed or timed out after {RUN_TIMEOUT_SECS}s"),
        };
        eprintln!("boo: [Rules] {rule_id}: {line}");
    });
}

/// Runs `process` for at most `timeout`; its exit code and the first
/// [`RUN_LOG_LIMIT`] characters of its output, trimmed.
pub fn run_capturing(mut process: Command, timeout: Duration) -> Option<(i32, String)> {
    let mut child = process.spawn().ok()?;
    let readers: Vec<_> = [
        child.stdout.take().map(|out| Box::new(out) as Box<dyn Read + Send>),
        child.stderr.take().map(|err| Box::new(err) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|mut pipe| {
        std::thread::spawn(move || {
            // Bounded: a backgrounded grandchild can keep the pipe open.
            let mut kept = Vec::new();
            let mut chunk = [0u8; 4096];
            while let Ok(n) = pipe.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                if kept.len() < RUN_LOG_LIMIT * 4 {
                    kept.extend_from_slice(&chunk[..n]);
                }
            }
            kept
        })
    })
    .collect();
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut output = Vec::new();
    for reader in readers {
        // A grandchild holding the pipe: give it a moment, then go without.
        let wait = Instant::now() + Duration::from_millis(500);
        while !reader.is_finished() && Instant::now() < wait {
            std::thread::sleep(Duration::from_millis(10));
        }
        if reader.is_finished() {
            output.extend(reader.join().unwrap_or_default());
        }
    }
    let text: String = String::from_utf8_lossy(&output).chars().take(RUN_LOG_LIMIT).collect();
    Some((status.code().unwrap_or(-1), text.trim().to_string()))
}

#[cfg(test)]
mod tests;

/// `command` run by the system shell: `/bin/sh -c`, or `cmd /C` on Windows.
pub fn shell_command(command: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut process = boo_core::process::command("cmd");
        // raw_arg: cmd parses its own command line, so Rust's quoting of
        // the argument would reach the command as literal quotes.
        process.arg("/C").raw_arg(command);
        process
    }
    #[cfg(not(windows))]
    {
        let mut process = boo_core::process::command("/bin/sh");
        process.arg("-c").arg(command);
        process
    }
}
