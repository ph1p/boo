//! PDF, video and asciinema cast content viewers

mod cast;
mod pdf;
mod player;
mod screen;
mod tools;
mod video;

use std::collections::HashMap;
use std::path::PathBuf;

use boo_plugin::egui::Ui;
use boo_plugin::{ContentState, ContentType, ContentViewer, Id, PluginContext, Registry};

use pdf::PdfTab;
use player::CastTab;
use video::VideoTab;

/// Adds this crate's contributions to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_viewer(CastViewer::default());
    registry.add_viewer(PdfViewer::default());
    registry.add_viewer(VideoViewer::default());
}

/// Replays asciinema recordings.
#[derive(Default)]
pub struct CastViewer {
    tabs: HashMap<Id, CastTab>,
}

impl ContentViewer for CastViewer {
    fn id(&self) -> &'static str {
        "cast"
    }

    fn handles(&self, kind: ContentType) -> bool {
        kind == ContentType::CastPlayer
    }

    fn show(&mut self, ui: &mut Ui, tab: Id, state: &ContentState, cx: &mut PluginContext) {
        let ContentState::CastPlayer(cast) = state else { return };
        let path = PathBuf::from(&cast.file_path);
        let entry = self.tabs.entry(tab).or_insert_with(|| CastTab::new(path.clone()));
        if entry.path != path {
            *entry = CastTab::new(path);
        }
        entry.show(ui, cx);
    }

    fn closed(&mut self, tab: Id) {
        self.tabs.remove(&tab);
    }
}

/// Shows PDF pages rendered by poppler.
#[derive(Default)]
pub struct PdfViewer {
    tabs: HashMap<Id, PdfTab>,
}

impl ContentViewer for PdfViewer {
    fn id(&self) -> &'static str {
        "pdf"
    }

    fn handles(&self, kind: ContentType) -> bool {
        kind == ContentType::PdfViewer
    }

    fn show(&mut self, ui: &mut Ui, tab: Id, state: &ContentState, cx: &mut PluginContext) {
        let ContentState::PdfViewer(pdf) = state else { return };
        let path = PathBuf::from(&pdf.file_path);
        let entry = self.tabs.entry(tab).or_insert_with(|| PdfTab::new(path.clone(), pdf.page_index, pdf.zoom));
        if entry.path != path {
            *entry = PdfTab::new(path, pdf.page_index, pdf.zoom);
        }
        entry.show(ui, cx);
        if let Some((page_index, zoom)) = entry.saved() {
            if (page_index, zoom) != (pdf.page_index, pdf.zoom) {
                let mut next = pdf.clone();
                (next.page_index, next.zoom) = (page_index, zoom);
                cx.host.set_content(tab, ContentState::PdfViewer(next));
            }
        }
    }

    fn closed(&mut self, tab: Id) {
        self.tabs.remove(&tab);
    }
}

/// Shows a video's poster frame and facts.
#[derive(Default)]
pub struct VideoViewer {
    tabs: HashMap<Id, VideoTab>,
}

impl ContentViewer for VideoViewer {
    fn id(&self) -> &'static str {
        "video"
    }

    fn handles(&self, kind: ContentType) -> bool {
        kind == ContentType::VideoPlayer
    }

    fn show(&mut self, ui: &mut Ui, tab: Id, state: &ContentState, cx: &mut PluginContext) {
        let ContentState::VideoPlayer(video) = state else { return };
        let path = PathBuf::from(&video.file_path);
        let entry = self.tabs.entry(tab).or_insert_with(|| VideoTab::new(path.clone()));
        if entry.path != path {
            *entry = VideoTab::new(path);
        }
        entry.show(ui, cx);
    }

    fn closed(&mut self, tab: Id) {
        self.tabs.remove(&tab);
    }
}
