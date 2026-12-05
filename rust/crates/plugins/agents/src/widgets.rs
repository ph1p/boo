//! Small drawing helpers the agent windows share.

use std::time::{SystemTime, UNIX_EPOCH};

use boo_plugin::egui::{self, Color32, Ui};
use boo_plugin::style::{IconSize, Radius, Space, Type};
use boo_plugin::Theme;

use crate::model::{AgentState, Tone};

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
pub fn badge(ui: &mut Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.15))
        .corner_radius(Radius::SM)
        .inner_margin(Space::margin_xy(Space::SM, 1.0))
        .show(ui, |ui| {
            ui.label(Type::Caption.rich(text).color(color));
        });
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

/// A filled status dot in `color`, in an [`IconSize::INLINE`] box.
pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(IconSize::INLINE), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), Space::XS, color);
}
