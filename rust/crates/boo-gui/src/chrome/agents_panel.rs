//! The sidebar's agent list: the shown workspace's agents (a click jumps to
//! the agent's tab) and the focused shell's folder, in two sections with a
//! handle between them ([`SplitStack`]); their sizes are saved.

use boo_core::agents::State;
use boo_plugin::style::{Radius, Space, Type};
use boo_plugin::ui::{notice, Header, SplitStack, HEADER_HEIGHT};
use boo_plugin::Theme;
use eframe::egui::{self, pos2, vec2, Align2, Sense};
use serde_json::Value;

use super::sidebar::SidebarPanel;
use super::{ChromeAction, Cx};
use crate::workspaces::{rows_for, tilde, AgentRow};

const ROW_HEIGHT: f32 = 38.0;
/// The folder block at the bottom: its header and one line.
const FOLDER_HEIGHT: f32 = 46.0;
/// The agents list at its smallest: one row.
const LIST_MIN: f32 = Space::XS + ROW_HEIGHT;
/// The sections' starting shares: agents, then the folder.
const DEFAULT_SIZES: [f32; 2] = [0.85, 0.15];
const MIN_SIZES: [f32; 2] = [LIST_MIN, FOLDER_HEIGHT];
/// The setting that keeps the sections' sizes, under the panel's id.
const SIZES_KEY: &str = "sectionSizes";
/// The agent state dot.
const STATE_DOT: f32 = Space::MD;
/// A group header line in the list.
const GROUP_HEIGHT: f32 = 20.0;

/// The built-in agents list panel (see [`super::sidebar::AGENTS_PANEL`]).
#[derive(Debug, Default)]
pub struct AgentsPanel {
    /// How far the list is scrolled, in points.
    scroll: f32,
    /// The sections' shares, read from the settings on first show.
    sizes: Option<Vec<f32>>,
}

impl AgentsPanel {
    fn load(cx: &Cx, id: &str) -> Vec<f32> {
        let saved = cx.core.read_settings(|s| s.plugin_value(id, SIZES_KEY));
        sizes_from(saved.as_ref()).unwrap_or_else(|| DEFAULT_SIZES.to_vec())
    }
}

/// Saved section sizes, if `value` holds one positive number per section.
fn sizes_from(value: Option<&Value>) -> Option<Vec<f32>> {
    let list = value?.as_array()?;
    let sizes: Vec<f32> = list.iter().filter_map(Value::as_f64).map(|v| v as f32).collect();
    (sizes.len() == DEFAULT_SIZES.len() && sizes.iter().all(|s| s.is_finite() && *s > 0.0)).then_some(sizes)
}

impl SidebarPanel for AgentsPanel {
    fn id(&self) -> &'static str {
        super::sidebar::AGENTS_PANEL
    }

    fn title(&self) -> &'static str {
        "Workspace Agents"
    }

    fn icon(&self) -> &'static str {
        "bot"
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: egui::Rect, cx: &Cx) -> Vec<ChromeAction> {
        let tokens = cx.tokens;
        let model = cx.model;
        let theme = Theme::of(ui.ctx());
        let painter = ui.painter().clone();
        let body = Type::Body.font();
        // One inset for the header, labels and row text, as plugin panels
        // have (see `PluginHost::draw_sidebar`).
        let left = rect.left() + Space::MD;
        let right = rect.right() - Space::MD;
        let mut actions = Vec::new();

        let rows = model
            .active
            .and_then(|i| model.workspaces.get(i))
            .map(|ws| rows_for(ws, &model.agents))
            .unwrap_or_default();
        let waiting = rows.iter().filter(|row| row.attention).count();
        let context = match (rows.len(), waiting) {
            (0, _) => String::new(),
            (n, 0) => format!("{n} running"),
            (n, w) => format!("{n} · {w} waiting"),
        };
        let rows = grouped(&rows);

        let header = egui::Rect::from_min_max(
            pos2(left, rect.top() + Space::SM),
            pos2(right, rect.top() + Space::SM + HEADER_HEIGHT),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(header), |ui| {
            Header::new("Agents").context(&context, None).show(ui, &theme, |_| {});
        });
        let rect = egui::Rect::from_min_max(pos2(rect.left(), header.bottom() + Space::XS), rect.max);

        // Agents on top, the folder under them, a handle between.
        let id = self.id();
        let mut sizes = self.sizes.take().unwrap_or_else(|| Self::load(cx, id));
        let stack = SplitStack::new(egui::Id::unique("boo.agents.sections"), &DEFAULT_SIZES, &MIN_SIZES)
            .accent(tokens.accent)
            .show(ui, rect, &mut sizes);
        if stack.finished {
            let saved = Value::from(sizes.iter().map(|s| f64::from(*s)).collect::<Vec<_>>());
            cx.core.write_settings(|s| s.set_plugin_setting(id, SIZES_KEY, saved));
        }
        self.sizes = Some(sizes);
        let (agents, directory) = (stack.sections[0], stack.sections[1]);

        let folder_top = directory.top() + Space::XS;
        section(&painter, pos2(left, folder_top), "Directory", theme.text_secondary);
        let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok();
        let folder = tilde(&model.next_cwd(), home.as_deref());
        let folder_rect = egui::Rect::from_min_max(pos2(left, folder_top + Space::XL), pos2(right, directory.bottom()));
        painter.with_clip_rect(folder_rect).text(folder_rect.min, Align2::LEFT_TOP, folder, body.clone(), tokens.text);

        let mut y = agents.top() + Space::XS;
        if rows.is_empty() {
            let card = egui::Rect::from_min_max(pos2(left, y), pos2(right, agents.bottom()));
            ui.scope_builder(egui::UiBuilder::new().max_rect(card), |ui| {
                ui.set_clip_rect(card.intersect(ui.clip_rect()));
                notice(
                    ui,
                    &theme,
                    "No agents in this workspace",
                    "Start Claude Code, Codex or another agent in a terminal here. It shows up once it reports to Boo.",
                    None,
                );
            });
            return actions;
        }
        // The list scrolls with the wheel when it is taller than its space.
        let list = egui::Rect::from_min_max(pos2(rect.left(), y), pos2(rect.right(), agents.bottom()));
        let content: f32 = rows
            .iter()
            .map(|item| match item {
                Item::Header { .. } => GROUP_HEIGHT,
                Item::Row(_) => ROW_HEIGHT + Space::XXS,
            })
            .sum();
        let max_scroll = (content - list.height()).max(0.0);
        if ui.rect_contains_pointer(list) {
            self.scroll -= ui.input(|i| i.smooth_scroll_delta.y);
        }
        self.scroll = self.scroll.clamp(0.0, max_scroll);
        let painter = painter.with_clip_rect(list);
        y -= self.scroll;
        for item in rows {
            let row = match item {
                Item::Header { label, count, state } => {
                    let top = y + Space::XS;
                    y += GROUP_HEIGHT;
                    if top + GROUP_HEIGHT > list.top() && top < list.bottom() {
                        let color = tokens.agent_state(state);
                        section(&painter, pos2(left, top), &format!("{label} · {count}"), color);
                    }
                    continue;
                }
                Item::Row(row) => row,
            };
            // The hover fill reaches past the text inset by its own padding,
            // so the dot lines up with the header title.
            let row_rect = egui::Rect::from_min_max(pos2(left - Space::SM, y), pos2(right + Space::SM, y + ROW_HEIGHT));
            y += ROW_HEIGHT + Space::XXS;
            if !row_rect.intersects(list) {
                continue;
            }
            let response = ui
                .interact(row_rect.intersect(list), egui::Id::unique(("agent", row.tab)), Sense::CLICK)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.hovered() {
                painter.rect_filled(row_rect, Radius::CONTROL, tokens.hover);
            }
            let state = tokens.agent_state(row.state);
            let top_line = row_rect.top() + Space::XS;
            let dot = pos2(left + STATE_DOT / 2.0, top_line + body.size * 0.6);
            painter.circle_filled(dot, STATE_DOT / 2.0, state);
            let clip = painter.with_clip_rect(row_rect.shrink2(vec2(Space::SM, 0.0)).intersect(list));
            let text_left = left + STATE_DOT + Space::SM;
            let name = clip.text(pos2(text_left, top_line), Align2::LEFT_TOP, &row.name, body.clone(), tokens.text);
            if !row.handle.is_empty() {
                let at = pos2(name.right() + Space::SM, top_line);
                clip.text(at, Align2::LEFT_TOP, &row.handle, body.clone(), theme.text_tertiary);
            }
            let detail = if row.detail.is_empty() { state_label(row.state).to_string() } else { row.detail.clone() };
            let detail_color = if row.attention { state } else { theme.text_secondary };
            let detail_top = row_rect.center().y + Space::XXS;
            clip.text(pos2(text_left, detail_top), Align2::LEFT_TOP, detail, Type::Caption.font(), detail_color);
            if response.clicked() {
                actions.push(ChromeAction::JumpTo(row.tab));
            }
        }
        actions
    }
}

/// One line of the grouped agent list.
#[derive(Debug, PartialEq)]
enum Item {
    Header { label: &'static str, count: usize, state: State },
    Row(AgentRow),
}

/// Rows under a header per state, most urgent first: needs you, failed, done,
/// working. Empty groups have no header. Row order within a group is kept.
fn grouped(rows: &[AgentRow]) -> Vec<Item> {
    const ORDER: [(State, &str); 4] = [
        (State::NeedsInput, "Needs you"),
        (State::Error, "Failed"),
        (State::Done, "Done"),
        (State::Working, "Working"),
    ];
    let mut items = Vec::new();
    for (state, label) in ORDER {
        let group: Vec<&AgentRow> = rows.iter().filter(|row| row.state == state).collect();
        if group.is_empty() {
            continue;
        }
        items.push(Item::Header { label, count: group.len(), state });
        items.extend(group.into_iter().cloned().map(Item::Row));
    }
    items
}

/// A section header (`DIRECTORY`) with its top left at `at`.
fn section(painter: &egui::Painter, at: egui::Pos2, text: &str, color: egui::Color32) {
    let job = egui::text::LayoutJob::single_section(text.to_uppercase(), Type::Section.format(color));
    painter.galley(at, painter.layout_job(job), color);
}

fn state_label(state: State) -> &'static str {
    match state {
        State::Working => "working",
        State::NeedsInput => "needs input",
        State::Done => "done",
        State::Error => "error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(handle: &str, state: State) -> AgentRow {
        AgentRow {
            tab: boo_core::Id::new(),
            handle: handle.into(),
            name: handle.into(),
            state,
            attention: false,
            detail: String::new(),
        }
    }

    #[test]
    fn rows_group_by_priority_and_empty_groups_vanish() {
        let rows = [
            agent("t1", State::Working),
            agent("t2", State::Done),
            agent("t3", State::NeedsInput),
            agent("t4", State::Done),
        ];
        let items = grouped(&rows);
        let shape: Vec<String> = items
            .iter()
            .map(|item| match item {
                Item::Header { label, count, .. } => format!("{label} {count}"),
                Item::Row(row) => row.handle.clone(),
            })
            .collect();
        assert_eq!(shape, ["Needs you 1", "t3", "Done 2", "t2", "t4", "Working 1", "t1"]);
        assert!(grouped(&[]).is_empty());
    }

    #[test]
    fn saved_sizes_need_one_positive_number_per_section() {
        assert_eq!(sizes_from(Some(&serde_json::json!([0.7, 0.3]))), Some(vec![0.7, 0.3]));
        assert_eq!(sizes_from(Some(&serde_json::json!([0.7]))), None);
        assert_eq!(sizes_from(Some(&serde_json::json!([0.7, -1.0]))), None);
        assert_eq!(sizes_from(Some(&serde_json::json!("x"))), None);
        assert_eq!(sizes_from(None), None);
    }
}
