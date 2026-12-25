//! A text field drawn as a well of its own: [`Size::CONTROL_SM`] tall, as
//! tall as the small buttons beside it, with the text centered on its height.

use egui::text::{CCursor, CCursorRange};
use egui::{Context, Id, Rect, Response, Sense, StrokeKind, TextEdit, Ui, Vec2};

use super::{focus_ring_at, paint_icon, Icon, IconSize, Radius, Size, Space, Type};

/// Draws `edit` in a well `width` wide, after `icon` if there is one, keeping
/// `trailing` points free on its right for option toggles or a count. Returns
/// the edit and that free strip.
pub fn field_box(ui: &mut Ui, width: f32, icon: Option<Icon>, trailing: f32, edit: TextEdit<'_>) -> (Response, Rect) {
    /// The gap between the free strip and the well's right edge.
    const GAP: f32 = 2.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, Size::CONTROL_SM), Sense::hover());
    let visuals = ui.visuals();
    let radius = Radius::corners(Radius::CONTROL);
    ui.painter().rect(
        rect,
        radius,
        visuals.text_edit_bg_color(),
        visuals.widgets.inactive.bg_stroke,
        StrokeKind::Inside,
    );
    let strip = Rect::from_min_max(
        egui::pos2(rect.right() - trailing - GAP, rect.top()),
        egui::pos2(rect.right() - GAP, rect.bottom()),
    );
    let mut left = rect.left() + Space::MD;
    if let Some(icon) = icon {
        let center = egui::pos2(left + IconSize::INLINE / 2.0, rect.center().y);
        paint_icon(ui.painter(), center, icon, IconSize::INLINE, ui.visuals().weak_text_color());
        left += IconSize::INLINE + Space::SM;
    }
    let text = Rect::from_min_max(egui::pos2(left, rect.top()), egui::pos2(strip.left() - Space::XS, rect.bottom()));
    let edit = edit
        .frame(egui::Frame::NONE)
        .font(Type::Control.font())
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(text.width());
    let response = ui.put(text, edit);
    focus_ring_at(ui, &response, rect, radius);
    // `put` left the cursor at the end of the text, inside the well.
    ui.advance_cursor_after_rect(rect);
    (response, strip)
}

/// Selects all of `text` in the text edit `id`, so typing replaces it.
pub fn select_all(ctx: &Context, id: Id, text: &str) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let all = CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()));
    state.cursor.set_char_range(Some(all));
    state.store(ctx, id);
}
