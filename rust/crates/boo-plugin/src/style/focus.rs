//! The ring around a focused text field: the pane focus ring's colour and
//! width, painted outside the field so it never covers text.
//!
//! egui outlines a focused field in `visuals.selection.stroke`, which also
//! colours selected text, so the ring is painted here instead:
//!
//! ```ignore
//! let field = ui.add(egui::TextEdit::singleline(&mut query));
//! focus_ring(ui, &field);
//! ```

use egui::{CornerRadius, Rect, Response, Stroke, StrokeKind, Ui};

use super::{Motion, Size};
use crate::theme::Theme;

/// The gap between a field's edge and its ring.
const GAP: f32 = 1.0;

/// Rings `response`'s field while it has keyboard focus, fading in and out.
/// The ring follows the field's own corner radius.
pub fn focus_ring(ui: &Ui, response: &Response) {
    let radius = ui.visuals().widgets.inactive.corner_radius;
    focus_ring_at(ui, response, response.rect, radius);
}

/// Rings `rect` while `response` has keyboard focus: for a frameless field
/// drawn inside a box of its own (`rect`, rounded by `radius`).
pub fn focus_ring_at(ui: &Ui, response: &Response, rect: Rect, radius: impl Into<CornerRadius>) {
    let ctx = ui.ctx();
    let id = response.id.with(("focus_ring", ctx.viewport_id()));
    let t = ctx.animate_bool_with_time(id, response.has_focus(), Motion::secs(ctx, Motion::HOVER));
    if t <= 0.0 {
        return;
    }
    let color = Theme::of(ctx).focus_ring.gamma_multiply(t);
    let radius = radius.into() + GAP as u8;
    ui.painter().rect_stroke(rect.expand(GAP), radius, Stroke::new(Size::FOCUS_RING, color), StrokeKind::Outside);
}
