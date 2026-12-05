//! Tasks: the package.json scripts, make targets, just recipes and cargo /
//! SwiftPM commands of the focused terminal's project (Swift's
//! `TasksPlugin`). The scan runs off the UI thread; a click runs the task in
//! a new tab and the panel shows how its last run ended.

pub mod runs;
pub mod scan;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use boo_plugin::egui::{self, Sense, Shape, Ui};
use boo_plugin::poll::Waker;
use boo_plugin::serde_json::{json, Value};
use boo_plugin::style::{paint_icon, Icon, IconSize, Radius, Space, Type};
use boo_plugin::{ui, Id, Manifest, Plugin, PluginContext, PluginEvent, Poller, Registry, Theme};

use runs::{format_duration, RunStore};
use scan::{ProjectTask, TaskGroup};

pub const ID: &str = "tasks";
/// How often the panel rescans the folder on its own.
const RESCAN_EVERY: Duration = Duration::from_secs(30);

/// Adds the plugin to `registry`.
pub fn register(registry: &mut Registry) {
    let home = home_dir();
    let file = PathBuf::from(&home).join(".boo").join("task-runs.json");
    registry.add_plugin(TasksPlugin::new(Some(file), home));
}

fn home_dir() -> String {
    std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default()
}

pub struct TasksPlugin {
    run_file: Option<PathBuf>,
    home: String,
    store: Option<RunStore>,
    scan: Poller<Vec<TaskGroup>>,
    waker: Option<Waker>,
    /// Tabs opened for a run, to the run's key.
    tab_runs: HashMap<Id, String>,
    /// The last known working directory of each tab.
    tab_cwds: HashMap<Id, String>,
    /// Tabs in an ssh, mosh or container session.
    remote_tabs: HashSet<Id>,
}

impl TasksPlugin {
    pub fn new(run_file: Option<PathBuf>, home: String) -> Self {
        Self {
            run_file,
            home,
            store: None,
            scan: Poller::new(RESCAN_EVERY),
            waker: None,
            tab_runs: HashMap::new(),
            tab_cwds: HashMap::new(),
            remote_tabs: HashSet::new(),
        }
    }

    fn store(&mut self) -> &mut RunStore {
        let file = &self.run_file;
        self.store.get_or_insert_with(|| RunStore::open(file.clone()))
    }

    /// The folder scanned: empty for a remote terminal.
    fn scan_cwd(cx: &PluginContext) -> String {
        if cx.terminal.is_remote() {
            String::new()
        } else {
            cx.terminal.cwd.clone()
        }
    }

    pub fn groups(&self) -> Option<&Vec<TaskGroup>> {
        self.scan.value()
    }

    /// Records the start and opens a terminal tab in `root` running it.
    pub fn run(&mut self, task: &ProjectTask, root: &str, cx: &mut PluginContext) {
        let key = self.store().start(task, root, runs::now());
        let reply = cx.host.control("new_tab", json!({ "cwd": root, "command": task.command }));
        if let Some(tab) = reply.get("tab_id").and_then(Value::as_str).and_then(|s| s.parse::<Id>().ok()) {
            self.tab_runs.insert(tab, key);
            self.tab_cwds.insert(tab, root.to_string());
        }
    }

    /// Types the command into the focused terminal and runs it there.
    pub fn run_here(&mut self, task: &ProjectTask, cx: &mut PluginContext) {
        cx.host.exec(&task.command);
    }

    /// The run key a command in `tab` belongs to: the tab's own run, or the
    /// tab's folder and the command. `reported` is the folder the event
    /// carries; the tracked folder wins, since a command may `cd` while it runs.
    fn key_for(&self, tab: Id, command: &str, reported: &str, cx: &PluginContext) -> Option<String> {
        if self.remote_tabs.contains(&tab) {
            return None;
        }
        if let Some(key) = self.tab_runs.get(&tab) {
            if key.ends_with(&format!("\0{}", command.trim())) {
                return Some(key.clone());
            }
        }
        let cwd =
            self.tab_cwds.get(&tab).cloned().or_else(|| (!reported.is_empty()).then(|| reported.to_string())).or_else(
                || (cx.terminal.tab == Some(tab) && !cx.terminal.is_remote()).then(|| cx.terminal.cwd.clone()),
            )?;
        Some(runs::key(&cwd, command, &self.home))
    }

    fn draw_group(&mut self, ui: &mut Ui, theme: &Theme, group: &TaskGroup, show_header: bool) -> Option<Action> {
        if show_header {
            let name = group.root.rsplit('/').find(|s| !s.is_empty()).unwrap_or(&group.root);
            ui.add_space(Space::SM);
            ui.label(Type::BodyStrong.rich(name).color(theme.foreground));
        }
        let store = self.store();
        let rows: Vec<(ProjectTask, Option<runs::TaskRun>, bool)> = store
            .ordered(group)
            .into_iter()
            .map(|t| (t.clone(), store.last_run(t, &group.root).cloned(), store.is_running(t, &group.root)))
            .collect();
        let mut action = None;
        for (task, run, running) in rows {
            let response = task_row(ui, theme, &task, run.as_ref(), running);
            if response.clicked() {
                action = Some(Action::Run(task.clone(), group.root.clone()));
            }
            response.context_menu(|ui| {
                if ui.button("Run in New Tab").clicked() {
                    action = Some(Action::Run(task.clone(), group.root.clone()));
                }
                if ui.button("Run in Current Terminal").clicked() {
                    action = Some(Action::RunHere(task.clone()));
                }
                ui.separator();
                if ui.button("Copy Command").clicked() {
                    action = Some(Action::Copy(task.command.clone()));
                }
            });
        }
        action
    }
}

enum Action {
    Run(ProjectTask, String),
    RunHere(ProjectTask),
    Copy(String),
}

impl Plugin for TasksPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Tasks", "play.square.stack")
            .description("Run package.json scripts, make, just, cargo and swift tasks")
            .order(70)
    }

    fn deactivate(&mut self) {
        self.scan.reset();
        self.store = None;
    }

    fn update(&mut self, cx: &mut PluginContext) {
        let cwd = Self::scan_cwd(cx);
        if let Some(tab) = cx.terminal.tab {
            if !cx.terminal.is_remote() && !cwd.is_empty() {
                self.tab_cwds.insert(tab, cwd.clone());
            }
        }
        let home = self.home.clone();
        self.scan.poll(&cwd, self.waker.clone(), move |cwd| {
            let root = scan::repo_root(&cwd);
            scan::groups(&cwd, root.as_deref(), &home)
        });
    }

    fn on_event(&mut self, event: &PluginEvent, cx: &mut PluginContext) {
        match event {
            PluginEvent::CwdChanged { tab, cwd } => {
                self.tab_cwds.insert(*tab, cwd.clone());
            }
            PluginEvent::RemoteSessionChanged { tab, session } => {
                if session.is_some() {
                    self.remote_tabs.insert(*tab);
                } else {
                    self.remote_tabs.remove(tab);
                }
            }
            PluginEvent::TerminalClosed { tab } => {
                self.tab_runs.remove(tab);
                self.tab_cwds.remove(tab);
                self.remote_tabs.remove(tab);
            }
            PluginEvent::CommandStarted { tab, command } => {
                if let Some(key) = self.key_for(*tab, command, "", cx) {
                    self.store().mark_running(&key);
                }
            }
            PluginEvent::CommandEnded { tab, command, exit_code, seconds, cwd } => {
                if let Some(key) = self.key_for(*tab, command, cwd, cx) {
                    self.store().finished(&key, *exit_code, *seconds, runs::now());
                }
            }
            _ => {}
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        if self.waker.is_none() {
            self.waker = Some(boo_plugin::poll::waker(ui.ctx()));
        }
        let theme = cx.theme;
        ui.horizontal(|ui| {
            ui::section(ui, theme, "Tasks");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::tool_button(ui, Icon::RefreshCw, "Rescan tasks").clicked() {
                    self.scan.refresh();
                }
            });
        });
        let cwd = Self::scan_cwd(cx);
        let groups = self.scan.value().cloned().unwrap_or_default();
        if groups.is_empty() {
            ui.add_space(Space::XL);
            ui.vertical_centered(|ui| {
                if self.scan.loading() {
                    ui::empty(ui, theme, "Scanning…");
                    return;
                }
                ui::empty(ui, theme, if cwd.is_empty() { "Tasks run in local terminals" } else { "No tasks found" });
                ui.label(
                    Type::Caption
                        .rich("package.json, Makefile, justfile, Cargo.toml, Package.swift")
                        .color(theme.muted),
                );
            });
            return;
        }
        let mut action = None;
        for group in &groups {
            if let Some(a) = self.draw_group(ui, theme, group, groups.len() > 1) {
                action = Some(a);
            }
        }
        match action {
            Some(Action::Run(task, root)) => self.run(&task, &root, cx),
            Some(Action::RunHere(task)) => self.run_here(&task, cx),
            Some(Action::Copy(command)) => cx.host.copy(&command),
            None => {}
        }
    }
}

/// One task: tool badge, name, detail and the last run's status; a ▶ on
/// hover.
fn task_row(
    ui: &mut Ui,
    theme: &Theme,
    task: &ProjectTask,
    run: Option<&runs::TaskRun>,
    running: bool,
) -> egui::Response {
    let background = ui.painter().add(Shape::Noop);
    let width = ui.available_width();
    let status_width = 64.0;
    let inner = ui.horizontal(|ui| {
        ui.add_space(Space::SM);
        let (badge, _) = ui.allocate_exact_size(egui::vec2(34.0, 16.0), Sense::hover());
        ui.painter().with_clip_rect(badge).text(
            badge.left_center(),
            egui::Align2::LEFT_CENTER,
            &task.tool,
            Type::MonoCaption.font(),
            theme.muted,
        );
        ui.vertical(|ui| {
            ui.set_max_width((width - 34.0 - 12.0 - status_width).max(40.0));
            ui.add_space(Space::XXS);
            ui.add(egui::Label::new(Type::Body.rich(task.name.as_str()).color(theme.foreground)).truncate());
            if !task.detail.is_empty() {
                ui.add(egui::Label::new(Type::MonoCaption.rich(task.detail.as_str()).color(theme.muted)).truncate());
            }
            ui.add_space(Space::XXS);
        });
    });
    let mut rect = inner.response.rect;
    rect.set_width(width);
    let response = ui.interact(rect, ui.make_persistent_id(("task", task.id(), &task.command)), Sense::click());
    let painter = ui.painter();
    let right = egui::pos2(rect.right() - 8.0, rect.center().y);
    // Icons are painted centred: shift by half their size to keep them right-aligned.
    let icon_at = |x: f32| egui::pos2(x - IconSize::INLINE / 2.0, right.y);
    if response.hovered() {
        painter.set(background, Shape::rect_filled(rect, Radius::SM, theme.highlight));
        paint_icon(painter, icon_at(right.x), Icon::Play, IconSize::INLINE, theme.accent);
    } else if running {
        paint_icon(painter, icon_at(right.x), Icon::Loader, IconSize::INLINE, theme.accent);
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    } else if let Some(run) = run.filter(|r| r.duration.is_some()) {
        let (icon, color, text) = if run.failed() {
            (Icon::X, theme.red, format!("exit {}", run.exit_code.unwrap_or(0)))
        } else {
            (Icon::Check, theme.green, format_duration(run.duration.unwrap_or(0.0)))
        };
        let galley = painter.layout_no_wrap(text, Type::MonoCaption.font(), theme.muted);
        let text_pos = egui::pos2(right.x - galley.size().x, right.y - galley.size().y / 2.0);
        painter.galley(text_pos, galley, theme.muted);
        paint_icon(painter, icon_at(text_pos.x - Space::XS), icon, IconSize::INLINE, color);
    }
    response.on_hover_text(&task.command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, TerminalContext};
    use std::fs;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-tasks-plugin-{}", Id::new()));
        fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn task() -> ProjectTask {
        ProjectTask { tool: "make".into(), name: "build".into(), command: "make build".into(), detail: String::new() }
    }

    #[test]
    fn manifest_matches_swift() {
        let m = TasksPlugin::new(None, String::new()).manifest();
        assert_eq!(m.id, "tasks");
        assert_eq!(m.name, "Tasks");
        assert!(m.default_enabled);
    }

    #[test]
    fn run_opens_tab_and_tracks_its_end() {
        let dir = temp_dir();
        let file = dir.join("task-runs.json");
        let mut plugin = TasksPlugin::new(Some(file.clone()), dir.to_string_lossy().into_owned());
        let terminal = TerminalContext::local("/elsewhere");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let tab = Id::new();
        let mut reply = boo_plugin::serde_json::Map::new();
        reply.insert("ok".into(), Value::Bool(true));
        reply.insert("tab_id".into(), Value::from(tab.to_string()));
        host.replies.insert("new_tab".into(), reply);
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);

        plugin.run(&task(), "/proj", &mut cx);
        assert!(plugin.store().is_running(&task(), "/proj"));
        let end = PluginEvent::CommandEnded {
            tab,
            command: "make build".into(),
            exit_code: Some(0),
            seconds: 3.0,
            cwd: String::new(),
        };
        plugin.on_event(&end, &mut cx);
        assert!(!plugin.store().is_running(&task(), "/proj"));
        assert_eq!(plugin.store().last_run(&task(), "/proj").unwrap().duration, Some(3.0));
        assert_eq!(host.calls_to("control new_tab"), vec![r#"control new_tab {"cwd":"/proj","command":"make build"}"#]);
        assert!(fs::read_to_string(file).unwrap().contains("\"exitCode\":0"));
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn typed_command_in_known_folder_updates_run() {
        let mut plugin = TasksPlugin::new(None, String::new());
        let terminal = TerminalContext::local("/proj");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.run(&task(), "/proj", &mut cx);
        let tab = terminal.tab.unwrap();
        plugin.on_event(&PluginEvent::CommandStarted { tab, command: "make build".into() }, &mut cx);
        let end = PluginEvent::CommandEnded {
            tab,
            command: "make build ".into(),
            exit_code: Some(2),
            seconds: 1.0,
            cwd: String::new(),
        };
        plugin.on_event(&end, &mut cx);
        assert!(plugin.store().last_run(&task(), "/proj").unwrap().failed());

        // Remote tabs never match.
        let remote = Id::new();
        let session = Some(boo_core::remote::RemoteSessionType::Mosh { host: "h".into() });
        plugin.on_event(&PluginEvent::RemoteSessionChanged { tab: remote, session }, &mut cx);
        assert_eq!(plugin.key_for(remote, "make build", "/proj", &cx), None);

        // A background tab with no tracked folder uses the folder the event reports.
        let other = Id::new();
        assert_eq!(plugin.key_for(other, "make build", "", &cx), None);
        assert_eq!(plugin.key_for(other, "make build", "/proj", &cx), Some(runs::key("/proj", "make build", "")));
    }

    #[test]
    fn run_here_types_command() {
        let mut plugin = TasksPlugin::new(None, String::new());
        let terminal = TerminalContext::local("/proj");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.run_here(&task(), &mut cx);
        assert_eq!(host.calls_to("control send_text"), vec![r#"control send_text {"text":"make build\r"}"#]);
    }

    #[test]
    fn scans_off_thread() {
        let dir = temp_dir();
        fs::write(dir.join("Makefile"), "build:\n").unwrap();
        let mut plugin = TasksPlugin::new(None, dir.to_string_lossy().into_owned());
        let terminal = TerminalContext::local(dir.to_string_lossy());
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        for _ in 0..200 {
            let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
            plugin.update(&mut cx);
            if plugin.groups().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let groups = plugin.groups().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].tasks[0].command, "make build");
        fs::remove_dir_all(dir).ok();
    }
}
