//! The grip a hovered or dragged resizable edge shows. Pane dividers, the
//! sidebar's edges and the sections of a split panel all draw this one, so
//! every resize looks the same (Swift's `ThemedSplitView.drawDivider`).

use egui::{pos2, Color32, Painter, Rect};

/// Space between the grip's ends and the ends of the edge it sits on.
pub const GRIP_INSET: f32 = 6.0;

/// Paints the grip centered in `edge`: a rounded bar running along it,
/// [`GRIP_INSET`] in from both ends; 2pt at 60% of `color` on hover, 3pt
/// solid while dragged. `vertical` bars run top to bottom.
pub fn resize_grip(painter: &Painter, edge: Rect, vertical: bool, dragging: bool, color: Color32) {
    let (thickness, color) = if dragging { (3.0, color) } else { (2.0, color.gamma_multiply(0.6)) };
    let c = edge.center();
    let rect = if vertical {
        Rect::from_min_max(
            pos2(c.x - thickness / 2.0, edge.top() + GRIP_INSET),
            pos2(c.x + thickness / 2.0, edge.bottom() - GRIP_INSET),
        )
    } else {
        Rect::from_min_max(
            pos2(edge.left() + GRIP_INSET, c.y - thickness / 2.0),
            pos2(edge.right() - GRIP_INSET, c.y + thickness / 2.0),
        )
    };
    if rect.is_positive() {
        painter.rect_filled(rect, thickness / 2.0, color);
    }
}
