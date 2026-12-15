//! A macOS preferences look for native windows: sidebar rows, grouped form
//! rows in rounded inset groups with hairline separators, and a switch.
//! Colors come from the theme tokens, so every theme and light/dark work.
//! Type, spacing, radii and icons come from [`crate::style`].

use crate::style::{paint_icon, Button, ButtonSize, Icon, IconSize, Radius, Size, Space, Switch, Type};
use crate::Theme;
use egui::{self, vec2, Align, Align2, Color32, Layout, Rect, Response, Sense, Stroke, TextStyle, Ui, UiBuilder};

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

/// The reset button left of a row's control and its gap. Reserved on
/// every row, so the label wraps before it and never runs underneath.
pub const RESET_COLUMN: f32 = Size::CONTROL_SM + Space::SM;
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
    v.selection.stroke = Stroke::new(1.0, theme.focus_ring);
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
    super::island(ui, rect, fill, theme);
}

/// A child ui that fills `rect`, clipped to it.
pub fn in_rect<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    super::in_rect(ui, rect, add)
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

/// What a group's heading shows.
#[derive(Clone, Copy, Debug, Default)]
pub struct Head<'a> {
    pub title: &'a str,
    /// A muted line of text under the title (a plugin's description).
    pub subtitle: &'a str,
    /// A link at the right end of the heading ("Go to page").
    pub link: Option<&'a str>,
    /// `Some(open)`: the heading folds the group; a closed group shows no rows.
    pub fold: Option<bool>,
}

/// What [`group_with`] drew and what was clicked.
#[derive(Debug)]
pub struct Shown<R> {
    /// The rows' result; `None` while the group is folded.
    pub inner: Option<R>,
    pub link_clicked: bool,
    pub fold_clicked: bool,
}

/// A grouped form: `title` over a rounded `raised` group whose rows are
/// split by hairlines. Add rows with [`Group::row`] and [`Group::item`].
pub fn group<R>(ui: &mut Ui, theme: &Theme, title: &str, add: impl FnOnce(&mut Group) -> R) -> R {
    group_with(ui, theme, Head { title, ..Head::default() }, add).inner.expect("a group without a fold is drawn")
}

/// The heading of a group: an optional chevron, the title, a link on the
/// right. Returns `(link clicked, fold clicked)`.
fn heading(ui: &mut Ui, theme: &Theme, head: &Head) -> (bool, bool) {
    if head.title.is_empty() && head.subtitle.is_empty() && head.link.is_none() && head.fold.is_none() {
        return (false, false);
    }
    let (mut link_clicked, mut fold_clicked) = (false, false);
    if !head.title.is_empty() || head.link.is_some() || head.fold.is_some() {
        let title = egui::WidgetText::from(Type::Section.rich(head.title).color(theme.text_secondary)).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            TextStyle::Body,
        );
        let line = title.size().y.max(IconSize::INLINE);
        let sense = if head.fold.is_some() { Sense::click() } else { Sense::hover() };
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), line), sense);
        let y = rect.center().y;
        let mut x = rect.left() + Space::XXS;
        if let Some(open) = head.fold {
            let icon = if open { Icon::ChevronDown } else { Icon::ChevronRight };
            paint_icon(
                ui.painter(),
                egui::pos2(x + IconSize::INLINE / 2.0, y),
                icon,
                IconSize::INLINE,
                theme.text_secondary,
            );
            x += IconSize::INLINE + Space::XS;
            fold_clicked = response.clicked();
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }
        ui.painter().galley(egui::pos2(x, y - title.size().y / 2.0), title, theme.text_secondary);
        if let Some(link) = head.link {
            let galley = ui.painter().layout_no_wrap(link.to_string(), SECONDARY.font(), theme.accent);
            let size = galley.size();
            let link_rect = Rect::from_min_size(egui::pos2(rect.right() - Space::XXS - size.x, y - size.y / 2.0), size);
            let id = ui.make_persistent_id(("boo.form.link", head.title));
            let response = ui.interact(link_rect.expand(Space::XXS), id, Sense::click());
            let color = if response.hovered() { theme.text } else { theme.accent };
            ui.painter().galley(link_rect.min, galley, color);
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            link_clicked = response.clicked();
        }
        ui.add_space(Space::XS);
    }
    if !head.subtitle.is_empty() {
        egui::Frame::NONE.inner_margin(egui::Margin { left: Space::XXS as i8, ..Default::default() }).show(ui, |ui| {
            ui.label(SECONDARY.rich(head.subtitle).color(theme.text_secondary));
        });
        ui.add_space(Space::XS);
    }
    (link_clicked, fold_clicked)
}

/// A group with a full [`Head`]: subtitle, link, fold. `add` runs unless the
/// group is folded.
pub fn group_with<R>(ui: &mut Ui, theme: &Theme, head: Head, add: impl FnOnce(&mut Group) -> R) -> Shown<R> {
    ui.add_space(Space::XL);
    let (link_clicked, fold_clicked) = heading(ui, theme, &head);
    if head.fold == Some(false) {
        return Shown { inner: None, link_clicked, fold_clicked };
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
            let mut group = Group { ui, theme, rows: 0, reset: false };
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
    Shown { inner: Some(inner.inner), link_clicked, fold_clicked }
}

/// The rows of a [`group`].
pub struct Group<'a> {
    pub ui: &'a mut Ui,
    theme: &'a Theme,
    rows: usize,
    reset: bool,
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
        self.row_with(Row { label, help, ..Row::default() }, control)
    }

    /// A [`row`](Self::row) with a modified mark, an "applies on restart"
    /// pill and an error line under the help.
    ///
    /// A row with only a label centres it on the control band, so the space
    /// above and below is the same. A row with help or an error starts the
    /// label at the top pad and centres the control on the whole label block
    /// (label and help lines). A modified row gets a reset button left of the control, read
    /// back with [`Group::take_reset`]; an unmodified row reserves no space
    /// for it, so every control sits flush right.
    pub fn row_with<R>(&mut self, row: Row, control: impl FnOnce(&mut Ui) -> R) -> R {
        self.separator();
        let theme = self.theme;
        let ui = &mut *self.ui;
        ui.add_space(ROW_PAD);
        let width = ui.available_width();
        let label_width = (width - control_width(width) - RESET_COLUMN - Space::MD).max(140.0).min(width);
        // The label's real first-line height, so text and control share a centre.
        let line = ui.painter().layout_no_wrap(row.label.to_string(), BODY.font(), theme.text).size().y;
        // A control taller than one line (a multiline field) gets a band its
        // height, measured last frame, so it does not spill into its neighbours.
        let tall_id = ui.scope_id().with(("boo.form.row", row.label));
        let tall = ui.data(|d| d.get_temp::<f32>(tall_id)).unwrap_or(0.0);
        let band = Size::CONTROL.max(line).max(tall);
        let subtitled = !row.help.is_empty() || row.problem.is_some();
        let top = ui.cursor().top();
        let left = ui.cursor().left();
        let lift = if subtitled { 0.0 } else { (band - line) / 2.0 };
        let label = ui.scope_builder(
            UiBuilder::new()
                .max_rect(Rect::from_min_size(egui::pos2(left, top + lift), vec2(label_width, f32::INFINITY)))
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                // A wrapped row is at least `interact_size.y` tall and centres
                // its text in it; zero it so the label starts at the line top.
                ui.spacing_mut().interact_size.y = 0.0;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = Space::XS;
                    if let Some(icon) = row.icon {
                        ui.label(icon.rich(IconSize::INLINE).color(theme.text_secondary));
                        ui.add_space(Space::XXS);
                    }
                    ui.label(BODY.rich(row.label).color(theme.text));
                    if row.modified {
                        modified_dot(ui, theme);
                    }
                    if row.restart {
                        restart_pill(ui, theme);
                    }
                });
                if !row.help.is_empty() {
                    ui.add_space(Space::XXS);
                    ui.label(SECONDARY.rich(row.help).color(theme.text_secondary));
                }
                if let Some(problem) = row.problem {
                    ui.add_space(Space::XXS);
                    ui.label(SECONDARY.rich(problem).color(theme.error));
                }
            },
        );
        // The control centres on the whole row: the label plus its help lines.
        let center = if subtitled {
            (top + label.response.rect.bottom().max(top + band)) / 2.0
        } else {
            top + lift + line / 2.0
        };
        let x = left + label_width + Space::MD;
        let slot =
            Rect::from_min_max(egui::pos2(x, center - band / 2.0), egui::pos2(left + width, center + band / 2.0));
        let mut reset = false;
        let control =
            ui.scope_builder(UiBuilder::new().max_rect(slot).layout(Layout::right_to_left(Align::Center)), |ui| {
                let out = control(ui);
                if row.modified {
                    ui.add_space(Space::SM);
                    let button = Button::icon_only(Icon::RotateCcw).size(ButtonSize::Sm).tooltip("Reset to default");
                    let response = ui.add(button);
                    response.ctx.accesskit_node_builder(response.id, |node| node.set_label("Reset to default"));
                    reset = response.clicked();
                }
                out
            });
        let height = control.response.rect.height();
        let measured = if height > Size::CONTROL.max(line) { height } else { 0.0 };
        if (measured - tall).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(tall_id, measured));
            ui.ctx().request_repaint();
        }
        let out = control.inner;
        let bottom = label.response.rect.bottom().max(if subtitled { center + band / 2.0 } else { top + band });
        ui.advance_cursor_after_rect(Rect::from_min_max(egui::pos2(left, top), egui::pos2(left + width, bottom)));
        self.reset = reset;
        self.ui.add_space(ROW_PAD);
        out
    }

    /// Whether the last [`row_with`](Self::row_with)'s reset button was
    /// clicked; clears it.
    pub fn take_reset(&mut self) -> bool {
        std::mem::take(&mut self.reset)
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
                painter.text(egui::pos2(right, y), Align2::RIGHT_CENTER, detail, font, theme.text_secondary);
            }
        }
        response
    }

    /// A muted line of text as a row (an empty list).
    pub fn note(&mut self, text: &str) {
        self.separator();
        self.ui.add_space(ROW_PAD);
        self.ui.label(BODY.rich(text).color(self.theme.text_secondary));
        self.ui.add_space(ROW_PAD);
    }
}

/// What a form row shows besides its control.
#[derive(Clone, Copy, Default)]
pub struct Row<'a> {
    /// A glyph before the label, drawn in the icon font.
    pub icon: Option<Icon>,
    pub label: &'a str,
    pub help: &'a str,
    /// The value differs from its default: a small accent dot after the label.
    pub modified: bool,
    /// The change takes effect after a restart: a pill after the label.
    pub restart: bool,
    /// An error under the help, in the error colour.
    pub problem: Option<&'a str>,
}

/// The width of a row's control for a group `total` wide: 40% of it, kept
/// between 160 and 280 points.
pub fn control_width(total: f32) -> f32 {
    (total * 0.4).clamp(160.0, 280.0)
}

fn modified_dot(ui: &mut Ui, theme: &Theme) {
    let size = Space::XS + 1.0;
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    ui.painter().circle_filled(rect.center(), size / 2.0, theme.accent);
    response.on_hover_text("Changed from the default");
}

fn restart_pill(ui: &mut Ui, theme: &Theme) {
    let galley = ui.painter().layout_no_wrap("Applies on restart".to_string(), SECONDARY.font(), theme.text_secondary);
    let pad = vec2(Space::XS, Space::XXS);
    let (rect, _) = ui.allocate_exact_size(galley.size() + 2.0 * pad, Sense::hover());
    ui.painter().rect_stroke(
        rect,
        Radius::corners(rect.height() / 2.0),
        Stroke::new(hairline(ui), theme.border),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(rect.min + pad, galley, theme.text_secondary);
}

/// A muted caption under a group: what its rows do, or how they apply.
pub fn footer(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.add_space(Space::XS);
    // A frame, not `horizontal_wrapped`: that indents only the first line.
    egui::Frame::NONE.inner_margin(egui::Margin { left: Space::XXS as i8, ..Default::default() }).show(ui, |ui| {
        ui.label(SECONDARY.rich(text).color(theme.text_secondary));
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
