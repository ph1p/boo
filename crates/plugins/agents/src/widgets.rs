//! Small drawing helpers the agent windows share.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use boo_plugin::egui::{self, Color32, Painter, Response, Sense, Stroke, Ui};
use boo_plugin::style::{paint_icon, Button, ButtonSize, Icon, IconSize, Radius, Size, Space, Type};
use boo_plugin::Theme;

use crate::marks;
use crate::model::{AgentRow, AgentState, Tone};

/// How far a helper sits right of the agent that started it.
const TREE_INDENT: f32 = IconSize::STANDARD + Space::XS;

/// Unix seconds now.
pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

pub fn tone_color(theme: &Theme, tone: Tone) -> Color32 {
    match tone {
        Tone::Normal => theme.foreground,
        Tone::Muted => theme.muted,
        Tone::Warning => theme.yellow,
        Tone::Error => theme.red,
        Tone::Success => theme.green,
    }
}

/// The dot color of an agent state.
pub fn state_color(theme: &Theme, state: AgentState) -> Color32 {
    match state {
        AgentState::Working => theme.blue,
        AgentState::NeedsInput => theme.yellow,
        AgentState::Done => theme.green,
        AgentState::Error => theme.red,
    }
}

/// A small rounded label in `color`.
pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.15))
        .corner_radius(Radius::SM)
        .inner_margin(Space::margin_xy(Space::SM, 1.0))
        .show(ui, |ui| {
            ui.label(Type::Caption.rich(text).color(color));
        })
        .response
}

/// A gray single-line label.
pub fn dim(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(Type::Body.rich(text).color(theme.text_secondary));
}

/// The result line of the last action.
pub fn feedback(ui: &mut Ui, theme: &Theme, result: &Option<Result<String, String>>) {
    match result {
        Some(Ok(text)) => {
            ui.label(Type::Body.rich(text).color(theme.green));
        }
        Some(Err(text)) => boo_plugin::ui::error(ui, theme, text),
        None => {}
    }
}

/// The fills behind one list of agent rows, painted once the rows are in.
/// Touching fills join into one block, rounded only at its outer corners,
/// so a run of highlighted rows reads as one block, without notches where
/// two rows meet.
pub struct RowFills {
    /// Reserved before the rows, so the fills paint under them.
    slot: egui::layers::ShapeIdx,
    blocks: Vec<(egui::Rect, Color32)>,
}

impl RowFills {
    pub fn new(ui: &Ui) -> Self {
        RowFills { slot: ui.painter().add(egui::Shape::Noop), blocks: Vec::new() }
    }

    /// Fills `rect` with `color`. Add the rows top to bottom.
    pub fn add(&mut self, rect: egui::Rect, color: Color32) {
        self.blocks.push((rect, color));
    }

    pub fn paint(self, ui: &Ui) {
        let radius = Radius::CONTROL.round() as u8;
        let blocks = &self.blocks;
        let shapes = (0..blocks.len())
            .map(|i| {
                let (rect, color) = blocks[i];
                // Square where another fill (of any color) continues.
                let above = i > 0 && touches(blocks[i - 1].0, rect);
                let below = blocks.get(i + 1).is_some_and(|next| touches(rect, next.0));
                let top = if above { 0 } else { radius };
                let bottom = if below { 0 } else { radius };
                let corners = egui::CornerRadius { nw: top, ne: top, sw: bottom, se: bottom };
                egui::Shape::rect_filled(rect, corners, color)
            })
            .collect();
        ui.painter().set(self.slot, egui::Shape::Vec(shapes));
    }
}

/// Whether `below` starts where `above` ends.
fn touches(above: egui::Rect, below: egui::Rect) -> bool {
    (below.top() - above.bottom()).abs() < 0.5
}

/// The fill behind an agent row: the active fill for the focused agent,
/// else the highlight while it wants attention or is hovered.
pub fn row_fill(theme: &Theme, focused: bool, attention: bool, hovered: bool) -> Option<Color32> {
    if focused {
        Some(theme.tab_active)
    } else {
        (attention || hovered).then_some(theme.highlight)
    }
}

/// One agent in a list, on two lines: its task (or name) with its handle,
/// then its state and its last message. A done agent the user has seen
/// shows no state word: its green icon says enough. The row paints no fill:
/// the caller adds [`row_fill`] to the list's [`RowFills`] and acts on the
/// click.
pub fn agent_row(ui: &mut Ui, theme: &Theme, row: &AgentRow) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), Size::ROW_TWO_LINE), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let item = &row.item;
    let painter = ui.painter_at(rect);
    let quiet = item.state == AgentState::Done && !item.attention;
    // A helper sits under the agent that started it, joined by a tree line
    // from that agent's icon.
    let left = rect.left() + Space::SM + row.depth as f32 * TREE_INDENT;
    let icon_x = left + IconSize::STANDARD / 2.0;
    let line = Stroke::new(1.0, theme.separator);
    let reach = IconSize::STANDARD / 2.0 + Space::XXS;
    if row.depth > 0 {
        let x = icon_x - TREE_INDENT;
        let bottom = if row.last { rect.center().y } else { rect.bottom() };
        painter.vline(x, rect.top()..=bottom, line);
        painter.hline(x..=icon_x - reach, rect.center().y, line);
    }
    if row.helpers {
        painter.vline(icon_x, rect.center().y + reach..=rect.bottom(), line);
    }
    let center = egui::pos2(icon_x, rect.center().y);
    let fallback = state_color(theme, item.state);
    marks::paint(&painter, theme, center, IconSize::STANDARD, &item.agent, fallback, quiet);
    let x = left + IconSize::STANDARD + Space::ICON_GAP;
    let text_right = rect.right() - Space::SM;

    // The handle sits after the headline, which gives up its room first.
    let handle = item
        .handle
        .as_deref()
        .map(|handle| painter.layout_no_wrap(handle.to_string(), Type::Caption.font(), theme.text_tertiary));
    let handle_room = handle.as_ref().map_or(0.0, |handle| handle.size().x + Space::XS);
    let headline = row.headline();
    let name = one_line(&painter, headline, Type::ControlStrong.font(), theme.foreground, text_right - x - handle_room);
    // Under the task: the state, then the last message. A finished agent
    // already seen shows only the message.
    let state = (!quiet).then(|| {
        let color = state_color(theme, item.state);
        painter.layout_no_wrap(item.state.badge().to_string(), Type::CaptionStrong.font(), color)
    });
    let state_room = state.as_ref().map_or(0.0, |state| state.size().x + Space::XS);
    let message = row.last_line(now());
    let sub = one_line(&painter, message, Type::Caption.font(), theme.text_secondary, text_right - x - state_room);
    let gap = Space::XXS;
    let sub_height = sub.size().y.max(state.as_ref().map_or(0.0, |state| state.size().y));
    let top = rect.center().y - (name.size().y + gap + sub_height) / 2.0;
    let name_size = name.size();
    painter.galley(egui::pos2(x, top), name, theme.foreground);
    if let Some(handle) = handle {
        let at = egui::pos2(x + name_size.x + Space::XS, top + name_size.y - handle.size().y);
        painter.galley(at, handle, theme.text_tertiary);
    }
    let sub_top = top + name_size.y + gap;
    if let Some(state) = state {
        let color = state_color(theme, item.state);
        painter.galley(egui::pos2(x, sub_top + sub_height - state.size().y), state, color);
    }
    painter.galley(egui::pos2(x + state_room, sub_top + sub_height - sub.size().y), sub, theme.text_secondary);
    response
}

/// `text` on one line no wider than `width`, cut with an ellipsis.
fn one_line(painter: &Painter, text: String, font: egui::FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    painter.layout_job(job)
}

/// The empty state of an agent list: a robot, one line, and the one large
/// button that starts a task. Returns whether the button was clicked.
pub fn empty_state(ui: &mut Ui, theme: &Theme, text: &str) -> bool {
    let mut clicked = false;
    ui.vertical_centered(|ui| {
        ui.add_space(Space::XL);
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(IconSize::HERO), Sense::hover());
        paint_icon(ui.painter(), rect.center(), Icon::Bot, IconSize::HERO, theme.text_tertiary);
        ui.add_space(Space::MD);
        ui.label(Type::Body.rich(text).color(theme.text_secondary));
        ui.add_space(Space::LG);
        let button = Button::primary("New agent task").size(ButtonSize::Lg).icon(Icon::Plus);
        clicked = ui.add(button).clicked();
        ui.add_space(Space::XL);
    });
    clicked
}
