//! The chrome every content viewer shares, so image, PDF, video, cast,
//! Markdown and editor tabs look alike: a [`bar`] of controls along the top
//! (or bottom), a centred [`viewer_loading`] or [`viewer_failed`] state, and
//! a [`paint_page`] frame for a picture or page on the canvas.

use egui::{pos2, vec2, Align, Color32, CornerRadius, Layout, Rect, Sense, Stroke, Ui, UiBuilder};

use crate::host::{Host, ToastKind};
use crate::style::{Icon, IconSize, Radius, Size, Space, Type, UiExt};
use crate::theme::Theme;

/// A viewer bar's height.
pub const BAR_HEIGHT: f32 = 36.0;
/// The width of [`zoom_control`]'s percentage, so the buttons stay put.
const ZOOM_LABEL_WIDTH: f32 = 48.0;

/// Which side of the viewer a [`bar`] sits on: its hairline faces the content.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
}

/// A full-width strip of controls, left to right and centred on one line,
/// with a hairline between it and the content. Put trailing items in
/// [`bar_end`].
pub fn bar<R>(ui: &mut Ui, theme: &Theme, edge: Edge, add: impl FnOnce(&mut Ui) -> R) -> R {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAR_HEIGHT), Sense::hover());
    let y = match edge {
        Edge::Top => rect.bottom() - Size::HAIRLINE / 2.0,
        Edge::Bottom => rect.top() + Size::HAIRLINE / 2.0,
    };
    ui.painter().hline(rect.x_range(), y, Stroke::new(Size::HAIRLINE, theme.separator));
    let inner = rect.shrink2(vec2(Space::SM, 0.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    child.spacing_mut().item_spacing.x = Space::XXS;
    add(&mut child)
}

/// The rest of a [`bar`], filled from the right edge.
pub fn bar_end<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.with_layout(Layout::right_to_left(Align::Center), add).inner
}

/// A short vertical hairline between groups of a [`bar`].
pub fn bar_divider(ui: &mut Ui, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(vec2(Space::MD + Size::HAIRLINE, IconSize::STANDARD), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), Stroke::new(Size::HAIRLINE, theme.separator));
}

/// A muted caption in a [`bar`] that shortens with an ellipsis when the bar
/// is narrow. Call it last, inside [`bar_end`].
pub fn bar_caption(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.add(egui::Label::new(Type::Caption.rich(text).color(theme.text_tertiary)).truncate());
}

/// What [`zoom_control`] asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomStep {
    In,
    Out,
    /// The percentage was clicked: back to the fitted size.
    Reset,
}

/// Zoom out, the zoom as a percentage (a click resets it, `reset` is its
/// tooltip) and zoom in.
pub fn zoom_control(ui: &mut Ui, theme: &Theme, scale: f32, reset: &str) -> Option<ZoomStep> {
    let mut step = None;
    if ui.icon_button(Icon::Minus, "Zoom out (\u{2318}-)").clicked() {
        step = Some(ZoomStep::Out);
    }
    let (rect, response) = ui.allocate_exact_size(vec2(ZOOM_LABEL_WIDTH, Size::CONTROL_SM), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, Radius::corners(Radius::CONTROL), theme.hover_fill);
    }
    let color = if response.hovered() { theme.foreground } else { theme.text_secondary };
    let text = format!("{:.0}%", scale * 100.0);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, Type::MonoCaption.font(), color);
    if response.on_hover_text(reset).clicked() {
        step = Some(ZoomStep::Reset);
    }
    if ui.icon_button(Icon::Plus, "Zoom in (\u{2318}+)").clicked() {
        step = Some(ZoomStep::In);
    }
    step
}

/// Open with the default app, reveal in the file manager, copy the path.
pub fn file_actions(ui: &mut Ui, host: &mut dyn Host, path: &str) {
    if ui.icon_button(Icon::ExternalLink, "Open with default app").clicked() {
        host.open_external(path);
    }
    if ui.icon_button(Icon::Folder, "Reveal in file manager").clicked() {
        host.reveal(path);
    }
    if ui.icon_button(Icon::Copy, "Copy path").clicked() {
        host.copy(path);
        host.toast_kind("Copied", ToastKind::Success);
    }
}

/// A spinner over a muted line, centred in the space left.
pub fn viewer_loading(ui: &mut Ui, theme: &Theme, text: &str) {
    centred(ui, |ui| {
        ui.add(egui::Spinner::new().size(IconSize::HERO).color(theme.text_tertiary));
        ui.add_space(Space::SM);
        ui.label(Type::Body.rich(text).color(theme.text_secondary));
    });
}

/// A file that could not be shown, centred: an alert icon, `title` and the
/// wrapped `reason`. The caller may add buttons under it in `then`.
pub fn viewer_failed(ui: &mut Ui, theme: &Theme, title: &str, reason: &str, then: impl FnOnce(&mut Ui)) {
    centred(ui, |ui| {
        let icon = egui::RichText::new(Icon::CircleAlert.char().to_string())
            .font(Icon::font(IconSize::HERO))
            .color(theme.error.gamma_multiply(0.85));
        ui.label(icon);
        ui.add_space(Space::SM);
        ui.label(Type::BodyStrong.rich(title).color(theme.text));
        if !reason.is_empty() {
            ui.add_space(Space::XXS);
            ui.add(egui::Label::new(Type::Caption.rich(reason).color(theme.text_secondary)).wrap());
        }
        ui.add_space(Space::MD);
        then(ui);
    });
}

/// Lays `add` out top-down and centred, a little above the middle of the
/// space left, and takes all of that space.
fn centred(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let rect = ui.available_rect_before_wrap();
    let top = rect.top() + (rect.height() * 0.4 - 2.0 * Space::XXL).max(Space::XL);
    let width = (rect.width() - 2.0 * Space::XL).clamp(0.0, 420.0);
    let area = Rect::from_min_max(
        pos2(rect.center().x - width / 2.0, top),
        pos2(rect.center().x + width / 2.0, rect.bottom()),
    );
    ui.scope_builder(UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
    ui.advance_cursor_after_rect(rect);
}

/// A soft shadow and a hairline around a picture or page at `rect`. Paint
/// it before the content, then the content over it.
pub fn paint_page(painter: &egui::Painter, theme: &Theme, rect: Rect) {
    let shadow = egui::epaint::Shadow {
        offset: [0, Space::XXS as i8],
        blur: Space::LG as u8,
        spread: 0,
        color: Color32::from_black_alpha(if theme.dark { 90 } else { 35 }),
    };
    painter.add(shadow.as_shape(rect, CornerRadius::ZERO));
    let ring = rect.expand(Size::HAIRLINE);
    painter.rect_stroke(ring, CornerRadius::ZERO, Stroke::new(Size::HAIRLINE, theme.border), egui::StrokeKind::Inside);
}
