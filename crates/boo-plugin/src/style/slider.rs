//! A slider drawn like NSSlider: a thin rail, the part before the knob in
//! the accent color, a round light knob with a soft shadow, and the value
//! as plain text after it. A drag or a click on the rail sets the value;
//! with focus, the arrow keys step it.
//!
//! ```ignore
//! let mut size = 14.0;
//! if ui.add(Slider::new(&mut size, 8.0..=32.0).step(0.5).format(|v| format!("{v:.1} pt"))).changed() {}
//! ```

use std::ops::RangeInclusive;

use egui::{pos2, vec2, Color32, Rect, Response, Sense, Stroke, Ui, Widget, WidgetInfo};

use super::{Size, Space, Type};
use crate::theme::Theme;

/// The knob's diameter.
pub const KNOB: f32 = Size::CONTROL_SM - Space::SM;
/// The rail's thickness (NSSlider draws a 4 pt rail).
const RAIL: f32 = Space::XS;

/// A horizontal slider over an `f64`; `changed()` when the value moves.
#[must_use = "add it with `ui.add(slider)`"]
pub struct Slider<'a> {
    value: &'a mut f64,
    range: RangeInclusive<f64>,
    step: f64,
    width: Option<f32>,
    format: Box<dyn Fn(f64) -> String + 'a>,
}

impl<'a> Slider<'a> {
    pub fn new(value: &'a mut f64, range: RangeInclusive<f64>) -> Self {
        Self { value, range, step: 0.0, width: None, format: Box::new(|v| format!("{v}")) }
    }

    /// Snaps the value to multiples of `step` from the range's start; 0 is
    /// continuous. The arrow keys move one step (a hundredth of the range
    /// when continuous).
    pub fn step(mut self, step: f64) -> Self {
        self.step = step.max(0.0);
        self
    }

    /// The whole width, value text included; by default the available width.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// How the value is written after the rail.
    pub fn format(mut self, format: impl Fn(f64) -> String + 'a) -> Self {
        self.format = Box::new(format);
        self
    }

    /// `value` clamped to the range and snapped to the step.
    pub fn snap(&self, value: f64) -> f64 {
        let (min, max) = (*self.range.start(), *self.range.end());
        let value = value.clamp(min, max);
        if self.step > 0.0 {
            (min + ((value - min) / self.step).round() * self.step).clamp(min, max)
        } else {
            value
        }
    }

    /// Where `value` sits along the range, 0 to 1.
    fn fraction(&self, value: f64) -> f32 {
        let (min, max) = (*self.range.start(), *self.range.end());
        if max > min {
            ((value - min) / (max - min)).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

impl Widget for Slider<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let theme = Theme::of(ui.ctx());
        let font = Type::Control.font();
        // The value column fits the widest of the ends, so the rail does not
        // jump as the text grows.
        let painter = ui.painter().clone();
        let text_width = [*self.range.start(), *self.range.end(), *self.value]
            .iter()
            .map(|&v| painter.layout_no_wrap((self.format)(v), font.clone(), Color32::PLACEHOLDER).size().x)
            .fold(0.0, f32::max);
        let width = self.width.unwrap_or_else(|| ui.available_width()).max(KNOB * 4.0 + text_width);
        let (rect, mut response) = ui.allocate_exact_size(vec2(width, Size::CONTROL_SM), Sense::click_and_drag());
        let track = rect.with_max_x(rect.right() - text_width - Space::MD);
        // The knob's center travels between these, so it never leaves the rail.
        let (left, right) = (track.left() + KNOB / 2.0, track.right() - KNOB / 2.0);

        let before = *self.value;
        if let Some(pointer) = response.interact_pointer_pos() {
            if response.is_pointer_button_down_on() || response.clicked() {
                let t = ((pointer.x - left) / (right - left).max(1.0)).clamp(0.0, 1.0) as f64;
                let (min, max) = (*self.range.start(), *self.range.end());
                *self.value = self.snap(min + t * (max - min));
            }
        }
        if response.has_focus() {
            let delta = ui.input(|i| {
                (i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::ArrowUp)) as i32
                    - (i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::ArrowDown)) as i32
            });
            if delta != 0 {
                let step = if self.step > 0.0 { self.step } else { (self.range.end() - self.range.start()) / 100.0 };
                *self.value = self.snap(*self.value + delta as f64 * step);
            }
        }
        if *self.value != before {
            response.mark_changed();
        }
        response.widget_info(|| WidgetInfo::slider(true, *self.value, ""));

        if ui.is_rect_visible(rect) {
            let mid = rect.center().y;
            let x = left + (right - left) * self.fraction(*self.value);
            let rail = Rect::from_min_max(
                pos2(left - RAIL / 2.0, mid - RAIL / 2.0),
                pos2(right + RAIL / 2.0, mid + RAIL / 2.0),
            );
            let empty = if theme.dark { Color32::from_white_alpha(40) } else { Color32::from_black_alpha(28) };
            painter.rect_filled(rail, RAIL / 2.0, empty);
            painter.rect_filled(rail.with_max_x(x), RAIL / 2.0, theme.accent);

            let center = pos2(x, mid);
            let r = KNOB / 2.0;
            let pressed = response.is_pointer_button_down_on();
            painter.circle_filled(
                center + vec2(0.0, 0.5),
                r + 0.5,
                Color32::from_black_alpha(if theme.dark { 90 } else { 45 }),
            );
            let knob = match (theme.dark, pressed) {
                (true, false) => Color32::from_gray(214),
                (true, true) => Color32::from_gray(188),
                (false, false) => Color32::WHITE,
                (false, true) => Color32::from_gray(236),
            };
            painter.circle_filled(center, r, knob);
            if !theme.dark {
                painter.circle_stroke(center, r, Stroke::new(0.5, Color32::from_black_alpha(30)));
            }
            if response.has_focus() {
                painter.circle_stroke(center, r + 2.0, Stroke::new(2.0, theme.focus_ring));
            }

            let galley = painter.layout_no_wrap((self.format)(*self.value), font, theme.text_secondary);
            painter.galley(pos2(rect.right() - text_width, mid - galley.size().y / 2.0), galley, theme.text_secondary);
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_clamps_and_rounds_to_the_step() {
        let mut v = 0.0;
        let slider = Slider::new(&mut v, 8.0..=32.0).step(0.5);
        assert_eq!(slider.snap(14.26), 14.5);
        assert_eq!(slider.snap(40.0), 32.0);
        assert_eq!(slider.snap(-1.0), 8.0);
        let mut w = 0.0;
        assert_eq!(Slider::new(&mut w, 0.0..=1.0).snap(0.333), 0.333);
    }
}
