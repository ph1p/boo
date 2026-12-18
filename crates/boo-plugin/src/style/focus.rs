//! Focus on a text field: a crisp 1pt border in the focus colour on the
//! field's own edge, and a soft halo just outside it, as macOS draws it.
//!
//! egui borders a focused `TextEdit` in `visuals.selection.stroke`, which the
//! app sets to the focus colour, so [`focus_ring`] adds only the halo:
//!
//! ```ignore
//! let field = ui.add(egui::TextEdit::singleline(&mut query));
//! focus_ring(ui, &field);
//! ```
//!
//! A frameless field drawn inside a box of its own uses [`focus_ring_at`],
//! which paints the border too.

use egui::{CornerRadius, Rect, Response, Stroke, StrokeKind, Ui};

use super::{Motion, Size};
use crate::theme::Theme;

/// The halo's width outside the field's edge.
const HALO: f32 = 3.0;
/// The halo's strength against the focus colour.
const HALO_ALPHA: f32 = 0.22;

/// Haloes `response`'s framed field while it has keyboard focus, fading in
/// and out. egui paints the field's focus border itself.
pub fn focus_ring(ui: &Ui, response: &Response) {
    let radius = ui.visuals().widgets.inactive.corner_radius;
    paint(ui, response, response.rect, radius, false);
}

/// Borders and haloes `rect` while `response` has keyboard focus: for a
/// frameless field drawn inside a box of its own (`rect`, rounded by `radius`).
pub fn focus_ring_at(ui: &Ui, response: &Response, rect: Rect, radius: impl Into<CornerRadius>) {
    paint(ui, response, rect, radius.into(), true);
}

fn paint(ui: &Ui, response: &Response, rect: Rect, radius: CornerRadius, border: bool) {
    let ctx = ui.ctx();
    let id = response.id.with(("focus_ring", ctx.viewport_id()));
    let t = ctx.animate_bool_with_time(id, response.has_focus(), Motion::secs(ctx, Motion::HOVER));
    if t <= 0.0 {
        return;
    }
    let color = Theme::of(ctx).focus_ring;
    let painter = ui.painter();
    painter.rect_stroke(rect, radius, Stroke::new(HALO, color.gamma_multiply(HALO_ALPHA * t)), StrokeKind::Outside);
    if border {
        painter.rect_stroke(rect, radius, Stroke::new(Size::HAIRLINE, color.gamma_multiply(t)), StrokeKind::Inside);
    }
}
