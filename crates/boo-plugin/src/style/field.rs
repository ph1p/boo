//! A text field drawn as a well of its own: [`Size::CONTROL_SM`] tall, as
//! tall as the small buttons beside it, with the text centered on its height.

use egui::{Rect, Response, Sense, StrokeKind, TextEdit, Ui, Vec2};

use super::{focus_ring_at, Radius, Size, Space, Type};

/// Draws `edit` in a well `width` wide, keeping `trailing` points free on
/// its right for option toggles. Returns the edit and that free strip.
pub fn field_box(ui: &mut Ui, width: f32, trailing: f32, edit: TextEdit<'_>) -> (Response, Rect) {
    /// The gap between the free strip and the well's right edge.
    const GAP: f32 = 2.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, Size::CONTROL_SM), Sense::hover());
    let visuals = ui.visuals();
    let radius = Radius::corners(Radius::CONTROL);
    ui.painter().rect(rect, radius, visuals.extreme_bg_color, visuals.widgets.inactive.bg_stroke, StrokeKind::Inside);
    let strip = Rect::from_min_max(
        egui::pos2(rect.right() - trailing - GAP, rect.top()),
        egui::pos2(rect.right() - GAP, rect.bottom()),
    );
    let text = Rect::from_min_max(
        egui::pos2(rect.left() + Space::MD, rect.top()),
        egui::pos2(strip.left() - Space::XS, rect.bottom()),
    );
    let edit = edit
        .frame(egui::Frame::NONE)
        .font(Type::Control.font())
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(text.width());
    let response = ui.put(text, edit);
    focus_ring_at(ui, &response, rect, radius);
    (response, strip)
}
