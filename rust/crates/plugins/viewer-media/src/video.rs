//! The video viewer: a poster frame and facts, playback in the default player.

use std::path::PathBuf;
use std::sync::Arc;

use boo_plugin::egui::{self, TextureHandle, TextureOptions, Ui, Vec2};
use boo_plugin::poll::{waker, Task};
use boo_plugin::style::{Button, Icon, Space, Type};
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
        ui.horizontal(|ui| {
            if ui.add(Button::secondary("Open in default player").icon(Icon::Play)).clicked() {
                cx.host.open_external(&path);
            }
            if kit::tool_button(ui, Icon::Folder, "Reveal in file manager").clicked() {
                cx.host.reveal(&path);
            }
            if kit::tool_button(ui, Icon::Copy, "Copy path").clicked() {
                cx.host.copy(&path);
                cx.host.toast_kind("Copied", boo_plugin::ToastKind::Success);
            }
        });
        ui.separator();
        let Some(info) = &self.info else {
            kit::empty(ui, &theme, "Reading video…");
            return;
        };
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if let Some(poster) = &self.poster {
                let size = poster.resolution_vec2();
                let width = ui.available_width().min(size.x).max(50.0);
                let shown = Vec2::new(width, width * size.y / size.x.max(1.0));
                ui.vertical_centered(|ui| {
                    let response = ui
                        .add(egui::Image::from_texture((poster.id(), shown)).sense(egui::Sense::click()))
                        .on_hover_text("Open in default player");
                    if response.clicked() {
                        cx.host.open_external(&path);
                    }
                });
            } else if let Some(note) = &info.note {
                kit::empty(ui, &theme, note);
            }
            ui.add_space(Space::MD);
            kit::section(ui, &theme, "Video");
            egui::Grid::new(ui.make_persistent_id("video-info")).num_columns(2).show(ui, |ui| {
                let mut row = |key: &str, value: String| {
                    ui.label(Type::Body.rich(key).color(theme.text_secondary));
                    ui.label(value);
                    ui.end_row();
                };
                if let Some(duration) = info.duration {
                    row("Duration", format_time(duration));
                }
                if let Some((w, h)) = info.size {
                    row("Resolution", format!("{w} \u{00d7} {h}"));
                }
                if let Some(codec) = &info.codec {
                    row("Codec", codec.clone());
                }
                row("Size", kit::human_bytes(info.bytes));
            });
            ui.add_space(Space::MD);
            let note = "Boo does not play video inline yet. Open it in your default player.";
            ui.label(Type::Caption.rich(note).color(theme.text_secondary));
        });
    }
}
