//! Frames and small helpers the windows share.

use boo_plugin::egui::{self, Color32, FontId, Frame, Stroke, Ui};
use boo_plugin::style::{Radius, Space, Type};
use boo_plugin::{Shortcut, Theme};

/// The frame of a floating window or modal, in theme colors.
pub fn frame(theme: &Theme) -> Frame {
    Frame::new()
        .fill(theme.surface)
        .stroke(Stroke::new(1.0, theme.border))
        .corner_radius(Radius::corners(Radius::ISLAND))
        .inner_margin(Space::margin(Space::LG))
        .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(90) })
}

/// Sets the window's text and widget colors from `theme`.
pub fn apply_visuals(ui: &mut Ui, theme: &Theme) {
    let visuals = ui.visuals_mut();
    visuals.override_text_color = Some(theme.foreground);
    visuals.selection.bg_fill = theme.accent.gamma_multiply(0.45);
    visuals.hyperlink_color = theme.accent;
    visuals.extreme_bg_color = theme.background;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, theme.border);
    visuals.widgets.hovered.weak_bg_fill = theme.highlight;
    visuals.widgets.active.weak_bg_fill = theme.highlight;
}

/// The label of a [`Shortcut`] spec for this platform; `None` if it does
/// not parse.
pub fn shortcut_label(spec: &str) -> Option<String> {
    Shortcut::parse(spec).map(|s| s.label(cfg!(target_os = "macos")))
}

/// A window title in the window body (the windows have no title bar).
pub fn title(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(Type::Title.rich(text).color(theme.foreground));
}

/// Secondary text.
pub fn muted(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(Type::Body.rich(text).color(theme.text_secondary));
}

/// A key cap: a shortcut label in a rounded box.
pub fn key_cap(ui: &mut Ui, theme: &Theme, label: &str) {
    Frame::new()
        .fill(theme.highlight)
        .stroke(Stroke::new(1.0, theme.border))
        .corner_radius(Radius::corners(Radius::SM))
        .inner_margin(Space::margin_xy(Space::SM, Space::XXS))
        .show(ui, |ui| {
            ui.label(Type::MonoBody.rich(label).color(theme.foreground));
        });
}

/// Whether Escape was pressed this frame (consumed).
pub fn escape(ui: &mut Ui) -> bool {
    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
}

/// `text` with the chars at `indices` in the accent color.
pub fn highlighted(text: &str, indices: &[usize], theme: &Theme, font: FontId) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for (i, c) in text.chars().enumerate() {
        let hit = indices.contains(&i);
        let color = if hit { theme.accent } else { theme.foreground };
        let mut buf = [0u8; 4];
        job.append(c.encode_utf8(&mut buf), 0.0, egui::TextFormat::simple(font.clone(), color));
    }
    job
}

/// A palette or history row ([`Size::CONTROL`](boo_plugin::style::Size::CONTROL)).
pub const MATCH_ROW_HEIGHT: f32 = boo_plugin::style::Size::CONTROL;

/// A full-width clickable row: a label with its matched chars highlighted
/// and a right-aligned detail (a shortcut or a time).
pub fn match_row(
    ui: &mut Ui,
    theme: &Theme,
    label: &str,
    indices: &[usize],
    detail: &str,
    selected: bool,
) -> egui::Response {
    let size = egui::vec2(ui.available_width(), MATCH_ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        if selected {
            painter.rect_filled(rect, Radius::CONTROL, theme.accent.gamma_multiply(0.35));
        } else if response.hovered() {
            painter.rect_filled(rect, Radius::CONTROL, theme.highlight);
        }
        let detail_width = if detail.is_empty() {
            0.0
        } else {
            let galley = painter.layout_no_wrap(detail.to_string(), Type::Body.font(), theme.text_secondary);
            let w = galley.size().x;
            painter.galley(
                egui::pos2(rect.right() - Space::MD - w, rect.center().y - galley.size().y / 2.0),
                galley,
                theme.text_secondary,
            );
            w + Space::XL
        };
        let first_line = label.lines().next().unwrap_or_default();
        let job = highlighted(first_line, indices, theme, Type::Control.font());
        let galley = painter.layout_job(job);
        let clip = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right() - detail_width, rect.bottom()));
        painter.with_clip_rect(clip).galley(
            egui::pos2(rect.left() + Space::MD, rect.center().y - galley.size().y / 2.0),
            galley,
            theme.foreground,
        );
    }
    response
}

/// Runs one headless egui pass, dropping its texture updates (egui asserts
/// they are handled).
#[cfg(test)]
pub fn test_pass(ctx: &egui::Context, input: egui::RawInput, ui: impl FnMut(&egui::Context)) {
    ctx.run_pass(input, ui).textures_delta.clear();
}
