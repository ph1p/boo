//! Git: the branch and change count in the status bar, and a sidebar panel
//! with the changed files (stage, unstage, discard, diff), commit, branches,
//! stashes, push/pull/fetch and the recent log.
//!
//! Layers: [`model`] parses git output (pure, unit-tested), [`fetch`] runs
//! git off the UI thread, [`view`] draws a snapshot and returns intents.

mod branch_picker;
mod fetch;
mod model;
mod view;

use std::cell::{OnceCell, RefCell};
use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

use boo_plugin::poll::{self, Waker};
use boo_plugin::style::Icon;
use boo_plugin::{
    process, ui::EmptyState, Command, Host, IslandSpec, Manifest, Plugin, PluginContext, PluginEvent, Poller, Registry,
    SettingField, StatusItem, Task, TerminalContext, Tone,
};

use fetch::{Action, Snapshot};
use model::{FileChange, Section};
use view::{Intent, Part, ViewState};

pub const ID: &str = "git-panel";

const SHOW_BRANCH: &str = "showBranch";
const DIFF_TOOL: &str = "diffTool";
const DIFF_LAYOUT: &str = "diffLayout";
const DIFF_WRAP: &str = "diffWrap";
const DIFF_CONTEXT: &str = "diffContext";

const SETTINGS: &[SettingField] = &[
    SettingField::bool(SHOW_BRANCH, "Show branch in status bar", true),
    SettingField::text(DIFF_TOOL, "Diff tool", "")
        .with_help("Shell command for diffs; {file} is replaced by the file path. Empty: git diff in a new tab."),
    SettingField::choice(DIFF_LAYOUT, "Diff layout", "unified", &["unified", "split"]),
    SettingField::bool(DIFF_WRAP, "Wrap diff lines", false),
    SettingField::number(DIFF_CONTEXT, "Diff context lines", 3.0, 0.0, 20.0),
];

const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// How long a "not a repository" answer for one cwd is trusted, so a
/// `git init` shows up without a cd.
const ROOT_RECHECK: Duration = Duration::from_secs(2);

pub const CMD_REFRESH: &str = "git-panel.refresh";
pub const CMD_SHOW: &str = "git-panel.show";
/// The status item's popover: the branch picker.
const POPOVER_BRANCHES: &str = "branches";
pub const CMD_STAGE_ALL: &str = "git-panel.stageAll";
pub const CMD_UNSTAGE_ALL: &str = "git-panel.unstageAll";
pub const CMD_COMMIT: &str = "git-panel.commit";
pub const CMD_PUSH: &str = "git-panel.push";
pub const CMD_PULL: &str = "git-panel.pull";
pub const CMD_FETCH: &str = "git-panel.fetch";
pub const CMD_STASH: &str = "git-panel.stash";
pub const CMD_STASH_POP: &str = "git-panel.stashPop";
/// Run by the host dialog on yes: carries out [`GitPlugin::confirming`].
const CMD_CONFIRMED: &str = "git-panel.confirmed";

/// Adds the plugin to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_plugin(GitPlugin::default());
}

#[derive(Default)]
struct RootCache {
    cwd: String,
    root: Option<String>,
    checked: Option<Instant>,
}

type ActionResult = (Action, Result<(), String>);

#[derive(Default)]
pub struct GitPlugin {
    roots: RefCell<RootCache>,
    git_installed: OnceCell<bool>,
    poller: Option<Poller<Result<Snapshot, String>>>,
    /// The repository of the focused terminal.
    root: Option<String>,
    /// What the panel shows: the last fetch plus optimistic edits.
    snapshot: Option<Snapshot>,
    fetch_error: Option<String>,
    queue: VecDeque<Action>,
    task: Option<Task<ActionResult>>,
    running: Option<Action>,
    /// Fetches older than this started before the last action finished.
    min_generation: u64,
    last_error: Option<String>,
    waker: Option<Waker>,
    view: ViewState,
    /// The action the open confirm dialog asks about.
    confirming: Option<Action>,
}

impl GitPlugin {
    /// Draws the view with `draw` once a snapshot is there (a notice
    /// before), then runs what it asked for. `draw` returns whether the
    /// error card was dismissed.
    fn draw_view(
        &mut self,
        ui: &mut boo_plugin::egui::Ui,
        cx: &mut PluginContext,
        draw: impl FnOnce(
            &mut boo_plugin::egui::Ui,
            &boo_plugin::Theme,
            &Snapshot,
            &mut ViewState,
            Option<&str>,
            Option<&str>,
            &mut Vec<Intent>,
        ) -> bool,
    ) {
        if self.waker.is_none() {
            self.waker = Some(poll::waker(ui.ctx()));
        }
        // The poller only runs on frames; ask for one when the next is due.
        ui.ctx().request_repaint_after(POLL_INTERVAL);
        let Some(snapshot) = self.snapshot.clone() else {
            match &self.fetch_error {
                Some(e) => {
                    let state = EmptyState::new(Icon::CircleAlert, "Could not read git status").error().body(e);
                    if state.action_icon("Retry", Icon::RefreshCw).show(ui, cx.theme).action {
                        self.refresh();
                    }
                }
                None if self.root.is_some() => {
                    EmptyState::loading("Reading repository\u{2026}").show(ui, cx.theme);
                }
                None => {
                    EmptyState::new(Icon::GitBranch, "Not a git repository")
                        .body("Open a terminal inside a repository.")
                        .show(ui, cx.theme);
                }
            }
            return;
        };
        let mut intents = Vec::new();
        let busy = self.running.as_ref().map(|a| a.label().to_string());
        let error = self.last_error.clone();
        if draw(ui, cx.theme, &snapshot, &mut self.view, busy.as_deref(), error.as_deref(), &mut intents) {
            self.last_error = None;
        }
        if let Some(confirm) = self.view.confirm.take() {
            self.ask(confirm, cx.host);
        }
        for intent in intents {
            self.handle(intent, cx);
        }
    }

    fn git_installed(&self) -> bool {
        *self.git_installed.get_or_init(|| process::exists("git"))
    }

    /// The repository root for `cwd`, cached per cwd.
    fn root_for(&self, cwd: &str) -> Option<String> {
        let mut cache = self.roots.borrow_mut();
        let fresh =
            cache.cwd == cwd && cache.checked.is_some_and(|t| cache.root.is_some() || t.elapsed() < ROOT_RECHECK);
        if !fresh {
            cache.cwd = cwd.to_string();
            cache.root = fetch::find_repo_root(cwd);
            cache.checked = Some(Instant::now());
        }
        cache.root.clone()
    }

    fn terminal_root(&self, terminal: &TerminalContext) -> Option<String> {
        if terminal.is_remote() || !self.git_installed() {
            return None;
        }
        // The host finds it for the cwd; ask git only without one, so a
        // `git init` shows up without a cd.
        if let Some(root) = &terminal.git_root {
            return Some(root.clone());
        }
        let cwd = if terminal.cwd.is_empty() { &terminal.workspace_folder } else { &terminal.cwd };
        self.root_for(cwd)
    }

    fn poller(&mut self) -> &mut Poller<Result<Snapshot, String>> {
        self.poller.get_or_insert_with(|| Poller::new(POLL_INTERVAL))
    }

    fn refresh(&mut self) {
        if let Some(poller) = &mut self.poller {
            poller.refresh();
        }
    }

    fn busy(&self) -> bool {
        self.running.is_some() || !self.queue.is_empty()
    }

    fn enqueue(&mut self, action: Action) {
        if let (Action::Git { args, .. }, Some(snapshot)) = (&action, &mut self.snapshot) {
            model::apply_optimistic(&mut snapshot.status.files, args);
        }
        self.queue.push_back(action);
        self.drive();
    }

    /// Collects a finished action and starts the next one.
    fn drive(&mut self) {
        if let Some((action, result)) = self.task.as_mut().and_then(Task::take) {
            self.task = None;
            self.running = None;
            match result {
                Ok(()) if action.is_commit() => {
                    self.view.message.clear();
                    self.view.amend = false;
                }
                Ok(()) => {}
                Err(e) => self.last_error = Some(format!("{}: {e}", action.label())),
            }
            self.min_generation = fetch::current_generation() + 1;
            self.refresh();
        }
        if self.task.is_some() {
            return;
        }
        let (Some(root), Some(action)) = (self.root.clone(), self.queue.pop_front()) else { return };
        self.running = Some(action.clone());
        self.task = Some(Task::spawn(self.waker.clone(), move || {
            let result = fetch::run_action(&root, &action);
            (action, result)
        }));
    }

    /// Takes a new fetch result, unless an action would make it stale.
    fn adopt_fetch(&mut self) {
        let Some(value) = self.poller.as_ref().and_then(|p| p.value()) else { return };
        match value {
            Ok(snap) => {
                let newer =
                    self.snapshot.as_ref().is_none_or(|s| s.generation != snap.generation || s.root != snap.root);
                let current = Some(&snap.root) == self.root.as_ref();
                if newer && current && !self.busy() && snap.generation >= self.min_generation {
                    self.snapshot = Some(snap.clone());
                    self.fetch_error = None;
                }
            }
            Err(e) => self.fetch_error = Some(e.clone()),
        }
    }

    fn full_path(&self, rel: &str) -> String {
        match &self.root {
            // Git paths use `/`; join each part for native separators.
            Some(root) => rel
                .split('/')
                .fold(Path::new(root).to_path_buf(), |p, part| p.join(part))
                .to_string_lossy()
                .into_owned(),
            None => rel.to_string(),
        }
    }

    /// Runs `command` in the focused terminal when it sits at a prompt in
    /// this repository, else in a new tab in the repository.
    fn run_in_terminal(&self, command: &str, cx: &mut PluginContext) {
        let Some(root) = &self.root else { return };
        let at_prompt = cx.terminal.process.is_empty();
        if at_prompt && self.terminal_root(cx.terminal).as_ref() == Some(root) {
            cx.host.exec(command);
        } else {
            cx.host.new_tab(Some(root), Some(command));
        }
    }

    fn show_diff(&self, file: &FileChange, section: Section, cx: &mut PluginContext) {
        let Some(root) = &self.root else { return };
        let full = self.full_path(&file.path);
        let tool = cx.setting_string(DIFF_TOOL, "");
        if section == Section::Untracked && tool.trim().is_empty() {
            // Nothing to diff against: show the file itself.
            cx.host.open_file(&full);
            return;
        }
        let context = model::clamp_context(cx.setting_f64(DIFF_CONTEXT, 3.0));
        let command = model::diff_command(file, section, &full, &tool, context);
        if tool.trim().is_empty() {
            cx.host.new_tab(Some(root), Some(&command));
        } else {
            self.run_in_terminal(&command, cx);
        }
    }

    fn remote_op(&self, intent: &Intent, cx: &mut PluginContext) {
        let command = match intent {
            Intent::Fetch => "git fetch --all --prune",
            Intent::Pull => "git pull",
            Intent::Push => match self.snapshot.as_ref().map(|s| s.status.upstream.is_some()) {
                Some(false) => "git push -u origin HEAD",
                _ => "git push",
            },
            _ => return,
        };
        self.run_in_terminal(command, cx);
    }

    /// Opens the host dialog; [`CMD_CONFIRMED`] runs the action on yes.
    fn ask(&mut self, confirm: view::Confirm, host: &mut dyn Host) {
        let mut dialog = boo_plugin::Confirm::new(confirm.title, confirm.button, CMD_CONFIRMED).destructive();
        if !confirm.detail.is_empty() {
            dialog = dialog.message(confirm.detail);
        }
        self.confirming = Some(confirm.action);
        host.confirm(dialog);
    }

    fn handle(&mut self, intent: Intent, cx: &mut PluginContext) {
        match intent {
            Intent::Refresh => {
                self.last_error = None;
                self.refresh();
            }
            Intent::Run(action) => self.enqueue(action),
            Intent::ShowDiff(file, section) => self.show_diff(&file, section, cx),
            Intent::OpenFile(rel) => cx.host.open_file(&self.full_path(&rel)),
            Intent::Copy(text) => cx.host.copy(&text),
            Intent::Reveal(rel) => cx.host.reveal(&self.full_path(&rel)),
            Intent::OpenUrl(url) => cx.host.open_external(&url),
            Intent::ShowCommit(hash) => {
                if let Some(root) = &self.root {
                    cx.host.new_tab(Some(root), Some(&format!("git show {}", model::shell_quote(&hash))));
                }
            }
            Intent::Push | Intent::Pull | Intent::Fetch => self.remote_op(&intent, cx),
        }
    }
}

impl Plugin for GitPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Git", "arrow.triangle.branch")
            .description("Git branch, status, and changed files")
            .order(20)
            .settings(SETTINGS)
    }

    fn is_available(&self, terminal: &TerminalContext) -> bool {
        self.terminal_root(terminal).is_some()
    }

    fn deactivate(&mut self) {
        self.poller = None;
        self.snapshot = None;
        self.root = None;
        self.queue.clear();
        self.fetch_error = None;
    }

    fn on_event(&mut self, event: &PluginEvent, _cx: &mut PluginContext) {
        match event {
            PluginEvent::CwdChanged { .. } | PluginEvent::FocusChanged { .. } | PluginEvent::CommandEnded { .. } => {
                self.refresh()
            }
            _ => {}
        }
    }

    fn update(&mut self, cx: &mut PluginContext) {
        let root = self.terminal_root(cx.terminal);
        if root != self.root {
            self.snapshot = None;
            self.fetch_error = None;
            self.last_error = None;
            self.view.confirm = None;
            self.confirming = None;
            // Actions queued for the old repository do not carry over.
            self.queue.clear();
            self.root = root;
        }
        let Some(root) = self.root.clone() else { return };
        let waker = self.waker.clone();
        self.poller().poll(&root, waker, |root| fetch::snapshot(&root));
        self.drive();
        self.adopt_fetch();
    }

    /// Draws the pinned title bar once a repository snapshot exists.
    fn sidebar_header(&mut self, ui: &mut boo_plugin::egui::Ui, cx: &mut PluginContext) {
        let Some(snapshot) = self.snapshot.clone() else {
            boo_plugin::ui::Header::new("Git").show(ui, cx.theme, |_| {});
            return;
        };
        let busy = self.running.as_ref().map(|a| a.label().to_string());
        let mut intents = Vec::new();
        view::title_bar(ui, cx.theme, &snapshot, busy.as_deref(), &mut intents);
        for intent in intents {
            self.handle(intent, cx);
        }
    }

    fn sidebar(&mut self, ui: &mut boo_plugin::egui::Ui, cx: &mut PluginContext) {
        self.draw_view(ui, cx, |ui, theme, snapshot, view, busy, error, intents| {
            view::draw(ui, theme, snapshot, view, busy, error, intents)
        });
    }

    fn islands(&self) -> Vec<IslandSpec> {
        Part::ALL.into_iter().map(|part| IslandSpec::new(part.id(), part.title()).icon(part.icon())).collect()
    }

    fn island(&mut self, id: &str, ui: &mut boo_plugin::egui::Ui, cx: &mut PluginContext) {
        let Some(part) = Part::from_id(id) else { return };
        self.draw_view(ui, cx, |ui, theme, snapshot, view, _, _, intents| {
            view::draw_part(ui, theme, snapshot, view, part, intents);
            false
        });
    }

    fn status(&mut self, cx: &mut PluginContext) -> Vec<StatusItem> {
        if !cx.setting_bool(SHOW_BRANCH, true) {
            return Vec::new();
        }
        let Some(snapshot) = &self.snapshot else { return Vec::new() };
        let tone = if snapshot.status.files.is_empty() { Tone::Success } else { Tone::Warning };
        // A branch switch in flight shows instead of the branch it leaves.
        let switching = self.running.as_ref().filter(|a| a.switches_branch());
        let (text, tone) = match switching {
            Some(action) => (format!("{}\u{2026}", action.label()), Tone::Accent),
            None => {
                let max = cx.host.app_setting("statusBarBranchMaxLength").and_then(|v| v.as_i64()).filter(|v| *v > 0);
                (model::status_text(&snapshot.status, max.unwrap_or(20) as usize), tone)
            }
        };
        vec![StatusItem::new(text)
            .named("branch", "Git Branch")
            .icon(boo_plugin::style::Icon::GitBranch)
            .tooltip(format!("{}\nClick to switch branches", snapshot.root))
            .order(15)
            .tone(tone)
            .popover(POPOVER_BRANCHES)
            .on_click(CMD_SHOW)]
    }

    fn status_popover(&mut self, key: &str, ui: &mut boo_plugin::egui::Ui, cx: &mut PluginContext) {
        if key != POPOVER_BRANCHES {
            return;
        }
        if self.waker.is_none() {
            self.waker = Some(poll::waker(ui.ctx()));
        }
        let Some(snapshot) = self.snapshot.clone() else {
            EmptyState::new(Icon::GitBranch, "Not a git repository").inline().show(ui, cx.theme);
            return;
        };
        let running = self.running.as_ref().map(|a| a.label().to_string());
        let error = self.last_error.clone();
        let busy = branch_picker::Busy { running: running.as_deref(), error: error.as_deref() };
        if let Some(action) = branch_picker::show(ui, cx.theme, &snapshot, &mut self.view.picker, busy) {
            self.last_error = None;
            self.enqueue(action);
        }
    }

    fn commands(&self) -> Vec<Command> {
        vec![
            Command::new(CMD_SHOW, "Git: Show Panel").menu("Git"),
            Command::new(CMD_REFRESH, "Git: Refresh").menu("Git"),
            Command::new(CMD_STAGE_ALL, "Git: Stage All Changes").menu("Git"),
            Command::new(CMD_UNSTAGE_ALL, "Git: Unstage All").menu("Git"),
            Command::new(CMD_COMMIT, "Git: Commit\u{2026}").menu("Git"),
            Command::new(CMD_FETCH, "Git: Fetch").menu("Git"),
            Command::new(CMD_PULL, "Git: Pull").menu("Git"),
            Command::new(CMD_PUSH, "Git: Push").menu("Git"),
            Command::new(CMD_STASH, "Git: Stash Changes").menu("Git"),
            Command::new(CMD_STASH_POP, "Git: Pop Latest Stash").menu("Git"),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        if id == CMD_CONFIRMED {
            if let Some(action) = self.confirming.take() {
                self.enqueue(action);
            }
            return true;
        }
        let known = [
            CMD_SHOW,
            CMD_REFRESH,
            CMD_STAGE_ALL,
            CMD_UNSTAGE_ALL,
            CMD_COMMIT,
            CMD_FETCH,
            CMD_PULL,
            CMD_PUSH,
            CMD_STASH,
            CMD_STASH_POP,
        ];
        if !known.contains(&id) {
            return false;
        }
        if self.root.is_none() {
            self.root = self.terminal_root(cx.terminal);
        }
        if self.root.is_none() {
            cx.host.notify("Git", "Not a git repository");
            return true;
        }
        match id {
            CMD_SHOW => cx.host.show_sidebar_panel(ID),
            CMD_REFRESH => self.handle(Intent::Refresh, cx),
            CMD_STAGE_ALL => self.enqueue(Action::git("Stage all", &["add", "-A"])),
            CMD_UNSTAGE_ALL => self.enqueue(Action::git("Unstage all", &["restore", "--staged", "--", "."])),
            CMD_COMMIT => {
                match self.snapshot.as_ref().and_then(|s| view::commit_action(s, &self.view.message, self.view.amend)) {
                    Some(action) => self.enqueue(action),
                    None => {
                        self.view.focus_commit = true;
                        cx.host.show_sidebar_panel(ID);
                    }
                }
            }
            CMD_FETCH => self.remote_op(&Intent::Fetch, cx),
            CMD_PULL => self.remote_op(&Intent::Pull, cx),
            CMD_PUSH => self.remote_op(&Intent::Push, cx),
            CMD_STASH => self.enqueue(Action::git("Stash", &["stash", "push", "--include-untracked"])),
            CMD_STASH_POP => self.enqueue(Action::git("Pop stash", &["stash", "pop"])),
            _ => unreachable!(),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, Theme};

    fn temp_repo(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-gitplugin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let root = dir.to_str().unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "T"],
            &["config", "commit.gpgsign", "false"],
        ] {
            fetch::git(root, args, Duration::from_secs(10)).unwrap();
        }
        dir
    }

    /// Runs `update` until `done` holds.
    fn settle(plugin: &mut GitPlugin, terminal: &TerminalContext, done: impl Fn(&GitPlugin) -> bool) {
        let theme = Theme::default();
        let mut host = RecordingHost::default();
        for _ in 0..400 {
            let mut cx = PluginContext::new(ID, terminal, &theme, &mut host);
            plugin.update(&mut cx);
            if done(plugin) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("plugin did not settle");
    }

    #[test]
    fn manifest_matches_swift() {
        let m = GitPlugin::default().manifest();
        assert_eq!(m.id, "git-panel");
        let keys: Vec<_> = SETTINGS.iter().map(|s| s.key).collect();
        assert_eq!(keys, ["showBranch", "diffTool", "diffLayout", "diffWrap", "diffContext"]);
    }

    #[test]
    fn unavailable_outside_a_repo_and_in_remote_sessions() {
        let plugin = GitPlugin::default();
        let outside = std::env::temp_dir().join(format!("boo-gitplugin-none-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        // The temp dir may itself sit in a repository on odd setups.
        if fetch::find_repo_root(outside.to_str().unwrap()).is_none() {
            assert!(!plugin.is_available(&TerminalContext::local(outside.to_str().unwrap())));
        }
        let _ = std::fs::remove_dir_all(outside);
        if !process::exists("git") {
            return;
        }
        let dir = temp_repo("avail");
        let mut terminal = TerminalContext::local(dir.join("sub").to_str().unwrap());
        assert!(plugin.is_available(&terminal));
        terminal.remote = Some(boo_core::remote::RemoteSessionType::Mosh { host: "h".into() });
        assert!(!plugin.is_available(&terminal));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stages_commits_and_reports_status() {
        if !process::exists("git") {
            return;
        }
        let dir = temp_repo("flow");
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        let terminal = TerminalContext::local(dir.to_str().unwrap());
        let theme = Theme::default();
        let mut plugin = GitPlugin::default();
        settle(&mut plugin, &terminal, |p| p.snapshot.is_some());

        let mut host = RecordingHost::default();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        let status = plugin.status(&mut cx);
        assert_eq!(status[0].text, "main, 1 changed");
        assert_eq!(status[0].tone, boo_plugin::Tone::Warning);

        assert!(plugin.run_command(CMD_STAGE_ALL, &mut cx));
        // Optimistic: staged at once.
        assert_eq!(plugin.snapshot.as_ref().unwrap().status.staged_count(), 1);
        settle(&mut plugin, &terminal, |p| {
            !p.busy() && p.snapshot.as_ref().is_some_and(|s| s.status.staged_count() == 1)
        });

        plugin.view.message = "first".into();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.run_command(CMD_COMMIT, &mut cx));
        settle(&mut plugin, &terminal, |p| {
            !p.busy() && p.snapshot.as_ref().is_some_and(|s| s.status.files.is_empty() && s.log.len() == 1)
        });
        assert!(plugin.view.message.is_empty());
        assert_eq!(plugin.last_error, None);

        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert_eq!(plugin.status(&mut cx)[0].text, "main");
        assert_eq!(plugin.status(&mut cx)[0].tone, Tone::Success);
        cx.set_setting(SHOW_BRANCH, false);
        assert!(plugin.status(&mut cx).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_actions_surface_an_error() {
        if !process::exists("git") {
            return;
        }
        let dir = temp_repo("err");
        let terminal = TerminalContext::local(dir.to_str().unwrap());
        let mut plugin = GitPlugin::default();
        settle(&mut plugin, &terminal, |p| p.snapshot.is_some());
        plugin.enqueue(Action::git("Switch to nope", &["switch", "nope"]));
        settle(&mut plugin, &terminal, |p| !p.busy());
        assert!(plugin.last_error.as_deref().is_some_and(|e| e.starts_with("Switch to nope: ")));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn plugin_at(root: &str, upstream: Option<&str>) -> GitPlugin {
        let mut plugin = GitPlugin { root: Some(root.to_string()), ..GitPlugin::default() };
        let mut snapshot = Snapshot { root: root.to_string(), ..Snapshot::default() };
        snapshot.status.upstream = upstream.map(str::to_string);
        plugin.snapshot = Some(snapshot);
        plugin
    }

    #[test]
    fn remote_ops_type_at_the_prompt_or_open_a_tab() {
        if !process::exists("git") {
            return;
        }
        let dir = temp_repo("remote");
        let root = dir.to_str().unwrap();
        let theme = Theme::default();
        let mut plugin = plugin_at(root, None);

        let mut terminal = TerminalContext::local(root);
        let mut host = RecordingHost::default();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.run_command(CMD_PUSH, &mut cx);
        assert_eq!(host.calls_to("control send_text").len(), 1);
        assert!(host.calls[0].contains("git push -u origin HEAD"));

        terminal.process = "vim".into();
        plugin.snapshot.as_mut().unwrap().status.upstream = Some("origin/main".into());
        let mut host = RecordingHost::default();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.run_command(CMD_PULL, &mut cx);
        plugin.run_command(CMD_PUSH, &mut cx);
        let tabs = host.calls_to("control new_tab");
        assert_eq!(tabs.len(), 2);
        assert!(tabs[0].contains("\"git pull\"") && tabs[1].contains("\"git push\""));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn diffs_open_in_a_tab_or_the_configured_tool() {
        let theme = Theme::default();
        let terminal = TerminalContext::local("/repo");
        let plugin = plugin_at("/repo", None);
        let file = FileChange::new("src/a b.rs", ' ', 'M');

        let mut host = RecordingHost::default();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.show_diff(&file, Section::Unstaged, &mut cx);
        plugin.show_diff(&FileChange::new("src/a b.rs", 'M', ' '), Section::Staged, &mut cx);
        plugin.show_diff(&FileChange::new("new.txt", '?', '?'), Section::Untracked, &mut cx);
        let tabs = host.calls_to("control new_tab");
        assert!(tabs[0].contains("git diff -U3 -- 'src/a b.rs'"), "{tabs:?}");
        assert!(tabs[1].contains("git diff --cached -U3"));
        let new = Path::new("/repo").join("new.txt");
        assert!(host.calls[2].ends_with(&format!(" {}", new.display())), "{:?}", host.calls);

        let mut host = RecordingHost::default();
        host.plugin_settings.insert((ID.into(), DIFF_TOOL.into()), "code --diff {file}".into());
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.show_diff(&file, Section::Unstaged, &mut cx);
        // /repo is not a repository on disk, so it runs in a new tab.
        // The call carries JSON, which escapes a Windows backslash.
        let full = Path::new("/repo").join("src").join("a b.rs").display().to_string().replace('\\', "\\\\");
        assert!(host.calls[0].contains(&format!("code --diff '{full}'")), "{:?}", host.calls);
    }

    #[test]
    fn intents_reach_the_host() {
        let theme = Theme::default();
        let terminal = TerminalContext::local("/repo");
        let mut plugin = plugin_at("/repo", None);
        let mut host = RecordingHost::default();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.handle(Intent::Reveal("a/b.txt".into()), &mut cx);
        plugin.handle(Intent::Copy("abc".into()), &mut cx);
        plugin.handle(Intent::OpenUrl("https://github.com/x/y".into()), &mut cx);
        plugin.handle(Intent::ShowCommit("abc123".into()), &mut cx);
        assert_eq!(host.calls[0], format!("reveal {}", Path::new("/repo").join("a").join("b.txt").display()));
        assert_eq!(host.calls[1], "copy abc");
        assert_eq!(host.calls[2], "open_external https://github.com/x/y");
        assert!(host.calls[3].contains("git show abc123"));
    }

    #[test]
    fn commit_command_without_a_message_focuses_the_panel() {
        let theme = Theme::default();
        let terminal = TerminalContext::local("/repo");
        let mut plugin = plugin_at("/repo", None);
        plugin.snapshot.as_mut().unwrap().status.files = vec![FileChange::new("a", 'M', ' ')];
        let mut host = RecordingHost::default();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.run_command(CMD_COMMIT, &mut cx));
        assert!(plugin.view.focus_commit);
        assert!(!plugin.run_command("other.cmd", &mut cx));
        assert_eq!(host.calls, ["show_sidebar_panel git-panel"]);
    }

    #[test]
    fn confirmed_actions_run_only_on_yes() {
        let theme = Theme::default();
        let terminal = TerminalContext::local("/repo");
        let mut plugin = plugin_at("/repo", None);
        let mut host = RecordingHost::default();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        let action = Action::git("Discard a", &["checkout", "--", "a"]);
        let confirm = view::Confirm { title: "t".into(), detail: String::new(), button: "Discard".into(), action };
        plugin.ask(confirm, cx.host);
        assert!(!plugin.busy());
        assert!(plugin.run_command(CMD_CONFIRMED, &mut cx));
        assert!(plugin.busy());
        plugin.queue.clear();
        // A stale yes does nothing.
        assert!(plugin.run_command(CMD_CONFIRMED, &mut cx));
        assert!(plugin.queue.is_empty());
    }
}
