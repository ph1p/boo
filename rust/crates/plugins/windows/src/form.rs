//! A macOS preferences look for native windows: sidebar rows, grouped form
//! rows in rounded inset groups with hairline separators, and a switch.
//! Colors come from the theme tokens, so every theme and light/dark work.
//! Type, spacing, radii and icons come from [`boo_plugin::style`].

use boo_plugin::egui::{
    self, vec2, Align, Align2, Color32, Layout, Rect, Response, Sense, Stroke, TextStyle, Ui, UiBuilder,
};
use boo_plugin::style::{paint_icon, Icon, IconSize, Radius, Size, Space, Switch, Type};
use boo_plugin::Theme;

/// System body text: form rows, inputs, sidebar rows.
pub const BODY: Type = Type::Control;
/// Secondary text: help lines and details.
pub const SECONDARY: Type = Type::Caption;
/// Islands and form groups.
pub const RADIUS_GROUP: f32 = Radius::ISLAND;
/// Controls and selected rows.
pub const RADIUS_CONTROL: f32 = Radius::CONTROL;
/// Between islands and around them.
pub const GAP: f32 = Space::GAP;
/// Inside an island.
pub const INSET: f32 = Space::CONTENT_INSET;
/// A sidebar row.
pub const SIDEBAR_ROW: f32 = Size::CONTROL;
/// The smallest form row.
const ROW_MIN: f32 = Size::CONTROL_SM;
/// Space above and below a row's content.
const ROW_PAD: f32 = Space::MD;
/// Left and right padding inside a group.
const GROUP_PAD: f32 = Space::LG;
/// The icon column of a sidebar row or a list item.
const ICON_COLUMN: f32 = IconSize::STANDARD + Space::ICON_GAP;

/// One physical pixel.
pub fn hairline(ui: &Ui) -> f32 {
    1.0 / ui.ctx().pixels_per_point()
}

/// Widget colors, radii and text sizes of a native window, from `theme`.
pub fn apply_visuals(ui: &mut Ui, theme: &Theme) {
    let style = ui.style_mut();
    style.text_styles.insert(TextStyle::Body, BODY.font());
    style.text_styles.insert(TextStyle::Button, BODY.font());
    style.text_styles.insert(TextStyle::Small, SECONDARY.font());
    style.spacing.interact_size.y = ROW_MIN;
    style.spacing.button_padding = vec2(Space::MD, Space::XXS);
    style.spacing.item_spacing = vec2(Space::MD, Space::SM);
    let v = &mut style.visuals;
    v.override_text_color = Some(theme.text);
    v.hyperlink_color = theme.accent;
    v.selection.bg_fill = theme.accent.gamma_multiply(0.4);
    v.selection.stroke = Stroke::new(1.5, theme.focus_ring);
    v.extreme_bg_color = theme.surface;
    v.text_edit_bg_color = Some(theme.surface);
    v.window_fill = theme.raised;
    v.panel_fill = theme.surface;
    v.window_stroke = Stroke::new(1.0, theme.border);
    v.window_corner_radius = Radius::corners(RADIUS_GROUP);
    v.menu_corner_radius = Radius::corners(RADIUS_CONTROL);
    let radius = Radius::corners(RADIUS_CONTROL);
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, theme.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, theme.text);
    for (state, fill) in [
        (&mut w.inactive, theme.control_fill),
        (&mut w.hovered, theme.hover_fill),
        (&mut w.active, theme.hover_fill),
        (&mut w.open, theme.hover_fill),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, theme.border);
        state.fg_stroke = Stroke::new(1.0, theme.text);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
    w.active.bg_stroke = Stroke::new(1.0, theme.focus_ring);
}

/// Paints an island: a rounded `fill` with a hairline border.
pub fn island(ui: &Ui, rect: Rect, fill: Color32, theme: &Theme) {
    let radius = Radius::corners(RADIUS_GROUP);
    ui.painter().rect_filled(rect, radius, fill);
    let stroke = Stroke::new(hairline(ui), theme.border);
    ui.painter().rect_stroke(rect, radius, stroke, egui::StrokeKind::Inside);
}

/// A child ui that fills `rect`, clipped to it.
pub fn in_rect<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)), |ui| {
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        add(ui)
    })
    .inner
}

/// A small heading over a run of sidebar rows.
pub fn sidebar_heading(ui: &mut Ui, theme: &Theme, title: &str) {
    ui.add_space(Space::SM);
    ui.horizontal(|ui| {
        ui.add_space(INSET);
        ui.label(Type::Section.rich(title).color(theme.text_secondary));
    });
    ui.add_space(Space::XXS);
}

/// A sidebar row: an icon in a fixed column, then the title. `selected`
/// fills it with `tab_active`, hover with `hover_fill`.
pub fn sidebar_row(ui: &mut Ui, theme: &Theme, icon: Icon, title: &str, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), SIDEBAR_ROW), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let radius = Radius::corners(RADIUS_CONTROL);
        if selected {
            painter.rect_filled(rect, radius, theme.tab_active);
        } else if response.hovered() {
            painter.rect_filled(rect, radius, theme.hover_fill);
        }
        let icon_color = if selected { theme.accent } else { theme.text_secondary };
        let y = rect.center().y;
        let left = rect.left() + Space::MD;
        paint_icon(painter, egui::pos2(left + IconSize::STANDARD / 2.0, y), icon, IconSize::STANDARD, icon_color);
        let color = if selected { theme.tab_active_text } else { theme.text };
        painter.text(egui::pos2(left + ICON_COLUMN, y), Align2::LEFT_CENTER, title, BODY.font(), color);
    }
    response
}

/// A page title at the top of the content island.
pub fn page_title(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(Type::Title.rich(text).color(theme.text));
}

/// A grouped form: `title` over a rounded `raised` group whose rows are
/// split by hairlines. Add rows with [`Group::row`] and [`Group::item`].
pub fn group<R>(ui: &mut Ui, theme: &Theme, title: &str, add: impl FnOnce(&mut Group) -> R) -> R {
    ui.add_space(Space::XL);
    if !title.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(Space::XXS);
            ui.label(Type::Section.rich(title).color(theme.text_secondary));
        });
        ui.add_space(Space::XS);
    }
    let width = ui.available_width();
    // Paint the background behind rows drawn after it.
    let background = ui.painter().add(egui::Shape::Noop);
    let top = ui.cursor().top();
    let inner = ui.scope_builder(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(
                egui::pos2(ui.cursor().left() + GROUP_PAD, top),
                vec2(width - 2.0 * GROUP_PAD, f32::INFINITY),
            ))
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut group = Group { ui, theme, rows: 0 };
            let r = add(&mut group);
            if group.rows == 0 {
                group.ui.add_space(ROW_MIN);
            }
            r
        },
    );
    let height = inner.response.rect.height();
    let rect = Rect::from_min_size(egui::pos2(ui.cursor().left(), top), vec2(width, height));
    let radius = Radius::corners(RADIUS_GROUP);
    let line = hairline(ui);
    ui.painter().set(
        background,
        egui::Shape::Vec(vec![
            egui::epaint::RectShape::filled(rect, radius, theme.raised).into(),
            egui::epaint::RectShape::stroke(rect, radius, Stroke::new(line, theme.border), egui::StrokeKind::Inside)
                .into(),
        ]),
    );
    ui.advance_cursor_after_rect(rect);
    inner.inner
}

/// The rows of a [`group`].
pub struct Group<'a> {
    pub ui: &'a mut Ui,
    theme: &'a Theme,
    rows: usize,
}

impl Group<'_> {
    pub fn theme(&self) -> &Theme {
        self.theme
    }

    fn separator(&mut self) {
        if self.rows > 0 {
            let y = self.ui.cursor().top();
            let x = self.ui.max_rect().x_range();
            let stroke = Stroke::new(hairline(self.ui), self.theme.border);
            self.ui.painter().hline(x, y, stroke);
        }
        self.rows += 1;
    }

    /// A free row: whatever `add` draws, between separators like any row.
    pub fn block<R>(&mut self, add: impl FnOnce(&mut Ui) -> R) -> R {
        self.separator();
        self.ui.add_space(ROW_PAD);
        let out = add(self.ui);
        self.ui.add_space(ROW_PAD);
        out
    }

    /// A form row: `label` (and `help` under it) on the left, the control on
    /// the right, centered on the label.
    pub fn row<R>(&mut self, label: &str, help: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
        self.separator();
        let theme = self.theme;
        let ui = &mut *self.ui;
        ui.add_space(ROW_PAD);
        let width = ui.available_width();
        let label_width = (width * 0.55).max(140.0).min(width);
        let font = BODY.font();
        // The control centers on the label's first line; help text runs below.
        let line = ui.fonts_mut(|f| f.row_height(&font));
        let band = ROW_MIN.max(line);
        let out = ui
            .horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(label_width, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(label_width);
                    ui.add_space((band - line) / 2.0);
                    ui.label(BODY.rich(label).color(theme.text));
                    if !help.is_empty() {
                        ui.add_space(Space::XXS);
                        ui.label(SECONDARY.rich(help).color(theme.muted));
                    }
                });
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), band),
                    Layout::right_to_left(Align::Center),
                    control,
                )
                .inner
            })
            .inner;
        self.ui.add_space(ROW_PAD);
        out
    }

    /// A full-width clickable row (a list inside a group): `label`, a muted
    /// `detail` on the right, and a check mark when `selected`.
    pub fn item(&mut self, icon: Option<Icon>, label: &str, detail: &str, selected: bool) -> Response {
        self.separator();
        let theme = self.theme;
        let ui = &mut *self.ui;
        let height = ROW_MIN + 2.0 * ROW_PAD - Space::XXS;
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            if response.hovered() {
                let hover = rect.expand2(vec2(GROUP_PAD - Space::XS, -Space::XS));
                painter.rect_filled(hover, Radius::corners(RADIUS_CONTROL), theme.hover_fill);
            }
            let y = rect.center().y;
            let mut x = rect.left();
            if let Some(icon) = icon {
                paint_icon(painter, egui::pos2(x + IconSize::STANDARD / 2.0, y), icon, IconSize::STANDARD, theme.muted);
                x += ICON_COLUMN;
            }
            painter.text(egui::pos2(x, y), Align2::LEFT_CENTER, label, BODY.font(), theme.text);
            let mut right = rect.right();
            if selected {
                let center = egui::pos2(right - IconSize::STANDARD / 2.0, y);
                paint_icon(painter, center, Icon::Check, IconSize::STANDARD, theme.accent);
                right -= ICON_COLUMN + Space::SM;
            }
            if !detail.is_empty() {
                let font = SECONDARY.font();
                painter.text(egui::pos2(right, y), Align2::RIGHT_CENTER, detail, font, theme.muted);
            }
        }
        response
    }

    /// A muted line of text as a row (an empty list).
    pub fn note(&mut self, text: &str) {
        self.separator();
        self.ui.add_space(ROW_PAD);
        self.ui.label(BODY.rich(text).color(self.theme.muted));
        self.ui.add_space(ROW_PAD);
    }
}

/// A muted caption under a group: what its rows do, or how they apply.
pub fn footer(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.add_space(Space::XS);
    // A frame, not `horizontal_wrapped`: that indents only the first line.
    egui::Frame::NONE.inner_margin(egui::Margin { left: Space::XXS as i8, ..Default::default() }).show(ui, |ui| {
        ui.label(SECONDARY.rich(text).color(theme.muted));
    });
}

/// A paragraph of muted text at the top of a page, under its title.
pub fn description(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.add_space(Space::XS);
    ui.label(SECONDARY.rich(text).color(theme.text_secondary));
}

/// A macOS switch: accent when on, `control_fill` when off. The shared
/// [`Switch`] widget, named `label` for screen readers; changed when
/// clicked.
pub fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    ui.add(Switch::new(on).label(label))
}

/// A text field with a leading magnifier: the sidebar's search box.
pub fn search(ui: &mut Ui, theme: &Theme, query: &mut String, hint: &str) -> Response {
    let edit = egui::TextEdit::singleline(query)
        .hint_text(BODY.rich(hint).color(theme.text_tertiary))
        .desired_width(f32::INFINITY)
        .margin(egui::Margin {
            left: (Space::SM + IconSize::INLINE + Space::SM) as i8,
            right: Space::MD as i8,
            top: Space::XS as i8,
            bottom: Space::XS as i8,
        })
        .font(BODY.font());
    let response = ui.add(edit);
    let center = egui::pos2(response.rect.left() + Space::SM + IconSize::INLINE / 2.0, response.rect.center().y);
    paint_icon(ui.painter(), center, Icon::Search, IconSize::INLINE, theme.text_tertiary);
    response
}
