//! Image content viewer: fit, zoom and pan, decoded off the UI thread.

mod decode;
mod zoom;

use std::collections::HashMap;
use std::path::PathBuf;

use boo_plugin::egui::{
    self, Color32, ColorImage, CursorIcon, Key, Modifiers, Rect, Sense, TextureHandle, TextureOptions, Ui, Vec2,
};
use boo_plugin::poll::{waker, Task};
use boo_plugin::style::{Button, ButtonSize, Icon, Space, UiExt};
use boo_plugin::ui::{Edge, ZoomStep};
use boo_plugin::{ui as kit, ContentState, ContentType, ContentViewer, Id, PluginContext, Registry, Theme};

pub use decode::{decode, Decoded};
pub use zoom::{fit_scale, Zoom, MAX_ZOOM, MIN_ZOOM};

/// Adds this crate's contributions to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_viewer(ImageViewer::default());
}

#[derive(Default)]
pub struct ImageViewer {
    tabs: HashMap<Id, ImageTab>,
}

impl ContentViewer for ImageViewer {
    fn id(&self) -> &'static str {
        "image"
    }

    fn handles(&self, kind: ContentType) -> bool {
        kind == ContentType::ImageViewer
    }

    fn show(&mut self, ui: &mut Ui, tab: Id, state: &ContentState, cx: &mut PluginContext) {
        let ContentState::ImageViewer(image) = state else { return };
        let path = PathBuf::from(&image.file_path);
        let entry = self.tabs.entry(tab).or_insert_with(|| ImageTab::new(path.clone(), image.zoom));
        if entry.path != path {
            *entry = ImageTab::new(path, image.zoom);
        }
        entry.show(ui, tab, cx);
        // 0 saves "fit"; any other value is the scale.
        let zoom = entry.zoom.scale.map_or(0.0, f64::from);
        if zoom != image.zoom {
            let mut next = image.clone();
            next.zoom = zoom;
            cx.host.set_content(tab, ContentState::ImageViewer(next));
        }
    }

    fn closed(&mut self, tab: Id) {
        self.tabs.remove(&tab);
    }
}

struct Info {
    original: [u32; 2],
    format: String,
    bytes: u64,
}

struct ImageTab {
    path: PathBuf,
    loading: Option<Task<Result<Decoded, String>>>,
    texture: Option<TextureHandle>,
    info: Option<Info>,
    error: Option<String>,
    zoom: Zoom,
}

impl ImageTab {
    fn new(path: PathBuf, zoom: f64) -> Self {
        Self { path, loading: None, texture: None, info: None, error: None, zoom: Zoom::restored(zoom) }
    }

    fn reload(&mut self) {
        self.texture = None;
        self.info = None;
        self.error = None;
        self.loading = None;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if self.texture.is_none() && self.error.is_none() && self.loading.is_none() {
            let path = self.path.clone();
            let max = ctx.input(|i| i.max_texture_side);
            self.loading = Some(Task::spawn(Some(waker(ctx)), move || decode(&path, max)));
        }
        let Some(result) = self.loading.as_mut().and_then(Task::take) else { return };
        self.loading = None;
        match result {
            Ok(decoded) => {
                let image = ColorImage::from_rgba_unmultiplied(decoded.size, &decoded.rgba);
                let name = format!("boo-image:{}", self.path.display());
                self.texture = Some(ctx.load_texture(name, image, TextureOptions::LINEAR));
                self.info = Some(Info { original: decoded.original, format: decoded.format, bytes: decoded.bytes });
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn show(&mut self, ui: &mut Ui, tab: Id, cx: &mut PluginContext) {
        self.poll(ui.ctx());
        let theme = cx.theme.clone();
        let image_size =
            self.info.as_ref().map_or(Vec2::splat(1.0), |i| Vec2::new(i.original[0] as f32, i.original[1] as f32));
        // The stage is what remains below the toolbar; measured a frame late is fine.
        let view_id = ui.make_persistent_id(("boo-image-view", tab.0));
        let view_size = ui.data(|d| d.get_temp::<Vec2>(view_id)).unwrap_or(ui.available_size());
        self.toolbar(ui, &theme, cx, image_size, view_size);

        if let Some(error) = self.error.clone() {
            let path = self.path.to_string_lossy().to_string();
            kit::viewer_failed(ui, &theme, "Can't show this image", &error, |ui| {
                if ui.add(Button::secondary("Open with default app").size(ButtonSize::Sm)).clicked() {
                    cx.host.open_external(&path);
                }
            });
            return;
        }
        let Some(texture) = self.texture.clone() else {
            kit::viewer_loading(ui, &theme, "Loading image…");
            return;
        };

        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        // A margin keeps the fitted image off the edges.
        let stage = rect.shrink(Space::XL);
        ui.data_mut(|d| d.insert_temp(view_id, stage.size()));
        let view = stage.size();
        if response.hovered() {
            let (zoom, scroll, pointer) =
                ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta(), i.pointer.hover_pos()));
            let anchor = pointer.map_or(Vec2::ZERO, |p| p - stage.center());
            if zoom != 1.0 {
                self.zoom.zoom_by(zoom, anchor, image_size, view);
            } else if scroll != Vec2::ZERO {
                self.zoom.pan_by(scroll, image_size, view);
            }
            self.keys(ui, image_size, view);
        }
        if response.dragged() {
            self.zoom.pan_by(response.drag_delta(), image_size, view);
        }
        let grab = if response.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab };
        let shown = self.zoom.rect(image_size, stage).size();
        if response.hovered() && (shown.x > view.x || shown.y > view.y) {
            ui.ctx().set_cursor_icon(grab);
        }
        if response.double_clicked() {
            if self.zoom.scale.is_none() {
                let anchor = response.interact_pointer_pos().map_or(Vec2::ZERO, |p| p - stage.center());
                let factor = 1.0 / self.zoom.effective(image_size, view);
                self.zoom.zoom_by(factor, anchor, image_size, view);
            } else {
                self.zoom.fit();
            }
        }

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme.background);
        let target = self.zoom.rect(image_size, stage);
        kit::paint_page(&painter, &theme, target);
        checkerboard(&painter, target.intersect(rect), &theme);
        let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(texture.id(), target, uv, Color32::WHITE);
    }

    fn keys(&mut self, ui: &mut Ui, image: Vec2, view: Vec2) {
        let (zoom_in, zoom_out, fit, actual) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::Plus) || i.consume_key(Modifiers::COMMAND, Key::Equals),
                i.consume_key(Modifiers::COMMAND, Key::Minus),
                i.consume_key(Modifiers::COMMAND, Key::Num0),
                i.consume_key(Modifiers::COMMAND, Key::Num1),
            )
        });
        if zoom_in {
            self.zoom.zoom_in(image, view);
        }
        if zoom_out {
            self.zoom.zoom_out(image, view);
        }
        if fit {
            self.zoom.fit();
        }
        if actual {
            self.zoom.actual_size();
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, theme: &Theme, cx: &mut PluginContext, image: Vec2, view: Vec2) {
        let path = self.path.to_string_lossy().to_string();
        kit::bar(ui, theme, Edge::Top, |ui| {
            ui.add_enabled_ui(self.texture.is_some(), |ui| {
                let scale = self.zoom.effective(image, view);
                match kit::zoom_control(ui, theme, scale, "Fit (\u{2318}0)") {
                    Some(ZoomStep::In) => self.zoom.zoom_in(image, view),
                    Some(ZoomStep::Out) => self.zoom.zoom_out(image, view),
                    Some(ZoomStep::Reset) => self.zoom.fit(),
                    None => {}
                }
                let fit = Button::plain("Fit").size(ButtonSize::Sm).selected(self.zoom.scale.is_none());
                if ui.add(fit.tooltip("Fit (\u{2318}0)")).clicked() {
                    self.zoom.fit();
                }
                let actual = Button::plain("1:1").size(ButtonSize::Sm).selected(self.zoom.scale == Some(1.0));
                if ui.add(actual.tooltip("Actual size (\u{2318}1)")).clicked() {
                    self.zoom.actual_size();
                }
            });
            kit::bar_divider(ui, theme);
            if self.info.as_ref().is_some_and(|info| info.format == "SVG")
                && ui.icon_button(Icon::Pencil, "Edit source").clicked()
            {
                cx.host.open_in_editor(&path);
            }
            kit::file_actions(ui, cx.host, &path);
            if ui.icon_button(Icon::RefreshCw, "Reload").clicked() {
                self.reload();
            }
            if let Some(info) = &self.info {
                kit::bar_end(ui, |ui| {
                    let text = format!(
                        "{} \u{00d7} {}  \u{00b7}  {}  \u{00b7}  {}",
                        info.original[0],
                        info.original[1],
                        info.format,
                        kit::human_bytes(info.bytes)
                    );
                    kit::bar_caption(ui, theme, &text);
                });
            }
        });
    }
}

/// A light/dark checkerboard behind transparent pixels.
fn checkerboard(painter: &egui::Painter, rect: Rect, theme: &Theme) {
    if !rect.is_positive() {
        return;
    }
    const CELL: f32 = 8.0;
    painter.rect_filled(rect, 0.0, theme.surface);
    let cols = (rect.width() / CELL).ceil() as usize;
    let rows = (rect.height() / CELL).ceil() as usize;
    if cols * rows > 40_000 {
        return;
    }
    let dark = theme.border.gamma_multiply(0.35);
    for row in 0..rows {
        for col in (row % 2..cols).step_by(2) {
            let min = rect.min + Vec2::new(col as f32 * CELL, row as f32 * CELL);
            let cell = Rect::from_min_size(min, Vec2::splat(CELL)).intersect(rect);
            painter.rect_filled(cell, 0.0, dark);
        }
    }
}
