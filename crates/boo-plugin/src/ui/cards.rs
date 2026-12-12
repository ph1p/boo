//! Framed blocks and one-line states: [`loading`], [`card`], [`notice`],
//! [`error_card`] and [`empty_state`].

use egui::{vec2, Frame, RichText, Stroke, Ui};

use crate::style::{Button, ButtonSize, Icon, IconSize, Radius, Size, Space, Type};
use crate::theme::Theme;

/// The error card's fill: the error colour at this alpha.
pub const ERROR_FILL_ALPHA: f32 = 0.12;
/// The error card's hairline: the error colour at this alpha.
pub const ERROR_STROKE_ALPHA: f32 = 0.4;

/// A small spinner and a muted line of text, on one line.
pub fn loading(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::SM;
        ui.add(egui::Spinner::new().size(IconSize::INLINE).color(theme.muted));
        ui.label(Type::Body.rich(text).color(theme.text_secondary));
    });
}

/// A full-width framed block: `surface` fill, `border` hairline,
/// [`Radius::CONTROL`] corners and a [`Space::MD`] inner margin. Returns what
/// `add` returns.
pub fn card<R>(ui: &mut Ui, theme: &Theme, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(theme.surface)
        .stroke(Stroke::new(Size::HAIRLINE, theme.border))
        .corner_radius(Radius::CONTROL)
        .inner_margin(Space::margin(Space::MD))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A [`card`] with a [`Type::BodyStrong`] title, a muted wrapped body and an
/// optional secondary button. True when the button was clicked.
pub fn notice(ui: &mut Ui, theme: &Theme, title: &str, body: &str, action: Option<&str>) -> bool {
    card(ui, theme, |ui| {
        ui.spacing_mut().item_spacing.y = Space::XS;
        ui.label(Type::BodyStrong.rich(title).color(theme.foreground));
        if !body.is_empty() {
            ui.add(egui::Label::new(Type::Body.rich(body).color(theme.text_secondary)).wrap());
        }
        match action {
            Some(label) => {
                ui.add_space(Space::XS);
                ui.add(Button::secondary(label).size(ButtonSize::Sm)).clicked()
            }
            None => false,
        }
    })
}

/// A failure on an error-tinted card: icon, wrapped text and, when
/// `dismissible`, a close button. True when it was dismissed.
pub fn error_card(ui: &mut Ui, theme: &Theme, text: &str, dismissible: bool) -> bool {
    let mut dismiss = false;
    Frame::new()
        .fill(theme.error.gamma_multiply(ERROR_FILL_ALPHA))
        .stroke(Stroke::new(Size::HAIRLINE, theme.error.gamma_multiply(ERROR_STROKE_ALPHA)))
        .corner_radius(Radius::INNER)
        .inner_margin(Space::margin_xy(Space::MD, Space::SM))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = Space::SM;
                let icon = RichText::new(Icon::CircleAlert.char().to_string())
                    .font(Icon::font(IconSize::STANDARD))
                    .color(theme.error);
                ui.label(icon);
                let reserve = if dismissible { Size::CONTROL_SM + Space::SM } else { 0.0 };
                let width = (ui.available_width() - reserve).max(0.0);
                ui.allocate_ui_with_layout(vec2(width, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.add(egui::Label::new(Type::Body.rich(text).color(theme.text)).wrap());
                });
                if dismissible {
                    let close =
                        Button::icon_only(Icon::X).square(Size::CONTROL_SM, IconSize::INLINE).tooltip("Dismiss");
                    dismiss = ui.add(close).clicked();
                }
            });
        });
    dismiss
}

/// A centred empty state (styleguide "Empty state"): a hero icon in
/// `text_tertiary`, a `BodyStrong` title and one short `Caption` line of
/// help, wrapped. The caller adds the buttons under it: a large primary
/// first, then a secondary.
pub fn empty_state(ui: &mut Ui, theme: &Theme, icon: Icon, title: &str, body: &str) {
    ui.add_space(Space::XL);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = Space::XS;
        let glyph = RichText::new(icon.char().to_string()).font(Icon::font(IconSize::HERO)).color(theme.text_tertiary);
        ui.label(glyph);
        ui.add_space(Space::XS);
        ui.label(Type::BodyStrong.rich(title).color(theme.text));
        if !body.is_empty() {
            ui.add(egui::Label::new(Type::Caption.rich(body).color(theme.text_secondary)).wrap());
        }
    });
}
