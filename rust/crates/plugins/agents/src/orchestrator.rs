//! Every agent in every window, grouped by workspace: its state, what it
//! said last, and actions to jump to it, answer it, message it, or open its
//! timeline or task review. It doubles as the inbox the status item opens.

use std::collections::HashMap;

use boo_plugin::egui::{self, Ui};
use boo_plugin::style::{Button, ButtonSize, Icon, Radius, Space, Type};
use boo_plugin::{ui, PluginContext, Window};

use crate::model::{relative_time, AgentRow, AgentState};
use crate::state::{Need, Shared};
use crate::widgets::{badge, dim, dot, feedback, now, state_color};
use crate::{show_review, show_timeline, ORCHESTRATOR_WINDOW};

pub struct OrchestratorWindow {
    shared: Shared,
    /// Unsent messages per tab.
    drafts: HashMap<String, String>,
    result: Option<Result<String, String>>,
}

/// What a row asked for this frame.
enum Action {
    Jump(String),
    Answer(String, bool, f64),
    Send(String),
    Timeline(String),
    Review(String),
}

impl OrchestratorWindow {
    pub fn new(shared: Shared) -> Self {
        OrchestratorWindow { shared, drafts: HashMap::new(), result: None }
    }

    fn row(&mut self, ui: &mut Ui, cx: &PluginContext, row: &AgentRow, workspace_id: Option<&str>) -> Option<Action> {
        let theme = cx.theme;
        let item = &row.item;
        let mut action = None;
        egui::Frame::new()
            .fill(if item.attention { theme.highlight } else { theme.surface })
            .corner_radius(Radius::CONTROL)
            .inner_margin(Space::MD)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    dot(ui, state_color(theme, item.state));
                    ui.label(Type::ControlStrong.rich(item.summary(true)).color(theme.foreground));
                    if let Some(handle) = &item.handle {
                        badge(ui, handle, theme.accent);
                    }
                    if row.owned {
                        badge(ui, "yours", theme.blue);
                    }
                    if let Some(window) = row.window {
                        dim(ui, theme, &format!("window {}", window + 1));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if item.updated_at > 0.0 {
                            dim(ui, theme, &relative_time(now(), item.updated_at));
                        }
                    });
                });
                if let Some(message) = item.message.as_deref().or(item.reply.as_deref()) {
                    ui.add(egui::Label::new(Type::Body.rich(message.trim()).color(theme.text_secondary)).truncate());
                }
                if let Some(title) = &row.title {
                    dim(ui, theme, title);
                }
                ui.horizontal(|ui| {
                    if ui.add(Button::plain("Jump").size(ButtonSize::Sm).tooltip("Show this agent's tab")).clicked() {
                        action = Some(Action::Jump(item.tab_id.clone()));
                    }
                    if item.state == AgentState::NeedsInput {
                        let approve = Button::secondary("Approve")
                            .size(ButtonSize::Sm)
                            .tooltip("Answer the permission prompt with yes");
                        if ui.add(approve).clicked() {
                            action = Some(Action::Answer(item.tab_id.clone(), true, item.updated_at));
                        }
                        if ui.add(Button::destructive("Deny").size(ButtonSize::Sm)).clicked() {
                            action = Some(Action::Answer(item.tab_id.clone(), false, item.updated_at));
                        }
                    }
                    if ui.add(Button::plain("Timeline").size(ButtonSize::Sm)).clicked() {
                        action = Some(Action::Timeline(item.tab_id.clone()));
                    }
                    if let Some(workspace_id) = workspace_id {
                        let review =
                            Button::plain("Review").size(ButtonSize::Sm).tooltip("Review this workspace's task");
                        if ui.add(review).clicked() {
                            action = Some(Action::Review(workspace_id.to_string()));
                        }
                    }
                    let draft = self.drafts.entry(item.tab_id.clone()).or_default();
                    let edit = ui.add(
                        egui::TextEdit::singleline(draft).hint_text("Message the agent").desired_width(f32::INFINITY),
                    );
                    if edit.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        && !draft.trim().is_empty()
                    {
                        action = Some(Action::Send(item.tab_id.clone()));
                    }
                });
            });
        ui.add_space(Space::XS);
        action
    }

    fn run(&mut self, action: Action, cx: &mut PluginContext) {
        let mut shared = self.shared.borrow_mut();
        self.result = match action {
            Action::Jump(tab) => shared.jump(cx.host, Some(&tab)).err().map(Err),
            Action::Answer(tab, approve, updated_at) => Some(
                shared
                    .answer(cx.host, &tab, approve, updated_at)
                    .map(|()| if approve { "Approved." } else { "Denied." }.to_string()),
            ),
            Action::Send(tab) => {
                let text = self.drafts.remove(&tab).unwrap_or_default();
                let sent = shared.send(cx.host, &tab, text.trim());
                if sent.is_err() {
                    self.drafts.insert(tab, text);
                }
                Some(sent.map(|()| "Sent.".to_string()))
            }
            Action::Timeline(tab) => {
                drop(shared);
                show_timeline(&self.shared, cx, &tab);
                None
            }
            Action::Review(workspace) => {
                drop(shared);
                show_review(&self.shared, cx, &workspace);
                None
            }
        };
    }
}

impl Window for OrchestratorWindow {
    fn id(&self) -> &'static str {
        ORCHESTRATOR_WINDOW
    }

    fn title(&self) -> &'static str {
        "Agents"
    }

    fn command_title(&self) -> Option<&'static str> {
        Some("Agents: Show All Agents")
    }

    fn opened(&mut self, _cx: &mut PluginContext) {
        self.shared.borrow_mut().invalidate();
        self.result = None;
    }

    fn show(&mut self, ctx: &egui::Context, open: &mut bool, cx: &mut PluginContext) {
        let (rows, error, workspaces, waiting) = {
            let mut shared = self.shared.borrow_mut();
            shared.refresh(cx.host, Need { inbox: true, layout: true, events: false });
            let error = shared.inbox.as_ref().err().cloned().or_else(|| shared.layout_error.clone());
            // The workspace id of each agent's tab, for the Review button.
            let workspaces: HashMap<String, String> =
                shared.tabs.iter().map(|tab| (tab.tab_id.clone(), tab.workspace_id.clone())).collect();
            let waiting = shared.inbox().map_or(0, |inbox| inbox.attention);
            let mut rows = shared.rows();
            // Grouped by workspace; the sort is stable, so waiting agents stay first.
            rows.sort_by_key(|row| (row.workspace.is_none(), row.workspace.clone()));
            (rows, error, workspaces, waiting)
        };
        let mut action = None;
        egui::Window::new("Agents").open(open).default_size([620.0, 560.0]).show(ctx, |ui| {
            let theme = cx.theme;
            ui.horizontal(|ui| {
                let count = rows.len();
                ui.label(
                    Type::ControlStrong
                        .rich(format!("{count} agent{}", if count == 1 { "" } else { "s" }))
                        .color(theme.foreground),
                );
                if waiting > 0 {
                    badge(ui, &format!("{waiting} waiting"), theme.yellow);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(Button::secondary("Jump to next waiting").enabled(waiting > 0)).clicked() {
                        action = Some(None);
                    }
                    if ui::tool_button(ui, Icon::RefreshCw, "Refresh").clicked() {
                        self.shared.borrow_mut().invalidate();
                    }
                });
            });
            feedback(ui, theme, &self.result);
            if let Some(error) = &error {
                ui::error(ui, theme, error);
            }
            ui.separator();
            if rows.is_empty() {
                ui::empty(ui, theme, "No agents are running. Start one with boo run.");
                return;
            }
            egui::ScrollArea::vertical().id_salt("agents.orchestrator").auto_shrink([false, false]).show(ui, |ui| {
                let mut group: Option<&str> = None;
                for row in &rows {
                    let name = row.workspace.as_deref().unwrap_or("Other");
                    if group != Some(name) {
                        group = Some(name);
                        ui::section(ui, theme, name);
                    }
                    let workspace_id = workspaces.get(&row.item.tab_id).map(String::as_str);
                    if let Some(row_action) = self.row(ui, cx, row, workspace_id) {
                        action = Some(Some(row_action));
                    }
                }
            });
        });
        match action {
            Some(Some(action)) => self.run(action, cx),
            Some(None) => {
                self.result = self.shared.borrow_mut().jump(cx.host, None).err().map(Err);
            }
            None => {}
        }
    }
}
