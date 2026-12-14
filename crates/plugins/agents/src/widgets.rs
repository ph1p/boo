//! Small drawing helpers the agent windows share.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use boo_plugin::egui::{self, Color32, Painter, Pos2, Response, Sense, Stroke, Ui};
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

/// Paints the state badge of an agent ("Working", "Waiting", …) with its
/// right edge on `right`, centered on its y. Returns its width.
pub fn paint_state_badge(painter: &Painter, theme: &Theme, right: Pos2, state: AgentState) -> f32 {
    let color = state_color(theme, state);
    let galley = painter.layout_no_wrap(state.badge().to_string(), Type::Caption.font(), color);
    let size = galley.size() + egui::vec2(Space::SM * 2.0, 2.0);
    let rect = egui::Rect::from_min_size(egui::pos2(right.x - size.x, right.y - size.y / 2.0), size);
    painter.rect_filled(rect, Radius::SM, color.gamma_multiply(0.15));
    painter.galley(rect.center() - galley.size() / 2.0, galley, color);
    size.x
}

/// One agent in a list, on two lines: its task (or name) with its handle,
/// then the agent, its project and when it last changed. A badge on the right
/// names the state, except for a done agent the user has seen: its green
/// icon says enough. Hover highlights it; the caller acts on the click.
pub fn agent_row(ui: &mut Ui, theme: &Theme, row: &AgentRow) -> Response {
    agent_row_filled(ui, theme, row, false, true)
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

/// [`agent_row`] for the agent in the `focused` tab, which gets the active
/// fill and an accent bar. The row paints its fill ([`row_fill`]) only when
/// `fill`: a caller that adds controls under the row fills the whole block
/// itself.
pub fn agent_row_filled(ui: &mut Ui, theme: &Theme, row: &AgentRow, focused: bool, fill: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), Size::ROW_TWO_LINE), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let item = &row.item;
    let painter = ui.painter_at(rect);
    if let Some(color) = row_fill(theme, focused, item.attention, response.hovered()).filter(|_| fill) {
        painter.rect_filled(rect, Radius::CONTROL, color);
    }
    if focused {
        // The same marker as the vertical tab bar's group line.
        let bar = egui::Rect::from_center_size(
            egui::pos2(rect.left() + Space::XXS, rect.center().y),
            egui::vec2(Size::DROP_LINE, rect.height() / 2.0),
        );
        painter.rect_filled(bar, Size::DROP_LINE / 2.0, theme.accent);
    }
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
    let badge = if quiet {
        0.0
    } else {
        paint_state_badge(&painter, theme, egui::pos2(rect.right() - Space::SM, rect.center().y), item.state)
            + Space::SM
    };
    let text_right = rect.right() - Space::SM - badge;

    // The handle sits after the headline, which gives up its room first.
    let handle = item
        .handle
        .as_deref()
        .map(|handle| painter.layout_no_wrap(handle.to_string(), Type::Caption.font(), theme.text_tertiary));
    let handle_room = handle.as_ref().map_or(0.0, |handle| handle.size().x + Space::XS);
    let headline = row.headline();
    let detail = row.detail(now(), &headline);
    let name = one_line(&painter, headline, Type::ControlStrong.font(), theme.foreground, text_right - x - handle_room);
    let sub = one_line(&painter, detail, Type::Caption.font(), theme.text_secondary, text_right - x);
    let gap = Space::XXS;
    let top = rect.center().y - (name.size().y + gap + sub.size().y) / 2.0;
    let name_size = name.size();
    painter.galley(egui::pos2(x, top), name, theme.foreground);
    if let Some(handle) = handle {
        let at = egui::pos2(x + name_size.x + Space::XS, top + name_size.y - handle.size().y);
        painter.galley(at, handle, theme.text_tertiary);
    }
    painter.galley(egui::pos2(x, top + name_size.y + gap), sub, theme.text_secondary);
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
