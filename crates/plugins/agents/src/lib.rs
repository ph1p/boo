//! Agent features: the inbox status item, the task review, per-agent
//! timelines and the sidebar list of every agent in every window.
//!
//! Layers: [`model`] parses control replies and formats what the views draw
//! (pure, tested); [`state`] reads the backend through `Host::control` at
//! most once per interval; [`fetch`] runs git and transcript reads off the UI
//! thread; the window modules are thin egui views over both.

pub mod agent_edit;
pub mod crew_edit;
pub mod fetch;
mod marks;
pub mod model;
mod new_task;
mod review;
pub mod scan;
mod sidebar;
pub mod state;
mod timeline;
mod widgets;

use std::time::Duration;

use boo_plugin::poll::{Task, Waker};
use boo_plugin::style::Icon;
use boo_plugin::{Command, IslandSpec, Manifest, Plugin, PluginContext, Poller, Registry, StatusItem};

use crate::state::{Agents, Need, Shared};

pub const ID: &str = "agents";
/// Shows the Agents sidebar panel: every agent in every window.
pub const INBOX: &str = "agents.inbox";
/// Opens the timeline of the agent in the active tab (the status item's click).
pub const SHOW_TIMELINE: &str = "agents.showTimeline";
pub const JUMP_NEXT: &str = "agents.jumpNext";
pub const REVIEW_WINDOW: &str = "agents.review";
pub const TIMELINE_WINDOW: &str = "agents.timeline";
/// New Agent Task… (File menu).
pub const NEW_TASK_WINDOW: &str = "agents.newTask";
/// New Agent… / Edit Agent…: the form over one agent file.
pub const AGENT_EDIT_WINDOW: &str = "agents.agentEdit";
/// New Crew… / Edit Crew…: the form over one crew file.
pub const CREW_EDIT_WINDOW: &str = "agents.crewEdit";
/// Run by the Delete Crew? dialog on yes: trashes `Shared.crew_delete`.
pub(crate) const DELETE_CREW: &str = "agents.deleteCrew";
/// Review Changes… (File menu): the review of the active workspace's task.
pub const REVIEW_CHANGES: &str = "agents.reviewChanges";
/// Send to Agent (Terminal menu): the selection, or the last command's
/// output, pasted into the nearest coding agent's prompt.
pub const SEND_TO_AGENT: &str = "agents.sendToAgent";
/// Send to Agent's shortcut, as in Swift (Cmd+Opt+Return).
pub const SEND_TO_AGENT_SHORTCUT: &str = "Primary+Alt+Enter";
/// How often the status item recounts the agent's changed files.
const CHANGED_EVERY: Duration = Duration::from_secs(5);

pub fn register(registry: &mut Registry) {
    let shared = Agents::shared();
    registry.add_plugin(AgentsPlugin::new(shared.clone()));
    registry.add_window(review::ReviewWindow::new(shared.clone()));
    registry.add_window(timeline::TimelineWindow::new(shared.clone()));
    registry.add_window(new_task::NewTaskWindow::new(shared.clone()));
    registry.add_window(agent_edit::AgentEditWindow::new(shared.clone()));
    registry.add_window(crew_edit::CrewEditWindow::new(shared.clone()));
}

/// The inbox status item and the agent commands.
pub struct AgentsPlugin {
    shared: Shared,
    sidebar: sidebar::Sidebar,
    /// Files changed in the work tree of the tab's agent, by git root.
    changed: Poller<usize>,
    /// The crew being moved to the trash, off the UI thread.
    deleting: Option<(String, Task<Result<(), String>>)>,
    /// Repaints when `deleting` is done; set by the sidebar.
    waker: Option<Waker>,
}

impl AgentsPlugin {
    pub fn new(shared: Shared) -> Self {
        AgentsPlugin {
            sidebar: sidebar::Sidebar::new(shared.clone()),
            shared,
            changed: Poller::new(CHANGED_EVERY),
            deleting: None,
            waker: None,
        }
    }

    /// Trashes the crew file the Delete Crew? dialog asked about.
    fn delete_crew(&mut self) {
        let Some(path) = self.shared.borrow_mut().crew_delete.take() else { return };
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let job = path.display().to_string();
        self.deleting = Some((name, Task::spawn(self.waker.clone(), move || boo_plugin::process::trash(&job))));
    }
}

impl Plugin for AgentsPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Agents", "bot").description("Agent inbox, task review and timelines")
    }

    fn update(&mut self, cx: &mut PluginContext) {
        self.shared.borrow_mut().refresh(cx.host, Need { inbox: true, events: true, layout: false });
        if let Some((name, task)) = &mut self.deleting {
            let Some(result) = task.take() else { return };
            match result {
                Ok(()) => {
                    self.shared.borrow_mut().catalog_rev += 1;
                    cx.host.toast_kind(&format!("Deleted {name}"), boo_plugin::ToastKind::Success);
                }
                Err(error) => cx.host.toast_kind(&error, boo_plugin::ToastKind::Error),
            }
            self.deleting = None;
        }
    }

    fn sidebar_header(&mut self, ui: &mut boo_plugin::egui::Ui, cx: &mut PluginContext) {
        self.sidebar.header(ui, cx);
    }

    fn sidebar(&mut self, ui: &mut boo_plugin::egui::Ui, cx: &mut PluginContext) {
        self.waker.get_or_insert_with(|| boo_plugin::poll::waker(ui.ctx()));
        self.sidebar.body(ui, cx);
    }

    fn islands(&self) -> Vec<IslandSpec> {
        sidebar::Part::ALL.into_iter().map(|part| IslandSpec::new(part.id(), part.title()).icon(part.icon())).collect()
    }

    fn island(&mut self, id: &str, ui: &mut boo_plugin::egui::Ui, cx: &mut PluginContext) {
        self.waker.get_or_insert_with(|| boo_plugin::poll::waker(ui.ctx()));
        if let Some(part) = sidebar::Part::from_id(id) {
            self.sidebar.island(part, ui, cx);
        }
    }

    fn sidebar_title(&self, cx: &PluginContext) -> Option<String> {
        let agents = self.shared.borrow();
        let item = running_here(&agents, cx)?;
        Some(scan::title_text(&item.name(), widgets::now() - item.started_at))
    }

    fn status(&mut self, cx: &mut PluginContext) -> Vec<StatusItem> {
        let agents = self.shared.borrow();
        let mut items = Vec::new();
        if let Some(item) = running_here(&agents, cx) {
            let files = match &cx.terminal.git_root {
                Some(root) => {
                    self.changed.poll(root, None, |root| fetch::changed_files(&root));
                    self.changed.value().copied().unwrap_or(0)
                }
                None => 0,
            };
            let text = scan::status_text(&item.name(), files, widgets::now() - item.started_at);
            items.push(
                StatusItem::new(format!("{} {text}", Icon::Bot))
                    .named("agent", "Agent in This Tab")
                    .tooltip("The agent in this tab \u{2014} click to open its timeline")
                    .right()
                    .order(60)
                    .on_click(SHOW_TIMELINE),
            );
        }
        let Some(inbox) = agents.inbox() else { return items };
        let Some((label, _tone)) = inbox.status_label() else { return items };
        items.push(
            StatusItem::new(format!("{} {label}", Icon::Circle))
                .named("inbox", "Agent Inbox")
                .tooltip("Agents \u{2014} click to open the inbox")
                .right()
                .order(61)
                .highlight(inbox.attention > 0)
                .on_click(INBOX),
        );
        items
    }

    fn commands(&self) -> Vec<Command> {
        vec![
            Command::new(INBOX, "Agents: Show Inbox"),
            Command::new(JUMP_NEXT, "Agents: Jump to Next Waiting Agent"),
            Command::new(SHOW_TIMELINE, "Agents: Show Timeline of This Tab"),
            Command::new(REVIEW_CHANGES, "Agents: Review Changes\u{2026}").menu("File"),
            Command::new(SEND_TO_AGENT, "Send to Agent").menu("Terminal").shortcut(SEND_TO_AGENT_SHORTCUT),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        match id {
            INBOX => cx.host.show_sidebar_panel(ID),
            SHOW_TIMELINE => match cx.terminal.tab {
                Some(tab) => show_timeline(&self.shared, cx, &tab.to_string()),
                None => cx.host.toast_kind("No tab to show", boo_plugin::ToastKind::Warning),
            },
            JUMP_NEXT => {
                // Bound first: in an `if let` the borrow would last through
                // the body, and a host call there may re-enter the plugin.
                let jumped = self.shared.borrow_mut().jump(cx.host, None);
                if let Err(error) = jumped {
                    cx.host.notify("Agents", &error);
                }
            }
            REVIEW_CHANGES => match cx.terminal.workspace_id {
                Some(workspace) => show_review(&self.shared, cx, &workspace.to_string()),
                None => cx.host.toast_kind("No workspace to review", boo_plugin::ToastKind::Warning),
            },
            SEND_TO_AGENT => send_to_agent(cx),
            DELETE_CREW => self.delete_crew(),
            _ => return false,
        }
        true
    }
}

/// Asks whether to trash the crew file `path`; [`DELETE_CREW`] does it.
fn ask_delete_crew(shared: &Shared, cx: &mut PluginContext, path: std::path::PathBuf) {
    let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let message = format!("Deletes the crew file of {name}. Its agent files stay: other crews may use them.");
    shared.borrow_mut().crew_delete = Some(path);
    cx.host.confirm(boo_plugin::Confirm::new("Delete Crew?", "Delete", DELETE_CREW).message(message).destructive());
}

/// The agent working in the active tab, if any.
fn running_here<'a>(agents: &'a Agents, cx: &PluginContext) -> Option<&'a model::InboxItem> {
    let tab = cx.terminal.tab?.to_string();
    agents.inbox()?.item(&tab).filter(|item| item.state == model::AgentState::Working)
}

/// Send to Agent: the selection, or the last command's output, typed into
/// the prompt of the nearest coding agent.
fn send_to_agent(cx: &mut PluginContext) {
    let Some(tab) = cx.terminal.tab else { return };
    let Some(capture) = cx.host.capture(tab) else {
        cx.host.toast_kind("Nothing to send: select text or run a command first", boo_plugin::ToastKind::Warning);
        return;
    };
    let reply = cx.host.control(HANDOFF, capture.handoff_args(Some(tab), &cx.terminal.cwd));
    match model::reply_error(&reply) {
        Some(error) => cx.host.toast_kind(&error, boo_plugin::ToastKind::Error),
        None => {
            let to = reply.get("to").and_then(boo_plugin::serde_json::Value::as_str).unwrap_or("the agent");
            cx.host.toast_kind(&format!("Sent to {to}"), boo_plugin::ToastKind::Success);
        }
    }
}

/// The control command behind Send to Agent (`boo_app::agents::HANDOFF`).
const HANDOFF: &str = "agent_handoff";

/// Opens the timeline window on `tab_id`.
pub(crate) fn show_timeline(shared: &Shared, cx: &mut PluginContext, tab_id: &str) {
    shared.borrow_mut().timeline_focus = Some(tab_id.to_string());
    cx.host.open_window(TIMELINE_WINDOW);
}

/// Opens the review window on `workspace_id`.
pub(crate) fn show_review(shared: &Shared, cx: &mut PluginContext, workspace_id: &str) {
    shared.borrow_mut().review_focus = Some(workspace_id.to_string());
    cx.host.open_window(REVIEW_WINDOW);
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::{json, Value};
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    fn inbox(attention: bool) -> boo_plugin::serde_json::Map<String, Value> {
        json!({"ok": true, "attention": u64::from(attention), "items": [
            {"tab_id": "A", "agent": "claude", "state": if attention { "needs-input" } else { "working" },
             "attention": attention, "updated_at": 1.0}
        ]})
        .as_object()
        .cloned()
        .unwrap_or_default()
    }

    #[test]
    fn status_item_shows_waiting_agents() {
        let mut plugin = AgentsPlugin::new(Agents::shared());
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        host.replies.insert("agent_inbox".into(), inbox(true));
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.status(&mut cx).is_empty(), "nothing before the first read");
        plugin.update(&mut cx);
        let items = plugin.status(&mut cx);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, format!("{} Claude needs your input", Icon::Circle));
        assert_eq!(items[0].tone, boo_plugin::Tone::Warning);
        assert_eq!(items[0].command.as_deref(), Some(INBOX));
    }

    #[test]
    fn running_agent_in_this_tab_gets_a_title_and_status_item() {
        let mut plugin = AgentsPlugin::new(Agents::shared());
        let tab = boo_plugin::Id::new();
        let mut terminal = TerminalContext::local("/tmp");
        terminal.tab = Some(tab);
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let reply = json!({"ok": true, "attention": 0, "items": [
            {"tab_id": tab.to_string(), "agent": "claude", "state": "working", "updated_at": widgets::now() - 240.0},
            {"tab_id": "other", "agent": "codex", "state": "working", "updated_at": 1.0}
        ]});
        host.replies.insert("agent_inbox".into(), reply.as_object().cloned().unwrap_or_default());
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert_eq!(plugin.sidebar_title(&cx), None, "nothing before the first read");
        plugin.update(&mut cx);
        let title = plugin.sidebar_title(&cx).unwrap_or_default();
        assert!(title.starts_with("Claude \u{00B7} 4m"), "{title}");
        let items = plugin.status(&mut cx);
        assert_eq!(items.len(), 2);
        assert!(items[0].text.contains("Claude \u{00B7} 4m"), "{}", items[0].text);
        assert_eq!(items[0].command.as_deref(), Some(SHOW_TIMELINE));
    }

    #[test]
    fn an_agent_waiting_in_this_tab_is_not_running() {
        let mut plugin = AgentsPlugin::new(Agents::shared());
        let tab = boo_plugin::Id::new();
        let mut terminal = TerminalContext::local("/tmp");
        terminal.tab = Some(tab);
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let reply = json!({"ok": true, "attention": 1, "items": [
            {"tab_id": tab.to_string(), "agent": "claude", "state": "needs-input", "attention": true, "updated_at": 1.0}
        ]});
        host.replies.insert("agent_inbox".into(), reply.as_object().cloned().unwrap_or_default());
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.update(&mut cx);
        assert_eq!(plugin.sidebar_title(&cx), None);
        assert_eq!(plugin.status(&mut cx).len(), 1);
    }

    #[test]
    fn quiet_agents_are_not_highlighted() {
        let mut plugin = AgentsPlugin::new(Agents::shared());
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        host.replies.insert("agent_inbox".into(), inbox(false));
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        plugin.update(&mut cx);
        let items = plugin.status(&mut cx);
        assert_eq!(items[0].text, format!("{} 1 agent", Icon::Circle));
        assert_eq!(items[0].tone, boo_plugin::Tone::Normal);
    }

    #[test]
    fn commands_open_the_inbox_and_jump() {
        let mut plugin = AgentsPlugin::new(Agents::shared());
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.run_command(INBOX, &mut cx));
        assert!(plugin.run_command(JUMP_NEXT, &mut cx));
        assert!(!plugin.run_command("other", &mut cx));
        assert!(host.calls.iter().any(|call| call == "show_sidebar_panel agents"));
        assert!(host.calls.iter().any(|call| call == "control agent_jump {}"));
    }

    #[test]
    fn send_to_agent_hands_the_capture_off() {
        let mut plugin = AgentsPlugin::new(Agents::shared());
        let mut terminal = TerminalContext::local("/w");
        let tab = boo_plugin::Id::new();
        terminal.tab = Some(tab);
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.run_command(SEND_TO_AGENT, &mut cx));
        assert!(host.calls.iter().all(|call| !call.starts_with("control")), "nothing captured, nothing sent");

        host.captured = Some(boo_plugin::Capture::selection("boom"));
        host.replies
            .insert(HANDOFF.into(), json!({"ok": true, "to": "Claude"}).as_object().cloned().unwrap_or_default());
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.run_command(SEND_TO_AGENT, &mut cx));
        let sent =
            host.calls.iter().find(|call| call.starts_with("control agent_handoff")).cloned().unwrap_or_default();
        assert!(sent.contains("\"text\":\"boom\""), "{sent}");
        assert!(sent.contains(&tab.to_string()), "{sent}");
    }

    #[test]
    fn review_changes_opens_the_workspace_review() {
        let shared = Agents::shared();
        let mut plugin = AgentsPlugin::new(shared.clone());
        let mut terminal = TerminalContext::local("/w");
        let workspace = boo_plugin::Id::new();
        terminal.workspace_id = Some(workspace);
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.run_command(REVIEW_CHANGES, &mut cx));
        assert!(host.calls.iter().any(|call| call == "open_window agents.review"));
        assert_eq!(shared.borrow().review_focus.as_deref(), Some(workspace.to_string().as_str()));
    }

    #[test]
    fn registers_plugin_and_windows() {
        let mut registry = Registry::new();
        register(&mut registry);
        assert_eq!(
            registry.window_ids(),
            [REVIEW_WINDOW, TIMELINE_WINDOW, NEW_TASK_WINDOW, AGENT_EDIT_WINDOW, CREW_EDIT_WINDOW]
        );
        assert_eq!(registry.manifests()[0].id, ID);
    }
}
