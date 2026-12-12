//! Zoom and pan state of an image view, free of egui widgets.

use boo_plugin::egui::{Rect, Vec2};

pub const MIN_ZOOM: f32 = 0.02;
pub const MAX_ZOOM: f32 = 40.0;
const STEP: f32 = 1.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    /// Image pixels per point; `None` fits the image to the view.
    pub scale: Option<f32>,
    /// Offset of the image center from the view center, in points.
    pub pan: Vec2,
}

impl Default for Zoom {
    fn default() -> Self {
        Self { scale: None, pan: Vec2::ZERO }
    }
}

/// Scale that shows all of `image` in `view`, never above 1:1.
pub fn fit_scale(image: Vec2, view: Vec2) -> f32 {
    if image.x <= 0.0 || image.y <= 0.0 {
        return 1.0;
    }
    (view.x / image.x).min(view.y / image.y).min(1.0).clamp(MIN_ZOOM, MAX_ZOOM)
}

impl Zoom {
    /// From a saved zoom: zero or less means fit.
    pub fn restored(saved: f64) -> Self {
        let scale = (saved > 0.0).then(|| (saved as f32).clamp(MIN_ZOOM, MAX_ZOOM));
        Self { scale, pan: Vec2::ZERO }
    }

    pub fn effective(&self, image: Vec2, view: Vec2) -> f32 {
        self.scale.unwrap_or_else(|| fit_scale(image, view))
    }

    /// Multiplies the scale by `factor`, keeping the image point under
    /// `anchor` (relative to the view center) in place.
    pub fn zoom_by(&mut self, factor: f32, anchor: Vec2, image: Vec2, view: Vec2) {
        let old = self.effective(image, view);
        let new = (old * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let ratio = new / old;
        self.pan = anchor - (anchor - self.pan) * ratio;
        self.scale = Some(new);
        self.clamp_pan(image, view);
    }

    pub fn zoom_in(&mut self, image: Vec2, view: Vec2) {
        self.zoom_by(STEP, Vec2::ZERO, image, view);
    }

    pub fn zoom_out(&mut self, image: Vec2, view: Vec2) {
        self.zoom_by(1.0 / STEP, Vec2::ZERO, image, view);
    }

    pub fn fit(&mut self) {
        *self = Self::default();
    }

    pub fn actual_size(&mut self) {
        *self = Self { scale: Some(1.0), pan: Vec2::ZERO };
    }

    pub fn pan_by(&mut self, delta: Vec2, image: Vec2, view: Vec2) {
        self.pan += delta;
        self.clamp_pan(image, view);
    }

    /// Keeps the image from leaving the view: a smaller image stays
    /// centered on that axis, a larger one cannot pull its edge inside.
    fn clamp_pan(&mut self, image: Vec2, view: Vec2) {
        let shown = image * self.effective(image, view);
        let slack = ((shown - view) / 2.0).max(Vec2::ZERO);
        self.pan = self.pan.clamp(-slack, slack);
    }

    /// Where the image is drawn inside `view`.
    pub fn rect(&self, image: Vec2, view: Rect) -> Rect {
        let size = image * self.effective(image, view.size());
        Rect::from_center_size(view.center() + self.pan, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: Vec2 = Vec2::new(400.0, 200.0);
    const VIEW: Vec2 = Vec2::new(200.0, 200.0);

    #[test]
    fn fits_without_upscaling() {
        assert_eq!(fit_scale(IMAGE, VIEW), 0.5);
        assert_eq!(fit_scale(Vec2::new(10.0, 10.0), VIEW), 1.0);
        assert_eq!(Zoom::restored(0.0).scale, None);
        assert_eq!(Zoom::restored(100.0).scale, Some(MAX_ZOOM));
    }

    #[test]
    fn zoom_keeps_anchor_and_clamps() {
        let mut zoom = Zoom::default();
        zoom.zoom_by(2.0, Vec2::new(50.0, 0.0), IMAGE, VIEW);
        assert_eq!(zoom.scale, Some(1.0));
        // The point 50pt right of center stays there: pan = 50 - 50 * 2.
        assert_eq!(zoom.pan, Vec2::new(-50.0, 0.0));
        zoom.pan_by(Vec2::new(-500.0, 30.0), IMAGE, VIEW);
        assert_eq!(zoom.pan, Vec2::new(-100.0, 0.0));
        for _ in 0..100 {
            zoom.zoom_out(IMAGE, VIEW);
        }
        assert_eq!(zoom.scale, Some(MIN_ZOOM));
        assert_eq!(zoom.pan, Vec2::ZERO);
        zoom.actual_size();
        let rect = zoom.rect(IMAGE, Rect::from_min_size(boo_plugin::egui::Pos2::ZERO, VIEW));
        assert_eq!(rect.size(), IMAGE);
        assert_eq!(rect.center(), boo_plugin::egui::pos2(100.0, 100.0));
    }
}
