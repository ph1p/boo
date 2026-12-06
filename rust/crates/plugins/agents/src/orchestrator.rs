//! Every agent in every window, grouped by workspace: its state, what it
//! said last, and actions to jump to it, answer it, message it, or open its
//! timeline or task review. It doubles as the inbox the status item opens.
//!
//! A native window: the title sits in the transparent title bar over the
//! window material, the list in one island below it.

use std::collections::HashMap;

use boo_plugin::egui::{self, pos2, vec2, Align, Align2, Layout, Rect, Stroke, StrokeKind, Ui, UiBuilder};
use boo_plugin::style::{Button, ButtonSize, Icon, Radius, Size, Space, Type};
use boo_plugin::{ui, NativeFrame, NativeWindow, PluginContext, Window};

use crate::model::{relative_time, waiting_count, AgentRow, AgentState};
use crate::state::{Need, Shared};
use crate::widgets::{badge, dim, empty_state, feedback, now, state_color};
use crate::{show_review, show_timeline, NEW_TASK_WINDOW, ORCHESTRATOR_WINDOW};

/// The size the window opens at, and the smallest it gets.
const SIZE: [f32; 2] = [620.0, 560.0];
const MIN_SIZE: [f32; 2] = [420.0, 320.0];
/// About the height of the empty state, to center it in the window.
const EMPTY_HEIGHT: f32 = 160.0;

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
            .stroke(egui::Stroke::new(1.0, theme.border))
            .corner_radius(Radius::CONTROL)
            .inner_margin(Space::MD)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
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
                        badge(ui, item.state.badge(), state_color(theme, item.state));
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

    fn native(&self) -> Option<NativeWindow> {
        Some(NativeWindow::new(SIZE, MIN_SIZE))
    }

    fn show_native(&mut self, ui: &mut Ui, frame: NativeFrame, _open: &mut bool, cx: &mut PluginContext) {
        let (rows, error, workspaces) = {
            let mut shared = self.shared.borrow_mut();
            shared.refresh(cx.host, Need { inbox: true, layout: true, events: false });
            let error = shared.inbox.as_ref().err().cloned().or_else(|| shared.layout_error.clone());
            // The workspace id of each agent's tab, for the Review button.
            let workspaces: HashMap<String, String> =
                shared.tabs.iter().map(|tab| (tab.tab_id.clone(), tab.workspace_id.clone())).collect();
            let mut rows = shared.rows();
            // Grouped by workspace; the sort is stable, so waiting agents stay first.
            rows.sort_by_key(|row| (row.workspace.is_none(), row.workspace.clone()));
            (rows, error, workspaces)
        };
        let waiting = waiting_count(&rows);
        let theme = cx.theme;
        let full = ui.max_rect();
        // Under the window material the desktop's blur shows through the
        // backdrop; the island with the list stays opaque to read.
        ui.painter().rect_filled(full, 0.0, theme.backdrop.gamma_multiply(frame.backdrop_alpha));
        if frame.title_bar > 0.0 {
            let band = Rect::from_min_size(full.min, vec2(full.width(), frame.title_bar));
            ui.painter().text(
                band.center(),
                Align2::CENTER_CENTER,
                self.title(),
                Type::ControlStrong.font(),
                theme.text,
            );
        }
        let top = full.top() + if frame.title_bar > 0.0 { frame.title_bar } else { Space::MD };
        let island = Rect::from_min_max(pos2(full.left() + Space::MD, top), full.max - vec2(Space::MD, Space::MD));
        ui.painter().rect_filled(island, Radius::ISLAND, theme.surface);
        ui.painter().rect_stroke(island, Radius::ISLAND, Stroke::new(1.0, theme.border), StrokeKind::Inside);

        let mut action = None;
        let inner = island.shrink2(vec2(Space::LG, Space::MD));
        ui.scope_builder(UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)), |ui| {
            ui.set_clip_rect(inner.intersect(ui.clip_rect()));
            ui.horizontal(|ui| {
                ui.set_min_height(Size::CONTROL_LG);
                let count = rows.len();
                let agents = format!("{count} agent{}", if count == 1 { "" } else { "s" });
                ui.label(Type::Headline.rich(agents).color(theme.foreground));
                if waiting > 0 {
                    badge(ui, &format!("{waiting} waiting"), theme.yellow);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui::tool_button(ui, Icon::RefreshCw, "Refresh").clicked() {
                        self.shared.borrow_mut().invalidate();
                    }
                    if waiting > 0 {
                        let jump =
                            Button::secondary("Jump to next waiting").tooltip("Show the next agent that waits for you");
                        if ui.add(jump).clicked() {
                            action = Some(None);
                        }
                    }
                });
            });
            feedback(ui, theme, &self.result);
            if let Some(error) = &error {
                ui::error(ui, theme, error);
            }
            ui.add_space(Space::XS);
            if rows.is_empty() {
                ui.add_space((ui.available_height() / 2.0 - EMPTY_HEIGHT / 2.0).max(0.0));
                if empty_state(ui, theme, "No agents are running") {
                    cx.host.open_window(NEW_TASK_WINDOW);
                }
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
