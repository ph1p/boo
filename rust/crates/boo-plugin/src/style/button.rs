//! Buttons, a segmented control and a switch, in theme tokens.
//!
//! | Variant       | Fill                          | Text                      |
//! |---------------|-------------------------------|---------------------------|
//! | `primary`     | accent                        | on-accent, control-strong |
//! | `secondary`   | control fill                  | text                      |
//! | `plain`       | none; hover fill on hover     | text                      |
//! | `icon`        | none; hover fill on hover     | icon in muted             |
//! | `destructive` | none; error fill when asked   | error                     |
//!
//! Every variant shares the heights ([`ButtonSize`]), the corner radius
//! ([`Radius::CONTROL`]), the hover fade ([`Motion::HOVER`]), the press
//! ([`Motion::PRESS`]: the fill darkens, nothing scales), the focus ring and
//! the disabled look (tertiary text, no hover). A focused button clicks on
//! Space or Enter (egui's keyboard click).
//!
//! The colors come from the theme the host installed on the context
//! ([`Theme::of`]), so a widget needs nothing but the [`Ui`]:
//!
//! ```ignore
//! if ui.add(Button::primary("Commit").icon(Icon::Check).size(ButtonSize::Lg).shortcut("⌘↵")).clicked() {}
//! ```

use egui::{pos2, vec2, Color32, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, Widget, WidgetInfo};

use super::{paint_icon, Icon, IconSize, Motion, Radius, Size, Space, Type};
use crate::theme::Theme;

/// The look of a [`Button`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ButtonVariant {
    /// The one main action of a view (Commit, Create): accent fill.
    Primary,
    /// Other actions: a quiet control fill.
    Secondary,
    /// Toolbars and inline actions: no fill until hovered.
    Plain,
    /// A square icon-only button: no fill until hovered, muted icon.
    Icon,
    /// A destructive action: error text; an error fill only in a
    /// confirmation ([`Button::confirming`]).
    Destructive,
}

/// The submit shortcut (Cmd+Enter on macOS, Ctrl+Enter elsewhere) as a
/// [`Button::shortcut`] hint.
pub const fn submit_hint(mac: bool) -> &'static str {
    if mac {
        "\u{2318}\u{21B5}"
    } else {
        "Ctrl+\u{21B5}"
    }
}

/// The height of a control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ButtonSize {
    /// [`Size::CONTROL_SM`]: dense panels, rows.
    Sm,
    /// [`Size::CONTROL`]: toolbars, forms.
    #[default]
    Md,
    /// [`Size::CONTROL_LG`]: primary actions.
    Lg,
}

impl ButtonSize {
    /// The control's height (an icon button's side).
    pub const fn height(self) -> f32 {
        match self {
            ButtonSize::Sm => Size::CONTROL_SM,
            ButtonSize::Md => Size::CONTROL,
            ButtonSize::Lg => Size::CONTROL_LG,
        }
    }

    /// Left and right of the content.
    pub const fn padding(self) -> f32 {
        match self {
            ButtonSize::Sm => Space::MD,
            ButtonSize::Md => Space::LG,
            ButtonSize::Lg => Space::XL,
        }
    }

    /// A leading icon beside a label.
    pub const fn leading_icon(self) -> f32 {
        match self {
            ButtonSize::Sm | ButtonSize::Md => IconSize::INLINE,
            ButtonSize::Lg => IconSize::STANDARD,
        }
    }

    /// The icon of an icon-only button.
    pub const fn glyph(self) -> f32 {
        match self {
            ButtonSize::Sm => IconSize::INLINE,
            ButtonSize::Md | ButtonSize::Lg => IconSize::STANDARD,
        }
    }
}

/// What a control looks like this frame. `hover` and `press` run 0..1 as
/// they fade in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ButtonState {
    pub hover: f32,
    pub press: f32,
    pub enabled: bool,
    pub selected: bool,
    /// A destructive button inside a confirmation: filled with the error.
    pub confirming: bool,
}

impl ButtonState {
    /// At rest and enabled.
    pub const REST: ButtonState =
        ButtonState { hover: 0.0, press: 0.0, enabled: true, selected: false, confirming: false };
}

/// The resolved colors of a control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonColors {
    pub fill: Color32,
    pub text: Color32,
    pub icon: Color32,
    /// The trailing shortcut hint.
    pub hint: Color32,
}

/// `color` with its color channels darkened by `amount` (0..1); alpha kept.
fn shade(color: Color32, amount: f32) -> Color32 {
    let k = 1.0 - amount.clamp(0.0, 1.0);
    let c = |v: u8| (v as f32 * k).round() as u8;
    Color32::from_rgba_premultiplied(c(color.r()), c(color.g()), c(color.b()), color.a())
}

/// A translucent `color` made `factor` times as dense (premultiplied, so
/// color and alpha scale together); an opaque one darkened instead.
fn denser(color: Color32, factor: f32) -> Color32 {
    if color.a() == 255 {
        return shade(color, (factor - 1.0) * 0.1);
    }
    let c = |v: u8| (v as f32 * factor).round().min(255.0) as u8;
    Color32::from_rgba_premultiplied(c(color.r()), c(color.g()), c(color.b()), c(color.a()))
}

/// Rec. 601 luma of `color`, 0..1.
fn luma(color: Color32) -> f32 {
    (0.299 * color.r() as f32 + 0.587 * color.g() as f32 + 0.114 * color.b() as f32) / 255.0
}

/// Text on a solid `fill` (the accent, the error): the lighter of the
/// theme's background and foreground on a dark fill, the darker on a light
/// one.
pub fn on_color(fill: Color32, theme: &Theme) -> Color32 {
    let (bg, fg) = (theme.background, theme.foreground);
    let (light, dark) = if luma(bg) >= luma(fg) { (bg, fg) } else { (fg, bg) };
    if luma(fill) > 0.62 {
        dark
    } else {
        light
    }
}

impl ButtonColors {
    /// The colors of `variant` in `state`.
    pub fn resolve(variant: ButtonVariant, theme: &Theme, state: ButtonState) -> ButtonColors {
        let clear = Color32::TRANSPARENT;
        if !state.enabled {
            let filled = matches!(variant, ButtonVariant::Primary | ButtonVariant::Secondary)
                || (variant == ButtonVariant::Destructive && state.confirming);
            let fill = if filled { theme.control_fill } else { clear };
            let t = theme.text_tertiary;
            return ButtonColors { fill, text: t, icon: t, hint: t };
        }
        // (rest, hover, pressed) fills, then text and icon.
        let (rest, hover, pressed, text, icon) = match variant {
            ButtonVariant::Primary => {
                let on = on_color(theme.accent, theme);
                (theme.accent, shade(theme.accent, 0.08), shade(theme.accent, 0.18), on, on)
            }
            ButtonVariant::Secondary => {
                let rest = if state.selected { theme.accent_selection_fill } else { theme.control_fill };
                (rest, denser(rest, 1.5), denser(rest, 2.2), theme.text, theme.text)
            }
            ButtonVariant::Plain | ButtonVariant::Icon => {
                let rest = if state.selected { theme.accent_selection_fill } else { clear };
                let hover = if state.selected { denser(rest, 1.3) } else { theme.hover_fill };
                let icon = match (variant, state.selected) {
                    (_, true) => theme.accent,
                    (ButtonVariant::Icon, false) => theme.muted.lerp_to_gamma(theme.text, state.hover),
                    _ => theme.text,
                };
                (rest, hover, denser(hover, 1.8), theme.text, icon)
            }
            ButtonVariant::Destructive if state.confirming => {
                let on = on_color(theme.error, theme);
                (theme.error, shade(theme.error, 0.08), shade(theme.error, 0.18), on, on)
            }
            ButtonVariant::Destructive => {
                (clear, theme.error.gamma_multiply(0.12), theme.error.gamma_multiply(0.2), theme.error, theme.error)
            }
        };
        let fill = rest.lerp_to_gamma(hover, state.hover.clamp(0.0, 1.0));
        let fill = fill.lerp_to_gamma(pressed, state.press.clamp(0.0, 1.0));
        let hint = match variant {
            ButtonVariant::Primary => text.gamma_multiply(0.7),
            ButtonVariant::Destructive if state.confirming => text.gamma_multiply(0.7),
            _ => theme.text_secondary,
        };
        ButtonColors { fill, text, icon, hint }
    }
}

/// A button: one of the [`ButtonVariant`]s with an optional leading icon
/// and trailing shortcut hint. Add it with `ui.add(...)`.
#[derive(Clone, Debug)]
#[must_use = "add it with `ui.add(button)`"]
pub struct Button {
    variant: ButtonVariant,
    label: String,
    icon: Option<Icon>,
    size: ButtonSize,
    shortcut: Option<String>,
    tooltip: Option<String>,
    enabled: bool,
    selected: bool,
    confirming: bool,
    min_width: f32,
    full_width: bool,
    /// An icon button's side and glyph, when not the size's.
    square: Option<(f32, f32)>,
}

impl Button {
    pub fn new(variant: ButtonVariant, label: impl Into<String>) -> Self {
        Self {
            variant,
            label: label.into(),
            icon: None,
            size: ButtonSize::default(),
            shortcut: None,
            tooltip: None,
            enabled: true,
            selected: false,
            confirming: false,
            min_width: 0.0,
            full_width: false,
            square: None,
        }
    }

    /// The main action of a view.
    pub fn primary(label: impl Into<String>) -> Self {
        Self::new(ButtonVariant::Primary, label)
    }

    pub fn secondary(label: impl Into<String>) -> Self {
        Self::new(ButtonVariant::Secondary, label)
    }

    /// Toolbars and inline actions.
    pub fn plain(label: impl Into<String>) -> Self {
        Self::new(ButtonVariant::Plain, label)
    }

    pub fn destructive(label: impl Into<String>) -> Self {
        Self::new(ButtonVariant::Destructive, label)
    }

    /// A square icon-only button; give it a [`Button::tooltip`].
    pub fn icon_only(icon: Icon) -> Self {
        Self { icon: Some(icon), ..Self::new(ButtonVariant::Icon, "") }
    }

    /// A leading icon.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// A trailing shortcut hint (`⌘↵`).
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// A body-size tooltip, also shown while disabled.
    pub fn tooltip(mut self, tooltip: impl Into<String>) -> Self {
        let tooltip = tooltip.into();
        self.tooltip = (!tooltip.is_empty()).then_some(tooltip);
        self
    }

    /// A disabled button takes no clicks and shows no hover.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Shows the button as on (a picked filter, an open panel).
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// A destructive button inside a confirmation: error fill.
    pub fn confirming(mut self, confirming: bool) -> Self {
        self.confirming = confirming;
        self
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// Takes the whole available width; the content stays centered.
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    /// An icon button of `side` points with an `icon` points glyph.
    pub fn square(mut self, side: f32, icon: f32) -> Self {
        self.square = Some((side, icon));
        self
    }

    /// The label's font.
    pub fn font(&self) -> egui::FontId {
        match self.variant {
            ButtonVariant::Primary => Type::ControlStrong.font(),
            _ => Type::Control.font(),
        }
    }

    /// The size of the icon this button draws.
    pub fn icon_size(&self) -> f32 {
        match (self.variant, self.square) {
            (_, Some((_, icon))) => icon,
            (ButtonVariant::Icon, None) => self.size.glyph(),
            _ => self.size.leading_icon(),
        }
    }

    /// The width of the content row (icon, label, hint), without padding.
    pub fn content_width(&self, label: f32, hint: f32) -> f32 {
        let mut width = label;
        if self.icon.is_some() {
            width += self.icon_size();
            if label > 0.0 {
                width += Space::SM;
            }
        }
        if hint > 0.0 {
            width += Space::MD + hint;
        }
        width
    }

    /// The button's size for a label and hint of these widths, before
    /// [`Button::full_width`].
    pub fn desired_size(&self, label: f32, hint: f32) -> Vec2 {
        if self.variant == ButtonVariant::Icon {
            let side = self.square.map_or(self.size.height(), |(side, _)| side);
            return Vec2::splat(side);
        }
        let width = self.content_width(label, hint) + 2.0 * self.size.padding();
        vec2(width.max(self.min_width), self.size.height())
    }

    fn widget_type(&self) -> egui::Role {
        egui::Role::Button
    }
}

impl Widget for Button {
    fn ui(self, ui: &mut Ui) -> Response {
        let theme = Theme::of(ui.ctx());
        let font = self.font();
        let painter = ui.painter().clone();
        let label =
            (!self.label.is_empty()).then(|| painter.layout_no_wrap(self.label.clone(), font, Color32::PLACEHOLDER));
        let hint = self
            .shortcut
            .as_ref()
            .filter(|s| !s.is_empty())
            .map(|s| painter.layout_no_wrap(s.clone(), Type::Caption.font(), Color32::PLACEHOLDER));
        let label_w = label.as_ref().map_or(0.0, |g| g.size().x);
        let hint_w = hint.as_ref().map_or(0.0, |g| g.size().x);
        let mut size = self.desired_size(label_w, hint_w);
        if self.full_width && self.variant != ButtonVariant::Icon {
            size.x = size.x.max(ui.available_width());
        }
        let enabled = self.enabled && ui.is_enabled();
        let (rect, response) = ui.add_enabled_ui(self.enabled, |ui| ui.allocate_exact_size(size, Sense::click())).inner;
        let info_label =
            if self.label.is_empty() { self.tooltip.clone().unwrap_or_default() } else { self.label.clone() };
        response.widget_info(|| WidgetInfo::labeled(self.widget_type(), enabled, &info_label));

        if ui.is_rect_visible(rect) {
            let ctx = ui.ctx();
            let hover = ctx.animate_bool_with_time(
                response.id.with("hover"),
                enabled && response.hovered(),
                Motion::secs(ctx, Motion::HOVER),
            );
            let press = ctx.animate_bool_with_time(
                response.id.with("press"),
                enabled && response.is_pointer_button_down_on(),
                Motion::secs(ctx, Motion::PRESS),
            );
            let state = ButtonState { hover, press, enabled, selected: self.selected, confirming: self.confirming };
            let colors = ButtonColors::resolve(self.variant, &theme, state);
            if colors.fill.a() > 0 {
                painter.rect_filled(rect, Radius::CONTROL, colors.fill);
            }
            let icon_size = self.icon_size();
            if self.variant == ButtonVariant::Icon {
                if let Some(icon) = self.icon {
                    paint_icon(&painter, rect.center(), icon, icon_size, colors.icon);
                }
            } else {
                let pad = self.size.padding();
                let main = self.content_width(label_w, 0.0);
                let hint_left = rect.right() - pad - hint_w;
                let mut x = rect.center().x - main / 2.0;
                if hint.is_some() && x + main + Space::MD > hint_left {
                    x = rect.left() + pad;
                }
                let mid = rect.center().y;
                if let Some(icon) = self.icon {
                    paint_icon(&painter, pos2(x + icon_size / 2.0, mid), icon, icon_size, colors.icon);
                    x += icon_size + Space::SM;
                }
                if let Some(galley) = label {
                    let at = pos2(x, mid - galley.size().y / 2.0);
                    painter.with_clip_rect(rect).galley(at, galley, colors.text);
                }
                if let Some(galley) = hint {
                    let at = pos2(hint_left, mid - galley.size().y / 2.0);
                    painter.galley(at, galley, colors.hint);
                }
            }
            if response.has_focus() {
                painter.rect_stroke(rect, Radius::CONTROL, Stroke::new(2.0, theme.focus_ring), StrokeKind::Outside);
            }
        }
        match &self.tooltip {
            Some(tip) if enabled => response.on_hover_text(Type::Body.rich(tip)),
            Some(tip) => response.on_disabled_hover_text(Type::Body.rich(tip)),
            None => response,
        }
    }
}

/// One option of a [`Segmented`] control.
#[derive(Clone, Debug)]
struct Segment<T> {
    value: T,
    label: String,
    icon: Option<Icon>,
    tooltip: Option<String>,
}

/// A row of mutually exclusive options in one track; the picked one sits
/// on a raised fill that slides between them. `changed()` on a pick.
#[must_use = "add it with `ui.add(segmented)`"]
pub struct Segmented<'a, T> {
    current: &'a mut T,
    segments: Vec<Segment<T>>,
    size: ButtonSize,
    full_width: bool,
}

impl<'a, T: PartialEq + Clone> Segmented<'a, T> {
    pub fn new(current: &'a mut T) -> Self {
        Self { current, segments: Vec::new(), size: ButtonSize::Sm, full_width: false }
    }

    /// An option with a text label.
    pub fn option(mut self, value: T, label: impl Into<String>) -> Self {
        self.segments.push(Segment { value, label: label.into(), icon: None, tooltip: None });
        self
    }

    /// An option shown as an icon, with a tooltip.
    pub fn icon_option(mut self, value: T, icon: Icon, tooltip: impl Into<String>) -> Self {
        self.segments.push(Segment { value, label: String::new(), icon: Some(icon), tooltip: Some(tooltip.into()) });
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// Takes the whole available width, the options in equal parts.
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }
}

/// The width of one segment of a [`Segmented`] whose widest content is
/// `content` points.
pub fn segment_width(size: ButtonSize, content: f32) -> f32 {
    content + 2.0 * size.padding().min(Space::LG)
}

impl<T: PartialEq + Clone> Widget for Segmented<'_, T> {
    fn ui(self, ui: &mut Ui) -> Response {
        let theme = Theme::of(ui.ctx());
        let Segmented { current, segments, size, full_width } = self;
        let count = segments.len().max(1);
        let painter = ui.painter().clone();
        let galleys: Vec<_> = segments
            .iter()
            .map(|s| {
                (!s.label.is_empty())
                    .then(|| painter.layout_no_wrap(s.label.clone(), Type::Control.font(), Color32::PLACEHOLDER))
            })
            .collect();
        let widest = segments
            .iter()
            .zip(&galleys)
            .map(|(s, g)| {
                let label = g.as_ref().map_or(0.0, |g| g.size().x);
                let icon = if s.icon.is_some() { size.leading_icon() } else { 0.0 };
                label + icon + if label > 0.0 && icon > 0.0 { Space::SM } else { 0.0 }
            })
            .fold(0.0, f32::max);
        let inset = Space::XXS;
        let natural = segment_width(size, widest) * count as f32 + 2.0 * inset;
        let width = if full_width { ui.available_width().max(natural) } else { natural };
        let (rect, mut response) = ui.allocate_exact_size(vec2(width, size.height()), Sense::hover());
        let cell_w = (rect.width() - 2.0 * inset) / count as f32;
        let cell = |i: f32| {
            Rect::from_min_size(
                pos2(rect.left() + inset + cell_w * i, rect.top() + inset),
                vec2(cell_w, rect.height() - 2.0 * inset),
            )
        };
        let picked = segments.iter().position(|s| s.value == *current);
        let enabled = ui.is_enabled();
        ui.painter().rect_filled(rect, Radius::CONTROL, theme.control_fill);
        if let Some(picked) = picked {
            let at = ui.ctx().animate_value_with_time(
                response.id.with("thumb"),
                picked as f32,
                Motion::secs(ui.ctx(), Motion::SLIDE),
            );
            let thumb = cell(at);
            ui.painter().rect(
                thumb,
                Radius::CONTROL - inset,
                theme.tab_active,
                Stroke::new(1.0, theme.separator),
                StrokeKind::Inside,
            );
        }
        let mut new_value = None;
        for (i, (segment, galley)) in segments.iter().zip(galleys).enumerate() {
            let r = cell(i as f32);
            let seg = ui.interact(r, response.id.with(("segment", i)), Sense::click());
            let on = picked == Some(i);
            let hover = ui.ctx().animate_bool_with_time(
                seg.id.with("hover"),
                enabled && seg.hovered() && !on,
                Motion::secs(ui.ctx(), Motion::HOVER),
            );
            if hover > 0.0 {
                ui.painter().rect_filled(r, Radius::CONTROL - inset, theme.hover_fill.gamma_multiply(hover));
            }
            let color = if !enabled {
                theme.text_tertiary
            } else if on {
                theme.tab_active_text
            } else {
                theme.text_secondary.lerp_to_gamma(theme.text, hover)
            };
            let label_w = galley.as_ref().map_or(0.0, |g| g.size().x);
            let icon_w = if segment.icon.is_some() { size.leading_icon() } else { 0.0 };
            let gap = if label_w > 0.0 && icon_w > 0.0 { Space::SM } else { 0.0 };
            let mut x = r.center().x - (label_w + icon_w + gap) / 2.0;
            if let Some(icon) = segment.icon {
                paint_icon(ui.painter(), pos2(x + icon_w / 2.0, r.center().y), icon, icon_w, color);
                x += icon_w + gap;
            }
            if let Some(galley) = galley {
                ui.painter().galley(pos2(x, r.center().y - galley.size().y / 2.0), galley, color);
            }
            if seg.has_focus() {
                ui.painter().rect_stroke(
                    r,
                    Radius::CONTROL - inset,
                    Stroke::new(2.0, theme.focus_ring),
                    StrokeKind::Outside,
                );
            }
            let label = if segment.label.is_empty() {
                segment.tooltip.clone().unwrap_or_default()
            } else {
                segment.label.clone()
            };
            seg.widget_info(|| WidgetInfo::selected(egui::Role::RadioButton, enabled, on, &label));
            let seg = match &segment.tooltip {
                Some(tip) => seg.on_hover_text(Type::Body.rich(tip)),
                None => seg,
            };
            if seg.clicked() && !on {
                new_value = Some(segment.value.clone());
            }
            response |= seg;
        }
        if let Some(value) = new_value {
            *current = value;
            response.mark_changed();
        }
        response
    }
}

/// An on/off switch. `changed()` when flipped.
#[must_use = "add it with `ui.add(switch)`"]
pub struct Switch<'a> {
    on: &'a mut bool,
    label: String,
}

impl<'a> Switch<'a> {
    /// The track's size.
    pub const SIZE: Vec2 = vec2(32.0, 18.0);

    pub fn new(on: &'a mut bool) -> Self {
        Self { on, label: String::new() }
    }

    /// The name screen readers announce (the row's label).
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// The track and knob colors at `t` (0 off .. 1 on).
    pub fn colors(theme: &Theme, t: f32, hovered: bool, enabled: bool) -> (Color32, Color32) {
        let off = if hovered && enabled { theme.hover_fill } else { theme.control_fill };
        let on = if enabled { theme.accent } else { theme.text_tertiary };
        let knob = if !enabled {
            theme.text_secondary
        } else if theme.dark {
            theme.text
        } else {
            theme.background
        };
        (off.lerp_to_gamma(on, t.clamp(0.0, 1.0)), knob)
    }
}

impl Widget for Switch<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let theme = Theme::of(ui.ctx());
        let (rect, mut response) = ui.allocate_exact_size(Self::SIZE, Sense::click());
        if response.clicked() {
            *self.on = !*self.on;
            response.mark_changed();
        }
        let enabled = ui.is_enabled();
        let on = *self.on;
        response.widget_info(|| WidgetInfo::selected(egui::Role::Switch, enabled, on, &self.label));
        if ui.is_rect_visible(rect) {
            let t = ui.ctx().animate_bool_with_time(response.id, on, Motion::secs(ui.ctx(), Motion::CHEVRON));
            let (track, knob) = Switch::colors(&theme, t, response.hovered(), enabled);
            let radius = rect.height() / 2.0;
            let painter = ui.painter();
            painter.rect_filled(rect, radius, track);
            let hairline = 1.0 / ui.ctx().pixels_per_point();
            painter.rect_stroke(
                rect,
                radius,
                Stroke::new(hairline, theme.border.lerp_to_gamma(track, t)),
                StrokeKind::Inside,
            );
            let knob_r = radius - Space::XXS;
            let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
            let center = pos2(x, rect.center().y);
            painter.circle_filled(center + vec2(0.0, 0.5), knob_r, Color32::from_black_alpha(50));
            painter.circle_filled(center, knob_r, knob);
            if response.has_focus() {
                painter.rect_stroke(rect, radius, Stroke::new(2.0, theme.focus_ring), StrokeKind::Outside);
            }
        }
        response
    }
}
