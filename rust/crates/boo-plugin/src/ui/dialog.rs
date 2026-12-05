//! A small modal dialog: a title, a few labelled fields and a footer of
//! buttons ([`Dialog`]).

use egui::{vec2, Align, Color32, Key, Layout, Response, Sense, Stroke, Ui};

use crate::style::{Button, ButtonSize, Radius, Size, Space, Type};
use crate::theme::Theme;

/// The width of a dialog's content.
pub const DIALOG_WIDTH: f32 = 300.0;

/// The side of a colour [`swatch`].
pub const SWATCH: f32 = Size::CONTROL_SM;

/// How a [`Dialog`] ended this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Still open.
    Open,
    /// The primary button or Enter.
    Confirm,
    /// Cancel, Escape or a click outside.
    Cancel,
}

/// A modal dialog.
///
/// # Rules
///
/// - **Card.** [`Theme::raised`] on a dimmed backdrop, [`Radius::ISLAND`]
///   corners, a [`Theme::separator`] hairline and a soft shadow; content
///   inset [`Space::XL`] on every side, [`DIALOG_WIDTH`] wide.
/// - **Title.** [`Type::Title`], sentence case, a verb or the thing edited
///   ("Edit Workspace"). An optional subtitle in [`Type::Caption`] and
///   [`Theme::text_secondary`] says what it applies to.
/// - **Fields.** Each starts with a [`label`] ([`Type::Caption`],
///   [`Theme::text_secondary`]) [`Space::XS`] above it; fields are
///   [`Space::LG`] apart. Text input is a [`text_field`] at [`Size::CONTROL`];
///   colours are a row of [`swatch`]es.
/// - **Footer.** [`Space::XL`] below the last field, right-aligned:
///   Cancel ([`Button::secondary`]) then the primary action
///   ([`Button::primary`]) rightmost, both [`ButtonSize::Lg`]. The primary
///   label is a verb ("Save", "Create"); it is disabled while the input is
///   invalid. Enter confirms, Escape and a click outside cancel.
#[must_use = "call `show` to draw the dialog"]
pub struct Dialog<'a> {
    id: egui::Id,
    title: &'a str,
    subtitle: Option<&'a str>,
    primary: &'a str,
    enabled: bool,
}

impl<'a> Dialog<'a> {
    pub fn new(id: &'static str, title: &'a str) -> Self {
        Self { id: egui::Id::unique(id), title, subtitle: None, primary: "Save", enabled: true }
    }

    /// A line under the title: what the dialog applies to.
    pub fn subtitle(mut self, subtitle: &'a str) -> Self {
        self.subtitle = Some(subtitle);
        self
    }

    /// The primary button's label (default "Save").
    pub fn primary(mut self, label: &'a str) -> Self {
        self.primary = label;
        self
    }

    /// Whether the primary action may run now.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Draws the dialog with `body` between the title and the footer.
    pub fn show(self, ctx: &egui::Context, body: impl FnOnce(&mut Ui, &Theme)) -> Outcome {
        let theme = Theme::of(ctx);
        let mut outcome = Outcome::Open;
        let shadow = egui::epaint::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(90) };
        let frame = egui::Frame::new()
            .fill(theme.raised)
            .stroke(Stroke::new(1.0, theme.separator))
            .corner_radius(Radius::corners(Radius::ISLAND))
            .inner_margin(Space::margin(Space::XL))
            .shadow(shadow);
        let modal = egui::Modal::new(self.id).frame(frame).show(ctx, |ui| {
            ui.set_width(DIALOG_WIDTH);
            ui.spacing_mut().item_spacing = vec2(Space::SM, 0.0);
            ui.label(Type::Title.rich(self.title).color(theme.text));
            if let Some(subtitle) = self.subtitle {
                ui.add_space(Space::XXS);
                ui.label(Type::Caption.rich(subtitle).color(theme.text_secondary));
            }
            ui.add_space(Space::LG);
            body(ui, &theme);
            ui.add_space(Space::XL);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let primary = ui.add_enabled(self.enabled, Button::primary(self.primary).size(ButtonSize::Lg));
                let cancel = ui.add(Button::secondary("Cancel").size(ButtonSize::Lg));
                let enter = ui.input(|i| i.key_pressed(Key::Enter));
                if self.enabled && (primary.clicked() || enter) {
                    outcome = Outcome::Confirm;
                } else if cancel.clicked() {
                    outcome = Outcome::Cancel;
                }
            });
        });
        if outcome == Outcome::Open && (modal.should_close() || ctx.input(|i| i.key_pressed(Key::Escape))) {
            outcome = Outcome::Cancel;
        }
        outcome
    }
}

/// A field label, [`Space::XS`] above its field.
pub fn label(ui: &mut Ui, theme: &Theme, text: &str) -> Response {
    let response = ui.label(Type::Caption.rich(text).color(theme.text_secondary));
    ui.add_space(Space::XS);
    response
}

/// A one-line text input, full width and [`Size::CONTROL`] tall.
pub fn text_field(ui: &mut Ui, text: &mut String, hint: &str) -> Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(Type::Control.rich(hint))
            .font(Type::Control.font())
            .margin(Space::margin_xy(Space::MD, Space::SM))
            .min_size(vec2(0.0, Size::CONTROL))
            .desired_width(f32::INFINITY),
    )
}

/// A colour to pick: a filled dot, ringed when `selected`. `None` is "no
/// colour": a hollow dot with a slash.
pub fn swatch(ui: &mut Ui, theme: &Theme, color: Option<Color32>, selected: bool, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(SWATCH, SWATCH), Sense::click());
    let painter = ui.painter_at(rect.expand(Size::ACTIVE_RING));
    let center = rect.center();
    let radius = SWATCH / 2.0 - Size::ACTIVE_RING - Space::XXS;
    if selected {
        painter.circle_stroke(
            center,
            SWATCH / 2.0 - Size::ACTIVE_RING / 2.0,
            Stroke::new(Size::ACTIVE_RING, theme.text),
        );
    } else if response.hovered() {
        painter.circle_stroke(
            center,
            SWATCH / 2.0 - Size::ACTIVE_RING / 2.0,
            Stroke::new(Size::ACTIVE_RING, theme.separator),
        );
    }
    match color {
        Some(fill) => {
            painter.circle_filled(center, radius, fill);
        }
        None => {
            let stroke = Stroke::new(1.5, theme.text_tertiary);
            painter.circle_stroke(center, radius - 0.75, stroke);
            let d = (radius - 0.75) * std::f32::consts::FRAC_1_SQRT_2;
            painter.line_segment([center + vec2(-d, d), center + vec2(d, -d)], stroke);
        }
    }
    response.on_hover_text(Type::Body.rich(label))
}

/// A row of [`swatch`]es; returns the index clicked this frame.
pub fn swatches(
    ui: &mut Ui,
    theme: &Theme,
    colors: &[(Option<Color32>, String)],
    selected: Option<usize>,
) -> Option<usize> {
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::XS;
        for (i, (color, label)) in colors.iter().enumerate() {
            if swatch(ui, theme, *color, selected == Some(i), label).clicked() {
                picked = Some(i);
            }
        }
    });
    picked
}
