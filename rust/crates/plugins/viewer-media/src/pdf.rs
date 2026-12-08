//! The PDF viewer: page images from poppler, rendered off the UI thread.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use boo_plugin::egui::{self, Key, ScrollArea, TextureHandle, TextureOptions, Ui, Vec2};
use boo_plugin::poll::{waker, Task};
use boo_plugin::style::{Button, ButtonSize, Icon, Space, Type, UiExt};
use boo_plugin::ui::{Edge, ZoomStep};
use boo_plugin::{ui as kit, PluginContext, Theme};

use crate::tools::{self, PdfInfo, TempDir};

const DPI: u32 = 144;
const CACHE: usize = 8;
const ZOOM_STEP: f32 = 1.25;

/// The 0-based page to show for a saved `index`, kept inside the document.
pub fn clamp_page(index: i64, pages: usize) -> usize {
    usize::try_from(index.max(0)).unwrap_or(0).min(pages.saturating_sub(1))
}

/// The cached page farthest from `current`, to drop once the cache is full.
pub fn evict(cached: impl Iterator<Item = usize>, current: usize, limit: usize) -> Option<usize> {
    let pages: Vec<usize> = cached.collect();
    if pages.len() < limit {
        return None;
    }
    pages.into_iter().max_by_key(|p| p.abs_diff(current))
}

pub struct PdfTab {
    pub path: PathBuf,
    dir: Option<Arc<TempDir>>,
    info: Option<Result<PdfInfo, String>>,
    loading: Option<Task<Result<PdfInfo, String>>>,
    page: usize,
    saved_page: i64,
    /// Multiplier of the fit-width size.
    zoom: f32,
    pages: HashMap<usize, TextureHandle>,
    errors: HashMap<usize, String>,
    rendering: Option<(usize, Task<Result<egui::ColorImage, String>>)>,
}

impl PdfTab {
    pub fn new(path: PathBuf, page_index: i64, zoom: f64) -> Self {
        let zoom = if zoom.is_finite() && zoom > 0.0 { (zoom as f32).clamp(0.25, 4.0) } else { 1.0 };
        Self {
            path,
            dir: TempDir::new("pdf").ok().map(Arc::new),
            info: None,
            loading: None,
            page: 0,
            saved_page: page_index,
            zoom,
            pages: HashMap::new(),
            errors: HashMap::new(),
            rendering: None,
        }
    }

    fn reload(&mut self) {
        let (path, saved, zoom) = (self.path.clone(), self.page as i64, self.zoom);
        *self = Self::new(path, saved, f64::from(zoom));
    }

    /// The page and zoom to save, once the document is open.
    pub fn saved(&self) -> Option<(i64, f64)> {
        (self.page_count() > 0).then(|| (self.page as i64, f64::from(self.zoom)))
    }

    fn page_count(&self) -> usize {
        self.info.as_ref().and_then(|i| i.as_ref().ok()).map_or(0, |i| i.pages)
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if self.info.is_none() && self.loading.is_none() {
            let path = self.path.clone();
            self.loading = Some(Task::spawn(Some(waker(ctx)), move || tools::pdf_info(&path)));
        }
        if let Some(info) = self.loading.as_mut().and_then(Task::take) {
            self.loading = None;
            if let Ok(info) = &info {
                self.page = clamp_page(self.saved_page, info.pages);
            }
            self.info = Some(info);
        }
        if let Some((page, task)) = self.rendering.as_mut() {
            if let Some(result) = task.take() {
                let page = *page;
                self.rendering = None;
                match result {
                    Ok(image) => {
                        if let Some(old) = evict(self.pages.keys().copied(), self.page, CACHE) {
                            self.pages.remove(&old);
                        }
                        let texture = ctx.load_texture(format!("pdf-page-{page}"), image, TextureOptions::LINEAR);
                        self.pages.insert(page, texture);
                    }
                    Err(error) => {
                        self.errors.insert(page, error);
                    }
                }
            }
        }
        let wanted = self.page;
        if self.page_count() > 0
            && self.rendering.is_none()
            && !self.pages.contains_key(&wanted)
            && !self.errors.contains_key(&wanted)
        {
            match &self.dir {
                Some(dir) => {
                    let (path, dir) = (self.path.clone(), Arc::clone(dir));
                    let task = Task::spawn(Some(waker(ctx)), move || {
                        tools::render_pdf_page(&path, wanted + 1, DPI, dir.path())
                    });
                    self.rendering = Some((wanted, task));
                }
                None => {
                    self.errors.insert(wanted, "Could not create a temporary folder.".into());
                }
            }
        }
    }

    fn go(&mut self, page: usize) {
        self.page = page.min(self.page_count().saturating_sub(1));
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        let theme = cx.theme.clone();
        self.poll(ui.ctx());
        self.toolbar(ui, &theme, cx);
        match &self.info {
            None => {
                kit::viewer_loading(ui, &theme, "Opening document…");
                return;
            }
            Some(Err(error)) => {
                let (error, path) = (error.clone(), self.path.to_string_lossy().into_owned());
                kit::viewer_failed(ui, &theme, "Can't show this PDF", &error, |ui| {
                    if ui.add(Button::secondary("Open with default app").size(ButtonSize::Sm)).clicked() {
                        cx.host.open_external(&path);
                    }
                });
                return;
            }
            Some(Ok(_)) => {}
        }
        self.keys(ui);
        let page = self.page;
        if let Some(texture) = self.pages.get(&page) {
            let size = texture.resolution_vec2();
            let page_rect = ui.available_rect_before_wrap();
            let fit = Vec2::new(page_rect.width(), page_rect.height()) - Vec2::splat(2.0 * Space::XL);
            let width = (fit.x.min(fit.y * size.x / size.y.max(1.0))).max(50.0) * self.zoom;
            let shown = Vec2::new(width, width * size.y / size.x.max(1.0));
            let canvas = ui.painter_at(page_rect);
            canvas.rect_filled(page_rect, 0.0, theme.background);
            ScrollArea::both().auto_shrink(false).id_salt(("pdf", page)).show(ui, |ui| {
                let room = Vec2::new(ui.available_width().max(shown.x + 2.0 * Space::XL), shown.y + 2.0 * Space::XL);
                let (area, _) = ui.allocate_exact_size(room, egui::Sense::hover());
                let rect = egui::Rect::from_center_size(area.center(), shown);
                kit::paint_page(ui.painter(), &theme, rect);
                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                ui.painter().image(texture.id(), rect, uv, egui::Color32::WHITE);
            });
        } else if let Some(error) = self.errors.get(&page).cloned() {
            kit::viewer_failed(ui, &theme, &format!("Can't show page {}", page + 1), &error, |ui| {
                self.details(ui, &theme);
            });
        } else {
            kit::viewer_loading(ui, &theme, &format!("Rendering page {}…", page + 1));
        }
    }

    fn details(&self, ui: &mut Ui, theme: &Theme) {
        let Some(Ok(info)) = &self.info else { return };
        egui::Grid::new(ui.make_persistent_id("pdf-info")).num_columns(2).spacing([Space::LG, Space::XS]).show(
            ui,
            |ui| {
                let mut row = |key: &str, value: String| {
                    ui.label(Type::Caption.rich(key).color(theme.text_tertiary));
                    ui.label(Type::Caption.rich(value).color(theme.text_secondary));
                    ui.end_row();
                };
                row("Pages", info.pages.to_string());
                row("Size", kit::human_bytes(info.bytes));
                if let Some(title) = &info.title {
                    row("Title", title.clone());
                }
                if let Some(size) = &info.page_size {
                    row("Page size", size.clone());
                }
                if let Some(producer) = &info.producer {
                    row("Producer", producer.clone());
                }
            },
        );
    }

    fn keys(&mut self, ui: &mut Ui) {
        if ui.ctx().memory(|m| m.focused().is_some()) {
            return;
        }
        let (mut next, mut prev, mut zoom_in, mut zoom_out, mut fit) = (false, false, false, false, false);
        ui.input_mut(|i| {
            use egui::Modifiers as M;
            next = i.consume_key(M::NONE, Key::ArrowRight) || i.consume_key(M::NONE, Key::PageDown);
            prev = i.consume_key(M::NONE, Key::ArrowLeft) || i.consume_key(M::NONE, Key::PageUp);
            zoom_in = i.consume_key(M::COMMAND, Key::Plus) || i.consume_key(M::COMMAND, Key::Equals);
            zoom_out = i.consume_key(M::COMMAND, Key::Minus);
            fit = i.consume_key(M::COMMAND, Key::Num0);
        });
        if next {
            self.go(self.page + 1);
        }
        if prev {
            self.go(self.page.saturating_sub(1));
        }
        if zoom_in {
            self.zoom = (self.zoom * ZOOM_STEP).min(4.0);
        }
        if zoom_out {
            self.zoom = (self.zoom / ZOOM_STEP).max(0.25);
        }
        if fit {
            self.zoom = 1.0;
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, theme: &Theme, cx: &mut PluginContext) {
        let pages = self.page_count();
        let path = self.path.to_string_lossy().into_owned();
        kit::bar(ui, theme, Edge::Top, |ui| {
            if pages > 0 {
                if ui
                    .add_enabled(
                        self.page > 0,
                        Button::icon_only(Icon::ChevronLeft).tooltip("Previous page (\u{2190})"),
                    )
                    .clicked()
                {
                    self.go(self.page.saturating_sub(1));
                }
                let label = format!("{} / {pages}", self.page + 1);
                ui.label(Type::MonoCaption.rich(label).color(theme.text_secondary));
                let next = Button::icon_only(Icon::ChevronRight).tooltip("Next page (\u{2192})");
                if ui.add_enabled(self.page + 1 < pages, next).clicked() {
                    self.go(self.page + 1);
                }
                kit::bar_divider(ui, theme);
                match kit::zoom_control(ui, theme, self.zoom, "Fit page (\u{2318}0)") {
                    Some(ZoomStep::In) => self.zoom = (self.zoom * ZOOM_STEP).min(4.0),
                    Some(ZoomStep::Out) => self.zoom = (self.zoom / ZOOM_STEP).max(0.25),
                    Some(ZoomStep::Reset) => self.zoom = 1.0,
                    None => {}
                }
                let fit = Button::plain("Fit").size(ButtonSize::Sm).selected(self.zoom == 1.0);
                if ui.add(fit.tooltip("Fit page (\u{2318}0)")).clicked() {
                    self.zoom = 1.0;
                }
                kit::bar_divider(ui, theme);
            }
            kit::file_actions(ui, cx.host, &path);
            if ui.icon_button(Icon::RefreshCw, "Reload").clicked() {
                self.reload();
            }
            if let Some(Ok(info)) = &self.info {
                kit::bar_end(ui, |ui| {
                    let text = match &info.title {
                        Some(title) => format!("{title}  \u{00b7}  {}", kit::human_bytes(info.bytes)),
                        None => kit::human_bytes(info.bytes),
                    };
                    kit::bar_caption(ui, theme, &text);
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_pages_stay_in_the_document() {
        assert_eq!(clamp_page(-3, 10), 0);
        assert_eq!(clamp_page(4, 10), 4);
        assert_eq!(clamp_page(40, 10), 9);
        assert_eq!(clamp_page(2, 0), 0);
    }

    #[test]
    fn eviction_drops_the_farthest_page() {
        assert_eq!(evict([1, 2, 3].into_iter(), 2, 8), None);
        assert_eq!(evict([0, 1, 9, 5].into_iter(), 4, 4), Some(9));
    }
}
