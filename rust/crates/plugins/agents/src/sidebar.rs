//! The Agents sidebar tab (Swift's `AgentsPlugin+Sidebar`), the one agents
//! panel under the robot icon: every agent in every window with its state
//! and project (or an empty state that starts one), the agent CLIs found on
//! the machine, the linked worktrees of the terminal's project and the
//! config files agents read there.
//!
//! The crew comes from the shared state the other windows use. Config and
//! worktrees come from a background [`scan`](crate::scan::scan), keyed by
//! the terminal's folder, so drawing never touches the disk or git.

use std::collections::HashMap;
use std::time::Duration;

use boo_plugin::egui::Ui;
use boo_plugin::poll::{waker, Poller};
use boo_plugin::style::{Icon, Space};
use boo_plugin::{ui, PluginContext};

use crate::model::{crew_summary, AgentRow};
use crate::scan::{scan, tilde, Scan};
use crate::state::{Need, Shared};
use crate::widgets::{agent_row, empty_state};
use crate::{show_review, show_timeline, NEW_TASK_WINDOW, ORCHESTRATOR_WINDOW};

/// How often the folder is scanned again while the panel shows.
const SCAN_EVERY: Duration = Duration::from_secs(10);

/// What a row asked for this frame; carried out after drawing.
enum Intent {
    Jump(String),
    Timeline(String),
    Review(String),
    NewTask,
    Orchestrator,
    Start(&'static str),
    OpenWorktree(String),
    OpenFile(String),
    Reveal(String),
    Copy(String),
}

/// The panel's state: the scan of the terminal's folder.
pub struct Sidebar {
    shared: Shared,
    scan: Poller<Scan>,
}

impl Sidebar {
    pub fn new(shared: Shared) -> Self {
        Sidebar { shared, scan: Poller::new(SCAN_EVERY) }
    }

    /// The headline with the crew count, and its actions: a new task (once
    /// the empty state with its own button is gone) and the Agents window.
    pub fn header(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        let mut intent = None;
        let rows = self.shared.borrow().rows();
        let summary = crew_summary(&rows);
        ui::Header::new("Agents").context(&summary, Some("Agents in every window")).show(ui, cx.theme, |actions| {
            if !rows.is_empty() && actions.button(Icon::Plus, "New agent task\u{2026}").clicked() {
                intent = Some(Intent::NewTask);
            }
            if actions.button(Icon::Users, "Open the Agents window").clicked() {
                intent = Some(Intent::Orchestrator);
            }
        });
        if let Some(intent) = intent {
            self.run(intent, cx);
        }
    }

    pub fn body(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        let theme = cx.theme;
        let home = crate::fetch::home();
        self.shared.borrow_mut().refresh(cx.host, Need { inbox: true, events: false, layout: true });
        let cwd = cx.terminal.local_cwd.clone();
        let wake = waker(ui.ctx());
        let scan_home = home.clone();
        self.scan.poll(&cwd, Some(wake), move |cwd| scan(&cwd, scan_home.as_deref()));

        let (rows, workspaces) = {
            let shared = self.shared.borrow();
            let workspaces: HashMap<String, String> =
                shared.tabs.iter().map(|tab| (tab.tab_id.clone(), tab.workspace_id.clone())).collect();
            (shared.rows(), workspaces)
        };
        let mut intent = None;
        let found = self.scan.value();

        if rows.is_empty() {
            if empty_state(ui, theme, "No agents are running") {
                intent = Some(Intent::NewTask);
            }
        } else {
            ui.add_space(Space::XS);
            ui::rows(ui, |ui| {
                for row in &rows {
                    if let Some(picked) = crew_row(ui, cx, row, workspaces.get(&row.item.tab_id).map(String::as_str)) {
                        intent = Some(picked);
                    }
                }
            });
        }

        let installed = found.map(|scan| scan.installed.as_slice()).unwrap_or_default();
        if installed.iter().any(|kind| kind.binary().is_some()) {
            ui::section(ui, theme, "Start");
        }
        ui::rows(ui, |ui| {
            for kind in installed {
                let Some(binary) = kind.binary() else { continue };
                let label = format!("Start {}", kind.short_name());
                if ui::row(ui, theme, Icon::Play, &label, "here", false).clicked() {
                    intent = Some(Intent::Start(binary));
                }
            }
        });

        match found {
            None if self.scan.loading() => ui::loading(ui, theme, "Scanning\u{2026}"),
            None => {}
            Some(scan) => {
                if !scan.worktrees.is_empty() {
                    ui::section(ui, theme, "Worktrees");
                    ui::rows(ui, |ui| {
                        for tree in &scan.worktrees {
                            let response = ui::row(ui, theme, Icon::GitBranch, tree.name(), &tree.branch, false)
                                .on_hover_text(tilde(&tree.path, home.as_deref()));
                            if response.clicked() {
                                intent = Some(Intent::OpenWorktree(tree.path.clone()));
                            }
                            response.context_menu(|ui| {
                                if ui.button("Open in New Tab").clicked() {
                                    intent = Some(Intent::OpenWorktree(tree.path.clone()));
                                    ui.close();
                                }
                                if ui.button("Reveal in Finder").clicked() {
                                    intent = Some(Intent::Reveal(tree.path.clone()));
                                    ui.close();
                                }
                                if ui.button("Copy Path").clicked() {
                                    intent = Some(Intent::Copy(tree.path.clone()));
                                    ui.close();
                                }
                            });
                        }
                    });
                }
                ui::section(ui, theme, "Config");
                if scan.config.is_empty() {
                    ui::empty(ui, theme, "No agent config in this project");
                }
                ui::rows(ui, |ui| {
                    for file in &scan.config {
                        let response = ui::row(ui, theme, file.icon, &file.name, file.scope.label(), false)
                            .on_hover_text(tilde(&file.path, home.as_deref()));
                        if response.clicked() {
                            intent = Some(Intent::OpenFile(file.path.clone()));
                        }
                        response.context_menu(|ui| {
                            if ui.button("Reveal in Finder").clicked() {
                                intent = Some(Intent::Reveal(file.path.clone()));
                                ui.close();
                            }
                            if ui.button("Copy Path").clicked() {
                                intent = Some(Intent::Copy(file.path.clone()));
                                ui.close();
                            }
                        });
                    }
                });
            }
        }
        ui.add_space(Space::MD);

        if let Some(intent) = intent {
            self.run(intent, cx);
        }
    }

    fn run(&mut self, intent: Intent, cx: &mut PluginContext) {
        match intent {
            Intent::Jump(tab) => {
                if let Err(error) = self.shared.borrow_mut().jump(cx.host, Some(&tab)) {
                    cx.host.toast(&error);
                }
            }
            Intent::Timeline(tab) => show_timeline(&self.shared, cx, &tab),
            Intent::Review(workspace) => show_review(&self.shared, cx, &workspace),
            Intent::NewTask => cx.host.open_window(NEW_TASK_WINDOW),
            Intent::Orchestrator => cx.host.open_window(ORCHESTRATOR_WINDOW),
            Intent::Start(binary) => {
                let cwd = cx.terminal.local_cwd.clone();
                cx.host.new_tab(Some(&cwd), Some(binary));
            }
            Intent::OpenWorktree(path) => cx.host.new_tab(Some(&path), None),
            Intent::OpenFile(path) => cx.host.open_file(&path),
            Intent::Reveal(path) => cx.host.reveal(&path),
            Intent::Copy(path) => cx.host.copy(&path),
        }
    }
}

/// One agent: name, handle, state badge, project; a click jumps to it.
fn crew_row(ui: &mut Ui, cx: &PluginContext, row: &AgentRow, workspace: Option<&str>) -> Option<Intent> {
    let item = &row.item;
    let response = agent_row(ui, cx.theme, row).on_hover_text(item.summary(false));
    let mut intent = response.clicked().then(|| Intent::Jump(item.tab_id.clone()));
    response.context_menu(|ui| {
        if ui.button("Jump to Tab").clicked() {
            intent = Some(Intent::Jump(item.tab_id.clone()));
            ui.close();
        }
        if ui.button("Timeline").clicked() {
            intent = Some(Intent::Timeline(item.tab_id.clone()));
            ui.close();
        }
        if let Some(workspace) = workspace {
            if ui.button("Review Task").clicked() {
                intent = Some(Intent::Review(workspace.to_string()));
                ui.close();
            }
        }
    });
    intent
}
