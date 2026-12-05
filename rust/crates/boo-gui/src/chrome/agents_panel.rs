//! The sidebar's agent list: the shown workspace's agents (a click jumps to
//! the agent's tab) and the focused shell's folder, in two sections with a
//! handle between them ([`SplitStack`]); their sizes are saved.

use boo_core::agents::State;
use boo_plugin::style::{Radius, Space, Type};
use boo_plugin::ui::SplitStack;
use eframe::egui::{self, pos2, vec2, Align2, Sense};
use serde_json::Value;

use super::sidebar::SidebarPanel;
use super::{ChromeAction, Cx};
use crate::workspaces::{rows_for, tilde};

const ROW_HEIGHT: f32 = 38.0;
/// The folder block at the bottom: its header and one line.
const FOLDER_HEIGHT: f32 = 46.0;
/// The agents list at its smallest: its header and one row.
const LIST_MIN: f32 = Space::LG + Space::XL + ROW_HEIGHT;
/// The sections' starting shares: agents, then the folder.
const DEFAULT_SIZES: [f32; 2] = [0.85, 0.15];
const MIN_SIZES: [f32; 2] = [LIST_MIN, FOLDER_HEIGHT];
/// The setting that keeps the sections' sizes, under the panel's id.
const SIZES_KEY: &str = "sectionSizes";
/// The agent state dot.
const STATE_DOT: f32 = Space::MD;

/// The built-in "agents" panel.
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
        "agents"
    }

    fn title(&self) -> &'static str {
        "Agents"
    }

    fn icon(&self) -> &'static str {
        "bot"
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: egui::Rect, cx: &Cx) -> Vec<ChromeAction> {
        let tokens = cx.tokens;
        let model = cx.model;
        let painter = ui.painter().clone();
        let body = Type::Body.font();
        let left = rect.left() + Space::LG;
        let mut actions = Vec::new();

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
        section(&painter, pos2(left, folder_top), "Directory", tokens.text_muted);
        let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok();
        let folder = tilde(&model.next_cwd(), home.as_deref());
        let folder_rect = egui::Rect::from_min_max(
            pos2(left, folder_top + Space::XL),
            pos2(rect.right() - Space::MD, directory.bottom()),
        );
        painter.with_clip_rect(folder_rect).text(folder_rect.min, Align2::LEFT_TOP, folder, body.clone(), tokens.text);

        let mut y = agents.top() + Space::LG;
        section(&painter, pos2(left, y), "Agents", tokens.text_muted);
        y += Space::XL;
        let rows = model
            .active
            .and_then(|i| model.workspaces.get(i))
            .map(|ws| rows_for(ws, &model.agents))
            .unwrap_or_default();
        if rows.is_empty() {
            painter.text(
                pos2(left, y + Space::XXS),
                Align2::LEFT_TOP,
                "No agents here",
                body.clone(),
                tokens.text_faint,
            );
        }
        // The list scrolls with the wheel when it is taller than its space.
        let list = egui::Rect::from_min_max(pos2(rect.left(), y), pos2(rect.right(), agents.bottom()));
        let content = rows.len() as f32 * (ROW_HEIGHT + Space::XXS);
        let max_scroll = (content - list.height()).max(0.0);
        if ui.rect_contains_pointer(list) {
            self.scroll -= ui.input(|i| i.smooth_scroll_delta.y);
        }
        self.scroll = self.scroll.clamp(0.0, max_scroll);
        let painter = painter.with_clip_rect(list);
        y -= self.scroll;
        for row in rows {
            let row_rect = egui::Rect::from_min_size(
                pos2(rect.left() + Space::XS, y),
                vec2(rect.width() - 2.0 * Space::XS, ROW_HEIGHT),
            );
            y += ROW_HEIGHT + Space::XXS;
            if !row_rect.intersects(list) {
                continue;
            }
            let response = ui.interact(row_rect.intersect(list), egui::Id::unique(("agent", row.tab)), Sense::CLICK);
            if response.hovered() {
                painter.rect_filled(row_rect, Radius::CONTROL, tokens.hover);
            }
            let state = tokens.agent_state(row.state);
            let dot = pos2(row_rect.left() + Space::SM + STATE_DOT / 2.0, row_rect.top() + Space::LG);
            painter.circle_filled(dot, STATE_DOT / 2.0, state);
            let clip = painter.with_clip_rect(row_rect.shrink2(vec2(Space::XS, 0.0)).intersect(list));
            let text_left = dot.x + STATE_DOT / 2.0 + Space::SM;
            let top_line = row_rect.top() + Space::XS;
            let handle =
                clip.text(pos2(text_left, top_line), Align2::LEFT_TOP, &row.handle, body.clone(), tokens.text_muted);
            let name_left = if row.handle.is_empty() { text_left } else { handle.right() + Space::SM };
            clip.text(pos2(name_left, top_line), Align2::LEFT_TOP, &row.name, body.clone(), tokens.text);
            let detail = if row.detail.is_empty() { state_label(row.state).to_string() } else { row.detail.clone() };
            let detail_color = if row.attention { state } else { tokens.text_muted };
            let detail_top = row_rect.center().y + Space::XXS;
            clip.text(pos2(text_left, detail_top), Align2::LEFT_TOP, detail, Type::Caption.font(), detail_color);
            if response.clicked() {
                actions.push(ChromeAction::JumpTo(row.tab));
            }
        }
        actions
    }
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

    #[test]
    fn saved_sizes_need_one_positive_number_per_section() {
        assert_eq!(sizes_from(Some(&serde_json::json!([0.7, 0.3]))), Some(vec![0.7, 0.3]));
        assert_eq!(sizes_from(Some(&serde_json::json!([0.7]))), None);
        assert_eq!(sizes_from(Some(&serde_json::json!([0.7, -1.0]))), None);
        assert_eq!(sizes_from(Some(&serde_json::json!("x"))), None);
        assert_eq!(sizes_from(None), None);
    }
}
