//! Docker: the running container count in the status bar, and a sidebar
//! panel with containers (grouped by compose project), images, networks and
//! volumes. Start, stop, restart, pause and remove go through the Engine API
//! on the daemon socket; logs, exec and inspect open a new tab; compose
//! up/down/restart/stop run the docker CLI.
//!
//! Layers: [`model`] parses API JSON and groups compose projects (pure,
//! unit-tested), [`fetch`] talks to the daemon off the UI thread, [`view`]
//! draws a snapshot and returns intents.

mod fetch;
mod model;
mod view;

use std::cell::{OnceCell, RefCell};
use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use boo_plugin::poll::{self, Waker};
use boo_plugin::{
    ui, Command, Host, Manifest, Plugin, PluginContext, PluginEvent, Poller, Registry, SettingField, StatusItem, Task,
    TerminalContext, Tone,
};

use fetch::{Action, Snapshot};
use model::ComposeProject;
use view::{Intent, Panel, ViewState};

pub const ID: &str = "docker";

const SOCKET_PATH: &str = "socketPath";

const SETTINGS: &[SettingField] = &[SettingField::text(SOCKET_PATH, "Docker socket path", "")
    .with_help("Empty: DOCKER_HOST, Colima, Docker Desktop, then /var/run/docker.sock.")];

const POLL_INTERVAL: Duration = Duration::from_secs(3);

pub const CMD_REFRESH: &str = "docker.refresh";
pub const CMD_SHOW: &str = "docker.show";
/// Run by the host dialog on yes: carries out [`DockerPlugin::confirming`].
const CMD_CONFIRMED: &str = "docker.confirmed";

/// Adds the plugin to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_plugin(DockerPlugin::default());
}

type ActionResult = (Action, Result<(), String>);

#[derive(Default)]
pub struct DockerPlugin {
    poller: Option<Poller<Result<Snapshot, String>>>,
    snapshot: Option<Snapshot>,
    /// Why the daemon cannot be reached.
    connect_error: Option<String>,
    queue: VecDeque<Action>,
    task: Option<Task<ActionResult>>,
    running: Option<Action>,
    /// The last failed action.
    last_error: Option<String>,
    cli: OnceCell<Option<String>>,
    /// The workspace folder and whether it holds a compose file.
    compose_folder: RefCell<Option<(String, bool)>>,
    waker: Option<Waker>,
    view: ViewState,
    /// The action the open confirm dialog asks about.
    confirming: Option<Action>,
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl DockerPlugin {
    fn has_cli(&self) -> bool {
        self.cli.get_or_init(fetch::docker_cli).is_some()
    }

    fn refresh(&mut self) {
        if let Some(poller) = &mut self.poller {
            poller.refresh();
        }
    }

    /// The workspace folder when it holds a compose file, cached per folder.
    fn pinned_folder(&self, terminal: &TerminalContext) -> Option<String> {
        let folder = &terminal.workspace_folder;
        if folder.is_empty() {
            return None;
        }
        let mut cache = self.compose_folder.borrow_mut();
        if cache.as_ref().is_none_or(|(f, _)| f != folder) {
            let found = model::has_compose_file(folder, |p| Path::new(p).is_file());
            *cache = Some((folder.clone(), found));
        }
        cache.as_ref().filter(|(_, found)| *found).map(|(f, _)| f.clone())
    }

    fn enqueue(&mut self, action: Action) {
        self.queue.push_back(action);
        self.drive();
    }

    /// Collects a finished action and starts the next one.
    fn drive(&mut self) {
        if let Some((action, result)) = self.task.as_mut().and_then(Task::take) {
            self.task = None;
            self.running = None;
            if let Err(e) = result {
                self.last_error = Some(format!("{}: {e}", action.label()));
            }
            self.refresh();
        }
        if self.task.is_some() {
            return;
        }
        let Some(socket) = self.snapshot.as_ref().map(|s| s.socket.clone()) else { return };
        let Some(action) = self.queue.pop_front() else { return };
        self.running = Some(action.clone());
        self.task = Some(Task::spawn(self.waker.clone(), move || {
            let result = fetch::run_action(&socket, &action);
            (action, result)
        }));
    }

    fn busy_projects(&self) -> Vec<String> {
        self.running
            .iter()
            .chain(self.queue.iter())
            .filter_map(|a| match a {
                Action::Compose { project, .. } => Some(project.id()),
                _ => None,
            })
            .collect()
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
            Intent::Tab { cwd, command } => {
                let cwd = cwd.filter(|d| Path::new(d).is_dir());
                cx.host.new_tab(cwd.as_deref(), Some(&command));
            }
            Intent::Copy(text) => cx.host.copy(&text),
            Intent::OpenUrl(url) => cx.host.open_external(&url),
        }
    }
}

impl Plugin for DockerPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Docker", "shippingbox").description("Running Docker containers").order(30).settings(SETTINGS)
    }

    fn is_available(&self, terminal: &TerminalContext) -> bool {
        !terminal.is_remote()
    }

    fn deactivate(&mut self) {
        self.poller = None;
        self.snapshot = None;
        self.connect_error = None;
        self.queue.clear();
    }

    fn on_event(&mut self, event: &PluginEvent, _cx: &mut PluginContext) {
        if let PluginEvent::CommandEnded { .. } = event {
            // `docker run` and friends: show the change at once.
            self.refresh();
        }
    }

    fn update(&mut self, cx: &mut PluginContext) {
        let socket = cx.setting_string(SOCKET_PATH, "");
        let waker = self.waker.clone();
        self.poller
            .get_or_insert_with(|| Poller::new(POLL_INTERVAL))
            .poll(&socket, waker, |socket| fetch::snapshot(&socket));
        if let Some(value) = self.poller.as_ref().and_then(|p| p.value()) {
            match value {
                Ok(snap) => {
                    if self.snapshot.as_ref() != Some(snap) {
                        self.snapshot = Some(snap.clone());
                    }
                    self.connect_error = None;
                }
                Err(e) => {
                    self.snapshot = None;
                    self.connect_error = Some(e.clone());
                }
            }
        }
        self.drive();
    }

    /// Pinned header: title, running-action status and refresh.
    fn sidebar_header(&mut self, ui: &mut boo_plugin::egui::Ui, cx: &mut PluginContext) {
        let mut intents = Vec::new();
        let running = self.running.as_ref().map(Action::label);
        view::panel_header(ui, cx.theme, running.as_deref(), &mut intents);
        for intent in intents {
            self.handle(intent, cx);
        }
    }

    fn sidebar(&mut self, ui: &mut boo_plugin::egui::Ui, cx: &mut PluginContext) {
        if self.waker.is_none() {
            self.waker = Some(poll::waker(ui.ctx()));
        }
        // The poller only runs on frames; ask for one when the next is due.
        ui.ctx().request_repaint_after(POLL_INTERVAL);
        let mut intents = Vec::new();
        let Some(snapshot) = self.snapshot.clone() else {
            match &self.connect_error {
                Some(e) => view::disconnected(ui, cx.theme, e, &mut intents),
                None => {
                    ui::EmptyState::loading("Connecting to Docker…").show(ui, cx.theme);
                }
            }
            for intent in intents {
                self.handle(intent, cx);
            }
            return;
        };
        let pinned = self.pinned_folder(cx.terminal);
        let canonical =
            |p: &str| std::fs::canonicalize(p).map(|c| c.to_string_lossy().into_owned()).unwrap_or_else(|_| p.into());
        let (projects, loose): (Vec<ComposeProject>, _) =
            model::group(&snapshot.containers, pinned.as_deref(), canonical);
        let busy = self.busy_projects();
        let error = self.last_error.clone();
        let panel = Panel {
            snapshot: &snapshot,
            projects: &projects,
            loose: &loose,
            busy_projects: &busy,
            error: error.as_deref(),
            has_cli: self.has_cli(),
            now: now(),
        };
        if view::draw(ui, cx.theme, &panel, &mut self.view, &mut intents) {
            self.last_error = None;
        }
        if let Some(confirm) = self.view.confirm.take() {
            self.ask(confirm, cx.host);
        }
        for intent in intents {
            self.handle(intent, cx);
        }
    }

    fn sidebar_title(&self, _cx: &PluginContext) -> Option<String> {
        if self.connect_error.is_some() {
            return Some("Docker (disconnected)".into());
        }
        let containers = &self.snapshot.as_ref()?.containers;
        if containers.is_empty() {
            return None;
        }
        Some(format!("Docker ({}/{})", model::running_count(containers), containers.len()))
    }

    fn status(&mut self, _cx: &mut PluginContext) -> Vec<StatusItem> {
        if let Some(error) = &self.connect_error {
            return vec![StatusItem::new("disconnected")
                .named("containers", "Docker Containers")
                .tooltip(format!("Docker: {error}"))
                .right()
                .order(10)
                .tone(Tone::Error)
                .on_click(CMD_SHOW)];
        }
        let Some(snapshot) = &self.snapshot else { return Vec::new() };
        let Some(text) = model::status_text(&snapshot.containers) else { return Vec::new() };
        let tone = if model::running_count(&snapshot.containers) > 0 { Tone::Success } else { Tone::Normal };
        vec![StatusItem::new(text)
            .named("containers", "Docker Containers")
            .tooltip("Docker containers\nClick to open the Docker panel")
            .right()
            .order(10)
            .tone(tone)
            .on_click(CMD_SHOW)]
    }

    fn commands(&self) -> Vec<Command> {
        vec![
            Command::new(CMD_SHOW, "Docker: Show Panel").menu("Docker"),
            Command::new(CMD_REFRESH, "Docker: Refresh").menu("Docker"),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        match id {
            CMD_SHOW => cx.host.show_sidebar_panel(ID),
            CMD_REFRESH => self.handle(Intent::Refresh, cx),
            CMD_CONFIRMED => {
                if let Some(action) = self.confirming.take() {
                    self.enqueue(action);
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, Theme};
    use model::{Container, ContainerState};

    fn with_containers(states: &[ContainerState]) -> DockerPlugin {
        let containers = states.iter().enumerate().map(|(i, s)| Container::new(&i.to_string(), "c", *s)).collect();
        DockerPlugin { snapshot: Some(Snapshot { containers, ..Snapshot::default() }), ..DockerPlugin::default() }
    }

    #[test]
    fn manifest_matches_swift() {
        let m = DockerPlugin::default().manifest();
        assert_eq!((m.id, m.name), ("docker", "Docker"));
        assert_eq!(SETTINGS[0].key, "socketPath");
        let ids: Vec<_> = DockerPlugin::default().commands().into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["docker.show", "docker.refresh"]);
    }

    #[test]
    fn unavailable_in_remote_sessions() {
        let plugin = DockerPlugin::default();
        let mut terminal = TerminalContext::local("/tmp");
        assert!(plugin.is_available(&terminal));
        terminal.remote = Some(boo_core::remote::RemoteSessionType::Mosh { host: "h".into() });
        assert!(!plugin.is_available(&terminal));
    }

    #[test]
    fn status_and_title_count_running_containers() {
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::default();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);

        let mut plugin = with_containers(&[ContainerState::Running, ContainerState::Exited]);
        let status = plugin.status(&mut cx);
        assert_eq!(status[0].text, "1/2 running");
        assert_eq!(status[0].order, 10);
        assert_eq!(status[0].command.as_deref(), Some(CMD_SHOW));
        assert_eq!(status[0].tone, Tone::Success);
        assert_eq!(plugin.sidebar_title(&cx).as_deref(), Some("Docker (1/2)"));

        let mut plugin = with_containers(&[]);
        assert!(plugin.status(&mut cx).is_empty());
        assert_eq!(plugin.sidebar_title(&cx), None);

        let mut plugin = DockerPlugin { connect_error: Some("No Docker socket found".into()), ..Default::default() };
        let status = plugin.status(&mut cx);
        assert_eq!(status[0].text, "disconnected");
        assert_eq!(status[0].tone, Tone::Error);
        assert_eq!(plugin.sidebar_title(&cx).as_deref(), Some("Docker (disconnected)"));
    }

    #[test]
    fn intents_reach_the_host() {
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::default();
        let mut plugin = DockerPlugin::default();
        {
            let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
            plugin.handle(Intent::Tab { cwd: None, command: model::exec_command("web") }, &mut cx);
            plugin.handle(Intent::Copy("abc".into()), &mut cx);
            plugin.handle(Intent::OpenUrl("http://localhost:8080".into()), &mut cx);
            assert!(plugin.run_command(CMD_SHOW, &mut cx));
            assert!(!plugin.run_command("docker.nope", &mut cx));
        }
        assert!(host.calls[0].starts_with("control new_tab"));
        assert!(host.calls[0].contains("docker exec -it web sh"));
        assert_eq!(host.calls[1], "copy abc");
        assert_eq!(host.calls[2], "open_external http://localhost:8080");
        assert_eq!(host.calls[3], "show_sidebar_panel docker");
    }

    #[test]
    fn confirmed_actions_run_only_on_yes() {
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::default();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        let mut plugin = DockerPlugin::default();
        let action = Action::Container { id: "a".into(), name: "web".into(), op: fetch::ContainerOp::Remove };
        let confirm = view::Confirm { title: "t".into(), detail: String::new(), button: "Remove".into(), action };
        plugin.ask(confirm, cx.host);
        assert!(plugin.queue.is_empty());
        assert!(plugin.run_command(CMD_CONFIRMED, &mut cx));
        assert_eq!(plugin.queue.len(), 1);
        // A second yes (a stale dialog) does nothing.
        assert!(plugin.run_command(CMD_CONFIRMED, &mut cx));
        assert_eq!(plugin.queue.len(), 1);
    }

    #[test]
    fn compose_projects_are_busy_while_queued() {
        let project = ComposeProject { name: Some("shop".into()), ..ComposeProject::default() };
        let mut plugin = DockerPlugin::default();
        // No snapshot, so no socket: the action waits in the queue.
        plugin.enqueue(Action::Compose { project: Box::new(project), action: model::ComposeAction::Up });
        assert_eq!(plugin.busy_projects(), ["shop"]);
        assert!(plugin.task.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn polls_the_daemon_and_runs_actions() {
        let (socket, seen) = fetch::tests::fake_daemon("plugin");
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::default();
        let mut plugin = DockerPlugin::default();
        let mut settle = |plugin: &mut DockerPlugin, done: &dyn Fn(&DockerPlugin) -> bool| {
            for _ in 0..400 {
                let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
                cx.set_setting(SOCKET_PATH, socket.as_str());
                plugin.update(&mut cx);
                if done(plugin) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("plugin did not settle");
        };
        settle(&mut plugin, &|p| p.snapshot.is_some());
        assert_eq!(plugin.snapshot.as_ref().unwrap().containers[0].name, "web");

        let c = plugin.snapshot.as_ref().unwrap().containers[0].clone();
        plugin.enqueue(Action::Container { id: c.id.clone(), name: c.name, op: fetch::ContainerOp::Restart });
        settle(&mut plugin, &|p| p.running.is_none() && p.queue.is_empty());
        assert_eq!(plugin.last_error, None);
        assert!(seen.lock().unwrap().iter().any(|l| l == "POST /v1.43/containers/aaaabbbbcccc/restart HTTP/1.1"));

        plugin.enqueue(Action::Container { id: "bad".into(), name: "bad".into(), op: fetch::ContainerOp::Start });
        settle(&mut plugin, &|p| p.running.is_none() && p.queue.is_empty());
        assert_eq!(plugin.last_error.as_deref(), Some("Start bad: No such container: bad"));
        let _ = std::fs::remove_file(socket);
    }
}
