//! The frame-time HUD (View > Toggle Frame HUD, Cmd+Opt+F) and the
//! `BOO_FRAME_LOG=1` log: once a second, the same numbers on stderr.
//!
//! Work is eframe's `cpu_usage`: the previous frame's UI and paint time, without
//! the wait for vsync. Interval is the time between two frames painted back to
//! back (an idle gap longer than [`BUSY_GAP`] is not counted), which shows
//! missed refreshes the work time does not.

use eframe::egui;

use crate::frame_stats::FrameStats;

/// Frames further apart than this are idle, not slow.
const BUSY_GAP: f64 = 0.25;

#[derive(Default)]
pub struct FrameHud {
    work: FrameStats,
    interval: FrameStats,
    last_frame: Option<f64>,
    pub visible: bool,
    /// Logs to stderr (`BOO_FRAME_LOG=1`).
    log: bool,
    last_log: f64,
}

impl FrameHud {
    pub fn from_env() -> Self {
        let log = std::env::var("BOO_FRAME_LOG").is_ok_and(|v| !v.is_empty() && v != "0");
        FrameHud { log, ..FrameHud::default() }
    }

    pub fn toggle(&mut self, ctx: &egui::Context) {
        self.visible = !self.visible;
        ctx.request_repaint();
    }

    /// Counts the frame that starts now; call once at the top of the frame.
    pub fn begin(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let now = ctx.input(|i| i.time);
        if let Some(cpu) = frame.info().cpu_usage {
            self.work.record(now, cpu * 1000.0);
        }
        if let Some(last) = self.last_frame.replace(now) {
            let gap = now - last;
            if gap < BUSY_GAP {
                self.interval.record(now, (gap * 1000.0) as f32);
            }
        }
        if self.log && now - self.last_log >= 1.0 {
            self.last_log = now;
            let interval = self.interval.summary();
            eprintln!(
                "boo-frame: work {}  interval p50 {:.2} ms p99 {:.2} ms",
                self.work.summary(),
                interval.p50,
                interval.p99
            );
        }
    }

    /// Draws the HUD in the window's top right corner, when it is on.
    pub fn show(&self, ctx: &egui::Context) {
        if !self.visible {
            return;
        }
        let work = self.work.summary();
        let interval = self.interval.summary();
        let text = format!(
            "{} fps\nwork p50 {:.2} ms  p99 {:.2} ms\n>16.7 ms {}/{}\ninterval p50 {:.2} ms  p99 {:.2} ms",
            work.fps, work.p50, work.p99, work.over, work.frames, interval.p50, interval.p99
        );
        egui::Area::new(egui::Id::unique("boo-frame-hud"))
            .order(egui::Order::Tooltip)
            .anchor(
                egui::Align2::RIGHT_TOP,
                egui::vec2(-boo_plugin::style::Space::LG, boo_plugin::style::Space::XXL * 2.0),
            )
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(egui::Color32::from_black_alpha(200))
                    .corner_radius(boo_plugin::style::Radius::CONTROL)
                    .inner_margin(boo_plugin::style::Space::MD)
                    .show(ui, |ui| {
                        let color = if work.over > 0 { egui::Color32::LIGHT_RED } else { egui::Color32::LIGHT_GREEN };
                        ui.label(boo_plugin::style::Type::MonoCaption.rich(text).color(color));
                    });
            });
    }
}
