//! The modal sheet every dialog shares ([`Dialog`]): a symbol, a bold
//! title, a line of secondary text, optional fields and a footer of buttons.
//! Confirmations ("Close workspace?") and small forms ("Save Workspace as
//! Recipe", "New Agent Task") are the same component.

use egui::{vec2, Align, Color32, Key, Layout, Margin, Response, Sense, Stroke, Ui};

use crate::style::{paint_icon, Button, ButtonSize, Icon, Radius, Size, Space, Type};
use crate::theme::Theme;

/// The width of a dialog's content.
pub const DIALOG_WIDTH: f32 = 300.0;

/// The width of a confirmation's content: room for the symbol beside the text.
pub const ALERT_WIDTH: f32 = 340.0;

/// The side of the symbol badge left of the title.
pub const BADGE: f32 = 40.0;

/// The narrowest footer button, so "OK" is not a sliver.
pub const BUTTON_MIN_WIDTH: f32 = 80.0;

/// The height a dialog window opens at, before it fits its content.
const WINDOW_START_HEIGHT: f32 = 180.0;

/// The tallest a dialog gets, and the share of the screen it may take when
/// that is less. Past it the fields scroll; head and footer stay in view.
const MAX_HEIGHT: f32 = 800.0;
const SCREEN_SHARE: f32 = 0.8;

/// The fields keep this much height on the smallest screens.
const MIN_BODY_HEIGHT: f32 = 120.0;

/// A message scrolls past this height.
const MESSAGE_HEIGHT: f32 = 240.0;

/// Room for a field's focus halo above and below the fields.
const HALO_ROOM: f32 = Space::XS;

/// The side of a colour [`swatch`].
pub const SWATCH: f32 = Size::CONTROL_SM;

/// How a [`Dialog`] ended this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Still open.
    Open,
    /// The primary button or Return.
    Confirm,
    /// The alternate button on the footer's left ("Don't Save").
    Alternate,
    /// Cancel, Escape or a click outside.
    Cancel,
}

/// What the user did this frame, for [`decide`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Input {
    pub primary: bool,
    pub alternate: bool,
    pub cancel: bool,
    /// Return without Shift or Option (Shift+Return is a newline in a
    /// multi-line field).
    pub enter: bool,
    /// Escape or a click on the backdrop.
    pub dismissed: bool,
}

/// The outcome of one frame. A clicked button wins over Return, so Return
/// on a focused Cancel cancels; Return runs the primary only while enabled.
pub fn decide(enabled: bool, input: Input) -> Outcome {
    if enabled && input.primary {
        Outcome::Confirm
    } else if input.alternate {
        Outcome::Alternate
    } else if input.cancel {
        Outcome::Cancel
    } else if enabled && input.enter {
        Outcome::Confirm
    } else if input.dismissed {
        Outcome::Cancel
    } else {
        Outcome::Open
    }
}

/// Whether this frame's keys confirm: Return, but not Shift+Return or
/// Option+Return (those type a newline).
pub fn enter_pressed(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift && !i.modifiers.alt)
}

/// The card every modal draws on: [`Theme::raised`], a [`Theme::separator`]
/// hairline, [`Radius::ISLAND`] corners, a soft shadow, content inset
/// [`Space::XXL`] (bottom [`Space::XL`]).
pub fn card_frame(theme: &Theme) -> egui::Frame {
    let shadow = egui::epaint::Shadow {
        offset: [0, Space::MD as i8],
        blur: (Space::XXL + Space::LG) as u8,
        spread: 0,
        color: Color32::from_black_alpha(if theme.dark { 110 } else { 45 }),
    };
    let inset =
        Margin { left: Space::XXL as i8, right: Space::XXL as i8, top: Space::XXL as i8, bottom: Space::XXL as i8 };
    egui::Frame::new()
        .fill(theme.raised)
        .stroke(Stroke::new(1.0, theme.separator))
        .corner_radius(Radius::corners(Radius::ISLAND))
        .inner_margin(inset)
        .shadow(shadow)
}

/// An in-window modal on the [`card_frame`] over the [`scrim`], for sheets
/// that are not a [`Dialog`] (no title head or button footer, such as the
/// keyboard shortcut sheet). Use it instead of `egui::Modal`, so every modal
/// looks the same. `should_close` on the response: Escape or a click outside.
#[allow(clippy::disallowed_methods)] // The one place a modal sheet is built.
pub fn sheet<R>(ctx: &egui::Context, id: egui::Id, add: impl FnOnce(&mut Ui) -> R) -> egui::ModalResponse<R> {
    let theme = Theme::of(ctx);
    egui::Modal::new(id).frame(card_frame(&theme)).backdrop_color(scrim(&theme)).show(ctx, add)
}

/// The soft dim behind a dialog: lighter on light themes.
pub fn scrim(theme: &Theme) -> Color32 {
    Color32::from_black_alpha(if theme.dark { 80 } else { 40 })
}

/// A modal sheet.
///
/// # Rules
///
/// - **Card.** [`Theme::raised`] on a softly dimmed backdrop ([`scrim`]),
///   [`Radius::ISLAND`] corners, a [`Theme::separator`] hairline and a soft
///   shadow; content inset [`Space::XXL`] (bottom [`Space::XL`]).
/// - **Head.** A [`BADGE`] symbol on a tinted square (accent, or error for
///   destructive actions), then the title in [`Type::Headline`] and an
///   optional message in [`Type::Body`] and [`Theme::muted`]: the message is
///   there to be read, and [`Theme::text_secondary`] is too faint for that.
///   Titles are sentence case questions or verbs ("Close workspace?").
/// - **Fields.** Under the head, [`Space::XL`] apart from it. Each starts
///   with a [`label`] [`Space::XS`] above it; fields are [`Space::LG`]
///   apart. Text input is a [`text_field`] or a [`text_area`]; text to read
///   or copy (a URL, command output) sits in a [`well`].
/// - **Footer.** [`Space::XXL`] below, right-aligned: Cancel
///   ([`Button::secondary`]) then the default action rightmost, accented
///   ([`Button::primary`]) or red when destructive. An alternate action
///   ("Don't Save") sits on the left. All [`ButtonSize::Lg`], at least
///   [`BUTTON_MIN_WIDTH`]. The default label is a verb ("Close", "Start").
/// - **Height.** At most [`MAX_HEIGHT`] and [`SCREEN_SHARE`] of the screen;
///   the fields scroll past that.
/// - **Keys.** Return runs the default action while it is enabled; Escape
///   and a click outside cancel.
#[must_use = "call `show` or `ask` to draw the dialog"]
pub struct Dialog<'a> {
    id: egui::Id,
    title: &'a str,
    message: Option<&'a str>,
    icon: Option<Icon>,
    primary: &'a str,
    destructive: bool,
    enabled: bool,
    alternate: Option<&'a str>,
    cancel: Option<&'a str>,
    width: f32,
    in_window: bool,
}

impl<'a> Dialog<'a> {
    pub fn new(id: &'static str, title: &'a str) -> Self {
        Self {
            id: egui::Id::unique(id),
            title,
            message: None,
            icon: None,
            primary: "Save",
            destructive: false,
            enabled: true,
            alternate: None,
            cancel: Some("Cancel"),
            width: DIALOG_WIDTH,
            in_window: false,
        }
    }

    /// A confirmation: [`ALERT_WIDTH`] wide, with a symbol.
    pub fn alert(id: &'static str, title: &'a str) -> Self {
        Self::new(id, title).width(ALERT_WIDTH).icon(Icon::CircleHelp)
    }

    /// The secondary text under the title: what happens, or what the dialog
    /// applies to.
    pub fn message(mut self, message: &'a str) -> Self {
        self.message = (!message.is_empty()).then_some(message);
        self
    }

    /// The symbol left of the title.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The primary button's label (default "Save").
    pub fn primary(mut self, label: &'a str) -> Self {
        self.primary = label;
        self
    }

    /// Draws the primary button and the badge red: the action loses data.
    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    /// Whether the primary action may run now.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// A third button, on the footer's left ([`Outcome::Alternate`]).
    pub fn alternate(mut self, label: &'a str) -> Self {
        self.alternate = Some(label);
        self
    }

    /// The cancel button's label (default "Cancel"); `None` drops it, for a
    /// dialog that only informs (an "OK").
    pub fn cancel(mut self, label: Option<&'a str>) -> Self {
        self.cancel = label;
        self
    }

    /// Draws a sheet inside the window that asks instead of a window of its
    /// own, for one that floats above others or hides when it loses the focus.
    pub fn in_window(mut self, in_window: bool) -> Self {
        self.in_window = in_window;
        self
    }

    /// The content width (default [`DIALOG_WIDTH`]).
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Draws a dialog without fields.
    pub fn ask(self, ctx: &egui::Context) -> Outcome {
        self.draw(ctx, None)
    }

    /// Draws the dialog with `body` between the head and the footer.
    pub fn show(self, ctx: &egui::Context, body: impl FnOnce(&mut Ui, &Theme)) -> Outcome {
        self.draw(ctx, Some(Box::new(body)))
    }

    /// Draws the dialog as the whole content of its own OS window (a
    /// [`crate::Window::native`] one): the same head, fields and footer on
    /// an opaque [`Theme::raised`] fill, `top` points down (the title bar
    /// band), without a scrim. The window follows the content's height, so
    /// open it [`Self::window_width`] wide and not resizable. Escape cancels.
    pub fn show_in(self, ui: &mut Ui, top: f32, body: impl FnOnce(&mut Ui, &Theme)) -> Outcome {
        self.draw_in(ui, top, Some(Box::new(body)))
    }

    /// [`Self::show_in`] without fields.
    pub fn ask_in(self, ui: &mut Ui, top: f32) -> Outcome {
        self.draw_in(ui, top, None)
    }

    #[allow(clippy::type_complexity)]
    fn draw_in(self, ui: &mut Ui, top: f32, body: Option<Box<dyn FnOnce(&mut Ui, &Theme) + '_>>) -> Outcome {
        let ctx = ui.ctx().clone();
        let theme = Theme::of(&ctx);
        let mut input = Input { enter: enter_pressed(&ctx), ..Input::default() };
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, theme.raised);
        let inner = egui::Rect::from_min_max(
            egui::pos2(full.left() + Space::XXL, full.top() + top.max(Space::XXL)),
            egui::pos2(full.right() - Space::XXL, f32::INFINITY),
        );
        let used = ui
            .scope_builder(egui::UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)), |ui| {
                let screen = ctx.input(|i| i.viewport().monitor_size).map(|size| size.y);
                self.contents(ui, &theme, max_height(screen) - (inner.top() - full.top()), body, &mut input);
                ui.min_rect().bottom()
            })
            .inner;
        // Follows the content, so a nudge or a wrapped message never clips.
        // The width is the dialog's own: the first frame may still report
        // another one, and keeping that cuts the footer off for good.
        let wanted = vec2(self.window_width(), (used + Space::XXL - full.top()).ceil());
        if (wanted - full.size()).abs().max_elem() > 0.5 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(wanted));
        }
        input.dismissed = ctx.input(|i| i.key_pressed(Key::Escape));
        decide(self.enabled, input)
    }

    /// The OS window width a [`Self::show_in`] dialog needs.
    pub fn window_width(&self) -> f32 {
        self.width + 2.0 * Space::XXL
    }

    /// Draws the dialog in its own small OS window, centered over the
    /// window that asks, where the backend has more than one window; else
    /// (tests) as an in-frame sheet over a scrim.
    #[allow(clippy::type_complexity)]
    fn draw(self, ctx: &egui::Context, body: Option<Box<dyn FnOnce(&mut Ui, &Theme) + '_>>) -> Outcome {
        if self.in_window || ctx.embed_viewports() {
            return self.draw_sheet(ctx, body);
        }
        let chrome = crate::window::NativeChrome::current();
        let size = vec2(self.window_width(), WINDOW_START_HEIGHT);
        let mut builder = egui::ViewportBuilder::default()
            .with_title(self.title)
            .with_inner_size(size)
            .with_resizable(false)
            .with_minimize_button(false)
            .with_maximize_button(false)
            // A sheet, not a document window: Cancel and Escape close it, so
            // no traffic lights and no empty title band above the head.
            .with_titlebar_buttons_shown(false);
        if let Some(parent) = ctx.input(|i| i.viewport().outer_rect) {
            let top = parent.top() + (parent.height() / 3.0 - size.y / 2.0).max(0.0);
            builder = builder.with_position(egui::pos2(parent.center().x - size.x / 2.0, top).round());
        }
        let viewport = egui::ViewportId::from_hash_of(("boo-dialog", self.id));
        // The dialog blocks the window under it: a click there raises it
        // again instead of losing it behind.
        if ctx.input(|i| i.pointer.any_pressed()) {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
        }
        // The callback runs once per frame, but egui asks for an `FnMut`.
        let mut parts = Some((self, body));
        ctx.show_viewport_immediate(viewport, (chrome.style)(builder), |ui, class| {
            // The top inset still moves the window, where the title bar
            // is drawn by Boo (macOS); elsewhere the OS title bar does.
            let embedded = class == egui::ViewportClass::EmbeddedWindow;
            if !embedded && chrome.frame.title_bar > 0.0 {
                let full = ui.max_rect();
                (chrome.drag)(ui, egui::Rect::from_min_size(full.min, vec2(full.width(), Space::XXL)));
            }
            let top = 0.0;
            let close = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::W);
            let closed = ui.input_mut(|i| i.consume_shortcut(&close)) || ui.input(|i| i.viewport().close_requested());
            let Some((dialog, body)) = parts.take() else { return Outcome::Open };
            match dialog.draw_in(ui, top, body) {
                Outcome::Open if closed => Outcome::Cancel,
                outcome => outcome,
            }
        })
    }

    #[allow(clippy::type_complexity)]
    fn draw_sheet(self, ctx: &egui::Context, body: Option<Box<dyn FnOnce(&mut Ui, &Theme) + '_>>) -> Outcome {
        let theme = Theme::of(ctx);
        let mut input = Input { enter: enter_pressed(ctx), ..Input::default() };
        let height = max_height(Some(ctx.content_rect().height())) - Space::XXL;
        let modal = sheet(ctx, self.id, |ui| self.contents(ui, &theme, height, body, &mut input));
        input.dismissed = modal.should_close() || ctx.input(|i| i.key_pressed(Key::Escape));
        decide(self.enabled, input)
    }

    /// The head, `body` and the footer, `self.width` wide and, with the inset
    /// under the footer, at most `height` tall.
    #[allow(clippy::type_complexity)]
    fn contents(
        &self,
        ui: &mut Ui,
        theme: &Theme,
        height: f32,
        body: Option<Box<dyn FnOnce(&mut Ui, &Theme) + '_>>,
        input: &mut Input,
    ) {
        let tint = if self.destructive { theme.error } else { theme.accent };
        ui.set_width(self.width);
        ui.spacing_mut().item_spacing = vec2(Space::SM, 0.0);
        ui.horizontal_top(|ui| {
            if let Some(icon) = self.icon {
                badge(ui, icon, tint);
                ui.add_space(Space::LG - Space::SM);
            }
            ui.vertical(|ui| {
                // Centres a one-line title on the badge.
                let lone = self.message.is_none() && self.icon.is_some();
                if lone {
                    ui.add_space((BADGE - Type::Headline.size() * 1.3) / 2.0);
                }
                ui.add(egui::Label::new(Type::Headline.rich(self.title).color(theme.text)).wrap());
                if let Some(message) = self.message {
                    ui.add_space(Space::XS);
                    egui::ScrollArea::vertical()
                        .id_salt((self.id, "message"))
                        .max_height(MESSAGE_HEIGHT)
                        .min_scrolled_height(MESSAGE_HEIGHT)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(Type::Body.rich(message).color(theme.muted)).wrap());
                        });
                }
            });
        });
        // Even insets: XXL on every edge, XL between a body and the buttons.
        if let Some(body) = body {
            // The scroll area clips at its edge, so the fields keep room for
            // their focus halo inside it, taken from the gaps around it.
            let gap = Space::XL - HALO_ROOM;
            ui.add_space(gap);
            let rest = gap + ButtonSize::Lg.height() + Space::XXL;
            let room = (height - ui.min_rect().height() - rest).max(MIN_BODY_HEIGHT);
            egui::ScrollArea::vertical().id_salt((self.id, "body")).max_height(room).min_scrolled_height(room).show(
                ui,
                |ui| {
                    ui.add_space(HALO_ROOM);
                    body(ui, theme);
                    ui.add_space(HALO_ROOM);
                },
            );
            ui.add_space(gap);
        } else {
            ui.add_space(Space::XXL);
        }
        ui.horizontal(|ui| {
            let button = |label: &str| Button::secondary(label).size(ButtonSize::Lg).min_width(BUTTON_MIN_WIDTH);
            if let Some(label) = self.alternate {
                input.alternate = ui.add(button(label)).clicked();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let primary = if self.destructive {
                    Button::destructive(self.primary).confirming(true)
                } else {
                    Button::primary(self.primary)
                };
                let primary = primary.size(ButtonSize::Lg).min_width(BUTTON_MIN_WIDTH).enabled(self.enabled);
                input.primary = ui.add(primary).clicked();
                if let Some(label) = self.cancel {
                    input.cancel = ui.add(button(label)).clicked();
                }
            });
        });
    }
}

/// How tall a dialog may get on a screen `screen` points high.
fn max_height(screen: Option<f32>) -> f32 {
    screen.filter(|height| *height > 0.0).map_or(MAX_HEIGHT, |height| (height * SCREEN_SHARE).min(MAX_HEIGHT))
}

/// The symbol on a rounded, `tint`-washed square, like an app icon.
fn badge(ui: &mut Ui, icon: Icon, tint: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(BADGE, BADGE), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, Radius::ISLAND, tint.gamma_multiply(0.16));
    paint_icon(painter, rect.center(), icon, BADGE * 0.5, tint);
}

/// A field label, [`Space::XS`] above its field.
pub fn label(ui: &mut Ui, theme: &Theme, text: &str) -> Response {
    let response = ui.label(Type::Caption.rich(text).color(theme.muted));
    ui.add_space(Space::XS);
    response
}

/// An inset box, full width, for text to read or copy: a URL, a clipboard
/// preview, command output. Not for input.
pub fn well<R>(ui: &mut Ui, theme: &Theme, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(theme.subtle_fill)
        .stroke(Stroke::new(Size::HAIRLINE, theme.separator))
        .corner_radius(Radius::corners(Radius::CONTROL))
        .inner_margin(Space::margin_xy(Space::MD, Space::SM))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A one-line text input, full width and [`Size::CONTROL`] tall. It drops
/// the invisible joiners and selectors an emoji may carry, which the fonts
/// draw as boxes; a label drops them too.
pub fn text_field(ui: &mut Ui, text: &mut String, hint: &str) -> Response {
    if let std::borrow::Cow::Owned(shown) = crate::icons::display_text(text) {
        *text = shown;
    }
    let response = ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(Type::Control.rich(hint))
            .font(Type::Control.font())
            .margin(Space::margin_xy(Space::MD, Space::SM))
            .min_size(vec2(0.0, Size::CONTROL))
            .desired_width(f32::INFINITY),
    );
    crate::style::focus_ring(ui, &response);
    response
}

/// A multi-line text input, full width, `rows` lines tall; longer text
/// scrolls inside it. Return stays the dialog's (it confirms); Shift+Return
/// types a newline.
pub fn text_area(ui: &mut Ui, text: &mut String, hint: &str, rows: usize) -> Response {
    let font = Type::Control.font();
    let height = rows as f32 * ui.fonts_mut(|fonts| fonts.row_height(&font));
    let radius = ui.visuals().widgets.inactive.corner_radius;
    // The box is drawn here and the field in it is bare, so the text scrolls
    // while the box stays.
    let field = egui::Frame::new()
        .fill(ui.visuals().text_edit_bg_color())
        .corner_radius(radius)
        .inner_margin(Space::margin_xy(Space::MD, Space::SM))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("text_area")
                .max_height(height)
                .min_scrolled_height(height)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(text)
                            .hint_text(Type::Control.rich(hint))
                            .font(font)
                            .frame(egui::Frame::NONE)
                            .margin(Margin::ZERO)
                            .desired_rows(rows)
                            .desired_width(f32::INFINITY)
                            .return_key(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, Key::Enter)),
                    )
                })
                .inner
        });
    crate::style::focus_ring_at(ui, &field.inner, field.response.rect, radius);
    field.inner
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

#[cfg(test)]
mod tests {
    use egui::vec2;

    use super::{decide, max_height, scrim, text_area, Dialog, Input, Outcome, MAX_HEIGHT, SCREEN_SHARE};
    use crate::style::Space;
    use crate::theme::Theme;

    #[test]
    fn return_confirms_only_while_enabled() {
        let enter = Input { enter: true, ..Input::default() };
        assert_eq!(decide(true, enter), Outcome::Confirm);
        assert_eq!(decide(false, enter), Outcome::Open);
        assert_eq!(decide(true, Input::default()), Outcome::Open);
    }

    #[test]
    fn clicks_win_over_return_and_dismissal_cancels() {
        let cancel = Input { cancel: true, enter: true, ..Input::default() };
        assert_eq!(decide(true, cancel), Outcome::Cancel);
        let alternate = Input { alternate: true, enter: true, ..Input::default() };
        assert_eq!(decide(true, alternate), Outcome::Alternate);
        let dismissed = Input { dismissed: true, ..Input::default() };
        assert_eq!(decide(true, dismissed), Outcome::Cancel);
        assert_eq!(decide(false, dismissed), Outcome::Cancel);
        let primary = Input { primary: true, dismissed: true, ..Input::default() };
        assert_eq!(decide(true, primary), Outcome::Confirm);
    }

    #[test]
    fn the_scrim_is_soft() {
        let dark = scrim(&Theme { dark: true, ..Theme::default() }).a();
        let light = scrim(&Theme { dark: false, ..Theme::default() }).a();
        assert!(light < dark && dark <= 100, "light {light}, dark {dark}");
    }

    /// The window height a dialog with `body` asks for.
    fn asked_height(body: impl Fn(&mut egui::Ui)) -> f32 {
        let ctx = crate::style::context();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(320.0, 200.0));
        let mut height = 0.0;
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                Dialog::new("tall", "Tall").show_in(ui, 0.0, |ui, _| body(ui));
            });
            output.textures_delta.clear();
            for command in &output.viewport_output[&egui::ViewportId::ROOT].commands {
                if let egui::ViewportCommand::InnerSize(size) = command {
                    height = size.y;
                }
            }
        }
        height
    }

    #[test]
    fn a_tall_dialog_stops_at_the_limit() {
        let short = asked_height(|ui| ui.add_space(100.0));
        assert!(short < 300.0, "{short}");
        let tall = asked_height(|ui| ui.add_space(5000.0));
        assert!((tall - MAX_HEIGHT).abs() <= 1.0, "{tall}");
        assert_eq!(max_height(Some(700.0)), 700.0 * SCREEN_SHARE);
        assert_eq!(max_height(Some(3000.0)), MAX_HEIGHT);
    }

    #[test]
    fn long_text_scrolls_inside_its_area() {
        let area = |text: String| {
            asked_height(move |ui| {
                text_area(ui, &mut text.clone(), "", 8);
            })
        };
        assert_eq!(area("one line".into()), area("a line\n".repeat(300)));
    }

    /// A window that starts too narrow must grow, or the footer's buttons
    /// stay cut off.
    #[test]
    fn a_dialog_asks_for_its_own_width() {
        let ctx = crate::style::context();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(320.0, 200.0));
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            Dialog::new("wide", "Wide").width(480.0).show_in(ui, 0.0, |_, _| {});
        });
        output.textures_delta.clear();
        let width = output.viewport_output[&egui::ViewportId::ROOT].commands.iter().find_map(|command| match command {
            egui::ViewportCommand::InnerSize(size) => Some(size.x),
            _ => None,
        });
        assert_eq!(width, Some(480.0 + 2.0 * Space::XXL));
    }
}
