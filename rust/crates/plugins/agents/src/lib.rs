//! Agent features: the inbox status item, the task review, per-agent
//! timelines and the orchestrator overview of every agent in every window.
//!
//! Layers: [`model`] parses control replies and formats what the views draw
//! (pure, tested); [`state`] reads the backend through `Host::control` at
//! most once per interval; [`fetch`] runs git and transcript reads off the UI
//! thread; the window modules are thin egui views over both.

pub mod fetch;
pub mod model;
mod new_task;
mod orchestrator;
mod review;
pub mod state;
mod timeline;
mod widgets;

use boo_plugin::style::Icon;
use boo_plugin::{Command, Manifest, Plugin, PluginContext, Registry, StatusItem};

use crate::state::{Agents, Need, Shared};

pub const ID: &str = "agents";
/// Opens the orchestrator, which doubles as the inbox.
pub const INBOX: &str = "agents.inbox";
pub const JUMP_NEXT: &str = "agents.jumpNext";
pub const REVIEW_WINDOW: &str = "agents.review";
pub const TIMELINE_WINDOW: &str = "agents.timeline";
pub const ORCHESTRATOR_WINDOW: &str = "agents.orchestrator";
/// New Agent Task… (File menu).
pub const NEW_TASK_WINDOW: &str = "agents.newTask";
/// Review Changes… (File menu): the review of the active workspace's task.
pub const REVIEW_CHANGES: &str = "agents.reviewChanges";
/// Send to Agent (Terminal menu): the selection, or the last command's
/// output, pasted into the nearest coding agent's prompt.
pub const SEND_TO_AGENT: &str = "agents.sendToAgent";
/// Send to Agent's shortcut, as in Swift (Cmd+Opt+Return).
pub const SEND_TO_AGENT_SHORTCUT: &str = "Primary+Alt+Enter";

pub fn register(registry: &mut Registry) {
    let shared = Agents::shared();
    registry.add_plugin(AgentsPlugin { shared: shared.clone() });
    registry.add_window(review::ReviewWindow::new(shared.clone()));
    registry.add_window(timeline::TimelineWindow::new(shared.clone()));
    registry.add_window(orchestrator::OrchestratorWindow::new(shared));
    registry.add_window(new_task::NewTaskWindow::new());
}

/// The inbox status item and the agent commands.
pub struct AgentsPlugin {
    shared: Shared,
}

impl AgentsPlugin {
    pub fn new(shared: Shared) -> Self {
        AgentsPlugin { shared }
    }
}

impl Plugin for AgentsPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Agents", "cpu")
            .description("Agent inbox, task review, timelines and an overview of every agent")
            .no_sidebar()
    }

    fn update(&mut self, cx: &mut PluginContext) {
        self.shared.borrow_mut().refresh(cx.host, Need { inbox: true, events: true, layout: false });
    }

    fn status(&mut self, _cx: &mut PluginContext) -> Vec<StatusItem> {
        let agents = self.shared.borrow();
        let Some(inbox) = agents.inbox() else { return Vec::new() };
        let Some((label, _tone)) = inbox.status_label() else { return Vec::new() };
        vec![StatusItem::new(format!("{} {label}", Icon::Circle))
            .tooltip("Agents \u{2014} click to open the inbox")
            .right()
            .order(61)
            .highlight(inbox.attention > 0)
            .on_click(INBOX)]
    }

    fn commands(&self) -> Vec<Command> {
        vec![
            Command::new(INBOX, "Agents: Show Inbox"),
            Command::new(JUMP_NEXT, "Agents: Jump to Next Waiting Agent"),
            Command::new(REVIEW_CHANGES, "Agents: Review Changes\u{2026}").menu("File"),
            Command::new(SEND_TO_AGENT, "Send to Agent").menu("Terminal").shortcut(SEND_TO_AGENT_SHORTCUT),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        match id {
            INBOX => cx.host.open_window(ORCHESTRATOR_WINDOW),
            JUMP_NEXT => {
                if let Err(error) = self.shared.borrow_mut().jump(cx.host, None) {
                    cx.host.notify("Agents", &error);
                }
            }
            REVIEW_CHANGES => match cx.terminal.workspace_id {
                Some(workspace) => show_review(&self.shared, cx, &workspace.to_string()),
                None => cx.host.toast("No workspace to review"),
            },
            SEND_TO_AGENT => send_to_agent(cx),
            _ => return false,
        }
        true
    }
}

/// Send to Agent: the selection, or the last command's output, typed into
/// the prompt of the nearest coding agent (Swift's `sendToAgent`).
fn send_to_agent(cx: &mut PluginContext) {
    let Some(tab) = cx.terminal.tab else { return };
    let Some(capture) = cx.host.capture(tab) else {
        cx.host.toast("Nothing to send: select text or run a command first");
        return;
    };
    let reply = cx.host.control(HANDOFF, capture.handoff_args(Some(tab), &cx.terminal.cwd));
    match model::reply_error(&reply) {
        Some(error) => cx.host.toast(&error),
        None => {
            let to = reply.get("to").and_then(boo_plugin::serde_json::Value::as_str).unwrap_or("the agent");
            cx.host.toast(&format!("Sent to {to}"));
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
        assert!(host.calls.iter().any(|call| call == "open_window agents.orchestrator"));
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
        assert_eq!(registry.window_ids(), [REVIEW_WINDOW, TIMELINE_WINDOW, ORCHESTRATOR_WINDOW, NEW_TASK_WINDOW]);
        assert_eq!(registry.manifests()[0].id, ID);
    }
}
