//! The welcome's drawing: the app icon in vector form, and the few controls
//! its cards need (buttons, a segmented picker, key caps, step dots), all in
//! theme tokens so they read in light and dark themes.

use boo_plugin::style::{Button, ButtonSize, Radius, Segmented, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke};

use super::super::Tokens;

/// The icon's coordinates are in a 512-point square.
const ICON_GRID: f32 = 512.0;
/// The tile's corner radius, as a share of its side.
const TILE_ROUNDING: f32 = 0.225;
/// The ghost: dome centre and radius, the body's bottom, the teeth's tips.
const DOME: (f32, f32, f32) = (256.0, 245.0, 123.0);
const BODY_BOTTOM: f32 = 355.0;
const TEETH_BOTTOM: f32 = 385.0;
/// Each tooth as `(left, right, tip x)` along the body's bottom.
const TEETH: [(f32, f32, f32); 4] =
    [(133.0, 174.0, 133.0), (174.0, 256.0, 215.0), (256.0, 338.0, 297.0), (338.0, 379.0, 379.0)];
/// The eyes: x of each, top and bottom, and stroke width.
const EYES: ([f32; 2], f32, f32, f32) = ([203.0, 309.0], 207.0, 267.0, 26.0);
/// Points along the dome.
const DOME_SEGMENTS: usize = 24;

/// Boo's icon in `rect` (a square): a rounded tile with the ghost cut out
/// of it. `alpha` fades the whole icon.
pub fn icon(painter: &Painter, rect: Rect, t: &Tokens, alpha: f32) {
    let side = rect.width().min(rect.height());
    let rect = Rect::from_center_size(rect.center(), vec2(side, side));
    let tile = t.text.gamma_multiply(alpha);
    let ghost = t.window.gamma_multiply(alpha);
    painter.rect_filled(rect, side * TILE_ROUNDING, tile);

    let at = |x: f32, y: f32| rect.min + vec2(x, y) * (side / ICON_GRID);
    let (cx, cy, r) = DOME;
    // The dome and the body as one convex outline, clockwise from the left.
    let mut outline: Vec<Pos2> = (0..=DOME_SEGMENTS)
        .map(|i| {
            let angle = std::f32::consts::PI * (1.0 + i as f32 / DOME_SEGMENTS as f32);
            at(cx + r * angle.cos(), cy + r * angle.sin())
        })
        .collect();
    outline.push(at(cx + r, BODY_BOTTOM));
    outline.push(at(cx - r, BODY_BOTTOM));
    painter.add(Shape::convex_polygon(outline, ghost, Stroke::NONE));
    for (left, right, tip) in TEETH {
        let points = vec![at(left, BODY_BOTTOM), at(right, BODY_BOTTOM), at(tip, TEETH_BOTTOM)];
        painter.add(Shape::convex_polygon(points, ghost, Stroke::NONE));
    }
    let (xs, top, bottom, width) = EYES;
    let width = width * side / ICON_GRID;
    for x in xs {
        let (a, b) = (at(x, top), at(x, bottom));
        painter.line_segment([a, b], Stroke::new(width, tile));
        painter.circle_filled(a, width / 2.0, tile);
        painter.circle_filled(b, width / 2.0, tile);
    }
}

/// A card button: `primary` fills it with the accent.
pub fn button(ui: &mut egui::Ui, label: &str, primary: bool) -> egui::Response {
    let button = if primary { Button::primary(label) } else { Button::secondary(label) };
    ui.add(button.size(ButtonSize::Lg)).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A row of options with one picked; returns the one clicked.
pub fn segmented(ui: &mut egui::Ui, options: &[&str], picked: Option<usize>) -> Option<usize> {
    let mut value = picked;
    let mut control = Segmented::new(&mut value).size(ButtonSize::Md).full_width();
    for (i, label) in options.iter().enumerate() {
        control = control.option(Some(i), *label);
    }
    let response = ui.add(control).on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.changed() {
        value
    } else {
        None
    }
}

/// A shortcut in a key cap, right-aligned at `right` on the line `mid`.
pub fn key_cap(painter: &Painter, t: &Tokens, label: &str, right: f32, mid: f32) -> Rect {
    let galley = painter.layout_no_wrap(label.to_string(), Type::MonoCaption.font(), t.text_dim);
    let size = galley.size() + 2.0 * vec2(Space::SM, Space::XXS);
    let rect = Rect::from_min_size(pos2(right - size.x, mid - size.y / 2.0), size);
    painter.rect(rect, Radius::SM, t.control, Stroke::new(Size::HAIRLINE, t.border), egui::StrokeKind::Inside);
    painter.galley(rect.center() - galley.size() / 2.0, galley, t.text_dim);
    rect
}

/// One dot per step, the current one in the accent; returns the width used.
pub fn step_dots(painter: &Painter, t: &Tokens, left: f32, mid: f32, count: usize, current: usize) -> f32 {
    let r = Size::DOT / 4.0 + 1.0;
    let pitch = 2.0 * r + Space::SM;
    for i in 0..count {
        let color = if i == current { t.accent } else { t.text_faint };
        painter.circle_filled(pos2(left + r + pitch * i as f32, mid), r, color);
    }
    pitch * count as f32 - Space::SM
}

/// `color` at `alpha` of full opacity (a dim from an opaque token).
pub fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ghost_sits_inside_its_tile_and_is_symmetric() {
        let (cx, cy, r) = DOME;
        assert!(cx - r >= 0.0 && cx + r <= ICON_GRID && cy - r >= 0.0 && TEETH_BOTTOM <= ICON_GRID);
        assert!((cx - ICON_GRID / 2.0).abs() < 1e-3);
        for (left, right, tip) in TEETH {
            assert!(left < right && (left..=right).contains(&tip));
        }
        // Mirror images: each tooth has a twin across the centre line.
        for (i, (left, right, tip)) in TEETH.iter().enumerate() {
            let (l, r, t) = TEETH[TEETH.len() - 1 - i];
            assert!((left - (ICON_GRID - r)).abs() < 1e-3 && (right - (ICON_GRID - l)).abs() < 1e-3);
            assert!((tip - (ICON_GRID - t)).abs() < 1e-3);
        }
        let ([a, b], ..) = EYES;
        assert!((a + b - ICON_GRID).abs() < 1e-3);
    }

    #[test]
    fn alpha_keeps_the_color() {
        let c = with_alpha(Color32::from_rgb(10, 20, 30), 0.5);
        let [r, g, b, a] = c.to_srgba_unmultiplied();
        assert_eq!((a, r.abs_diff(10) <= 1, g.abs_diff(20) <= 1, b.abs_diff(30) <= 1), (128, true, true, true));
        assert_eq!(with_alpha(Color32::WHITE, 2.0).a(), 255);
    }
}
