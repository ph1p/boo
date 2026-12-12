//! Small drawing helpers the agent windows share.

use std::time::{SystemTime, UNIX_EPOCH};

use boo_plugin::egui::{self, Color32, Painter, Pos2, Response, Sense, Ui};
use boo_plugin::style::{paint_icon, Button, ButtonSize, Icon, IconSize, Radius, Size, Space, Type};
use boo_plugin::Theme;

use crate::model::{relative_time, AgentRow, AgentState, Tone};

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

/// One agent in a list, on two lines: its name and handle with the state
/// badge on the right, then its project and when it last changed. Hover
/// highlights it; the caller acts on the click.
pub fn agent_row(ui: &mut Ui, theme: &Theme, row: &AgentRow) -> Response {
    agent_row_filled(ui, theme, row, true)
}

/// [`agent_row`], painting its attention fill only when `fill_attention`:
/// a caller that adds controls under the row fills the whole block itself.
pub fn agent_row_filled(ui: &mut Ui, theme: &Theme, row: &AgentRow, fill_attention: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), Size::ROW_TWO_LINE), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let item = &row.item;
    let painter = ui.painter_at(rect);
    if response.hovered() || (item.attention && fill_attention) {
        painter.rect_filled(rect, Radius::CONTROL, theme.highlight);
    }
    let left = rect.left() + Space::SM;
    paint_icon(
        &painter,
        egui::pos2(left + IconSize::STANDARD / 2.0, rect.center().y),
        Icon::Bot,
        IconSize::STANDARD,
        state_color(theme, item.state),
    );
    let x = left + IconSize::STANDARD + Space::ICON_GAP;
    let badge = paint_state_badge(&painter, theme, egui::pos2(rect.right() - Space::SM, rect.center().y), item.state);
    let text_right = rect.right() - Space::SM - badge - Space::SM;

    let name = painter.layout_no_wrap(item.name(), Type::ControlStrong.font(), theme.foreground);
    let handle = item
        .handle
        .as_deref()
        .map(|handle| painter.layout_no_wrap(handle.to_string(), Type::Caption.font(), theme.text_secondary));
    let mut detail = row.project().unwrap_or_default();
    if item.updated_at > 0.0 {
        let ago = relative_time(now(), item.updated_at);
        detail = if detail.is_empty() { ago } else { format!("{detail} \u{b7} {ago}") };
    }
    let sub = painter.layout_no_wrap(detail, Type::Caption.font(), theme.text_secondary);
    let gap = Space::XXS;
    let top = rect.center().y - (name.size().y + gap + sub.size().y) / 2.0;
    let clip = painter
        .with_clip_rect(egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(text_right, rect.bottom())));
    let name_size = name.size();
    clip.galley(egui::pos2(x, top), name, theme.foreground);
    if let Some(handle) = handle {
        let at = egui::pos2(x + name_size.x + Space::XS, top + name_size.y - handle.size().y);
        clip.galley(at, handle, theme.text_secondary);
    }
    clip.galley(egui::pos2(x, top + name_size.y + gap), sub, theme.text_secondary);
    response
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
