//! The video viewer: a poster frame and facts, playback in the default player.

use std::path::PathBuf;
use std::sync::Arc;

use boo_plugin::egui::{self, TextureHandle, TextureOptions, Ui};
use boo_plugin::poll::{waker, Task};
use boo_plugin::style::{paint_icon, Button, ButtonSize, Icon, Space};
use boo_plugin::ui::Edge;
use boo_plugin::{ui as kit, PluginContext};

use crate::cast::format_time;
use crate::tools::{self, TempDir, VideoInfo};

pub struct VideoTab {
    pub path: PathBuf,
    dir: Option<Arc<TempDir>>,
    loading: Option<Task<VideoInfo>>,
    info: Option<VideoInfo>,
    poster: Option<TextureHandle>,
}

impl VideoTab {
    pub fn new(path: PathBuf) -> Self {
        Self { path, dir: TempDir::new("video").ok().map(Arc::new), loading: None, info: None, poster: None }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if self.info.is_none() && self.loading.is_none() {
            let (path, dir) = (self.path.clone(), self.dir.clone());
            self.loading = Some(Task::spawn(Some(waker(ctx)), move || match dir {
                Some(dir) => tools::video_info(&path, dir.path()),
                None => VideoInfo {
                    bytes: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                    note: Some("Could not create a temporary folder.".into()),
                    ..VideoInfo::default()
                },
            }));
        }
        if let Some(mut info) = self.loading.as_mut().and_then(Task::take) {
            self.loading = None;
            if let Some(image) = info.poster.take() {
                self.poster = Some(ctx.load_texture("video-poster", image, TextureOptions::LINEAR));
            }
            self.info = Some(info);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut PluginContext) {
        let theme = cx.theme.clone();
        self.poll(ui.ctx());
        let path = self.path.to_string_lossy().into_owned();
        kit::bar(ui, &theme, Edge::Top, |ui| {
            if ui
                .add(Button::plain("Play").icon(Icon::Play).size(ButtonSize::Sm).tooltip("Open in default player"))
                .clicked()
            {
                cx.host.open_external(&path);
            }
            kit::bar_divider(ui, &theme);
            kit::file_actions(ui, cx.host, &path);
            if let Some(info) = &self.info {
                kit::bar_end(ui, |ui| kit::bar_caption(ui, &theme, &facts(info)));
            }
        });
        let Some(info) = &self.info else {
            kit::viewer_loading(ui, &theme, "Reading video…");
            return;
        };
        let Some(poster) = &self.poster else {
            let reason = info.note.clone().unwrap_or_else(|| "Boo has no frame of this video to show.".into());
            kit::viewer_failed(ui, &theme, "No preview", &reason, |ui| {
                if ui.add(Button::secondary("Open in default player").icon(Icon::Play).size(ButtonSize::Sm)).clicked() {
                    cx.host.open_external(&path);
                }
            });
            return;
        };
        let area = ui.available_rect_before_wrap();
        ui.advance_cursor_after_rect(area);
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, theme.background);
        let stage = area.shrink(Space::XXL);
        let size = poster.resolution_vec2();
        let scale = (stage.width() / size.x.max(1.0)).min(stage.height() / size.y.max(1.0)).min(1.0);
        let rect = egui::Rect::from_center_size(stage.center(), size * scale.max(0.01));
        let click = ui.interact(rect, ui.make_persistent_id("video-poster"), egui::Sense::click());
        kit::paint_page(&painter, &theme, rect);
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(poster.id(), rect, uv, egui::Color32::WHITE);
        // A play disc over the frame; brighter under the pointer.
        let hovered = click.hovered();
        let radius = (rect.width().min(rect.height()) * 0.12).clamp(18.0, 36.0);
        painter.circle_filled(rect.center(), radius, egui::Color32::from_black_alpha(if hovered { 170 } else { 120 }));
        let icon = (radius * 0.9).round();
        let nudge = egui::vec2(radius * 0.08, 0.0);
        paint_icon(&painter, rect.center() + nudge, Icon::Play, icon, egui::Color32::WHITE);
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if click.on_hover_text("Open in default player").clicked() {
            cx.host.open_external(&path);
        }
    }
}

/// Duration, resolution, codec and size, the ones that are known.
fn facts(info: &VideoInfo) -> String {
    let mut parts = Vec::new();
    if let Some(duration) = info.duration {
        parts.push(format_time(duration));
    }
    if let Some((w, h)) = info.size {
        parts.push(format!("{w} \u{00d7} {h}"));
    }
    if let Some(codec) = &info.codec {
        parts.push(codec.clone());
    }
    parts.push(kit::human_bytes(info.bytes));
    parts.join("  \u{00b7}  ")
}
