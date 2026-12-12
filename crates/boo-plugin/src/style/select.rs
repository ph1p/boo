//! A pop-up button: the current choice and an up/down chevron; a click opens
//! the options as a menu with a checkmark on the current one.
//!
//! On macOS and Windows the menu is native, through [`ActionMenu`] (the
//! host shows it with muda at the pointer, so it works from a plugin's own
//! window too). Elsewhere it is an egui popup under the button, drawn in the
//! button's own viewport.
//!
//! ```ignore
//! let mut size = InterfaceSize::Medium;
//! if ui.add(Select::new("size", &mut size).option(InterfaceSize::Small, "Small")).changed() {}
//! ```

use egui::{pos2, vec2, Color32, IdSalt, Rect, Response, Sense, Stroke, StrokeKind, Ui, Widget, WidgetInfo};

use super::{
    paint_icon, ButtonColors, ButtonSize, ButtonState, ButtonVariant, Icon, IconSize, Motion, Radius, Size, Space, Type,
};
use crate::menu::{ActionMenu, MenuItem};
use crate::theme::Theme;

/// The chevrons' side, and their overlap when stacked.
const CHEVRON: f32 = 9.0;
/// The accent box the chevrons sit in, as on an NSPopUpButton.
const BOX: f32 = CHEVRON + 2.0 * Space::XS - 1.0;

/// A pop-up button over `T`; `changed()` on a pick. Shows `placeholder`
/// when the current value is none of the options.
#[must_use = "add it with `ui.add(select)`"]
pub struct Select<'a, T> {
    id_salt: IdSalt,
    current: &'a mut T,
    options: Vec<(T, String)>,
    size: ButtonSize,
    width: Option<f32>,
    enabled: bool,
    placeholder: String,
    color: Option<Color32>,
    hairline: bool,
}

impl<'a, T: PartialEq + Clone + Send + Sync + 'static> Select<'a, T> {
    /// A select over `current`; `id_salt` keeps its menu apart from other
    /// selects in the same [`Ui`].
    pub fn new(id_salt: impl egui::AsIdSalt, current: &'a mut T) -> Self {
        Self {
            id_salt: IdSalt::new(&id_salt),
            current,
            options: Vec::new(),
            size: ButtonSize::Md,
            width: None,
            enabled: true,
            placeholder: "—".into(),
            color: None,
            hairline: false,
        }
    }

    /// Adds an option.
    pub fn option(mut self, value: T, label: impl Into<String>) -> Self {
        self.options.push((value, label.into()));
        self
    }

    /// Adds every option of `options`.
    pub fn options<L: Into<String>>(mut self, options: impl IntoIterator<Item = (T, L)>) -> Self {
        self.options.extend(options.into_iter().map(|(v, l)| (v, l.into())));
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// A fixed width; by default the widest option's.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The label in `color` instead of the theme's text (a warning tone).
    pub fn color(mut self, color: Color32) -> Self {
        self.color = Some(color);
        self
    }

    /// The macOS settings look: a neutral fill, a hairline border and muted
    /// chevrons with no accent box behind them.
    pub fn hairline(mut self) -> Self {
        self.hairline = true;
        self
    }

    /// The label when no option matches the current value.
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// The index of the current value among the options.
    pub fn selected(&self) -> Option<usize> {
        self.options.iter().position(|(v, _)| v == self.current)
    }

    /// The label shown on the button.
    pub fn label(&self) -> &str {
        self.selected().map_or(self.placeholder.as_str(), |i| self.options[i].1.as_str())
    }

    /// Makes option `index` current; `true` when that changed the value.
    pub fn pick(&mut self, index: usize) -> bool {
        match self.options.get(index) {
            Some((value, _)) if value != self.current => {
                *self.current = value.clone();
                true
            }
            _ => false,
        }
    }

    /// The menu of the options, the current one checked.
    pub fn menu(&self) -> ActionMenu<usize> {
        let selected = self.selected();
        let mut menu = ActionMenu::new();
        for (i, (_, label)) in self.options.iter().enumerate() {
            menu.add(MenuItem::new("", label.clone()).checked(selected == Some(i)), i);
        }
        menu
    }

    /// The width for a widest label of `label` points.
    pub fn desired_width(&self, label: f32) -> f32 {
        let chevrons = if self.hairline { CHEVRON + self.size.padding() } else { BOX + Space::XXS };
        self.width.unwrap_or(label + self.size.padding() + Space::SM + chevrons)
    }
}

/// Whether the platform shows the menu natively.
const NATIVE: bool = cfg!(any(target_os = "macos", windows));

impl<T: PartialEq + Clone + Send + Sync + 'static> Widget for Select<'_, T> {
    fn ui(mut self, ui: &mut Ui) -> Response {
        let theme = Theme::of(ui.ctx());
        let id = ui.make_persistent_id(self.id_salt);
        let font = Type::Control.font();
        let painter = ui.painter().clone();
        let widest = self
            .options
            .iter()
            .map(|(_, l)| l.as_str())
            .chain(std::iter::once(self.placeholder.as_str()))
            .map(|l| painter.layout_no_wrap(l.to_string(), font.clone(), Color32::PLACEHOLDER).size().x)
            .fold(0.0, f32::max);
        let size = vec2(self.desired_width(widest), self.size.height());
        let enabled = self.enabled && ui.is_enabled();
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let mut response = ui.interact(rect, id, sense);
        response.widget_info(|| WidgetInfo::labeled(egui::Role::ComboBox, enabled, self.label()));

        // A pick from the native menu arrives on a later frame.
        if let Some(index) = ActionMenu::<usize>::take(ui.ctx(), id) {
            if self.pick(index) {
                response.mark_changed();
            }
        }
        if enabled && response.has_focus() {
            let delta =
                ui.input(|i| i.key_pressed(egui::Key::ArrowDown) as i32 - i.key_pressed(egui::Key::ArrowUp) as i32);
            if delta != 0 && !self.options.is_empty() {
                let n = self.options.len() as i32;
                let next = self.selected().map_or(0, |i| (i as i32 + delta).clamp(0, n - 1));
                if self.pick(next as usize) {
                    response.mark_changed();
                }
            }
        }

        if NATIVE {
            if response.clicked() {
                self.menu().show_for(ui.ctx(), id, &response);
            }
        } else {
            let selected = self.selected();
            let mut picked = None;
            egui::Popup::menu(&response).width(rect.width()).show(|ui| {
                let theme = Theme::of(ui.ctx());
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let width = ui.available_width();
                for (i, (_, label)) in self.options.iter().enumerate() {
                    let (row, hit) = ui.allocate_exact_size(vec2(width, Size::ROW), Sense::click());
                    if hit.hovered() {
                        ui.painter().rect_filled(
                            row,
                            egui::CornerRadius::same(Radius::CONTROL as u8),
                            theme.hover_fill,
                        );
                    }
                    let gutter = Space::MD + IconSize::INLINE + Space::ICON_GAP;
                    if selected == Some(i) {
                        let center = pos2(row.left() + Space::MD + IconSize::INLINE / 2.0, row.center().y);
                        paint_icon(ui.painter(), center, Icon::Check, IconSize::INLINE, theme.text);
                    }
                    ui.painter().text(
                        pos2(row.left() + gutter, row.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        Type::Body.font(),
                        theme.text,
                    );
                    if hit.clicked() {
                        picked = Some(i);
                        ui.close();
                    }
                }
            });
            if picked.is_some_and(|i| self.pick(i)) {
                response.mark_changed();
            }
        }

        if ui.is_rect_visible(rect) {
            let ctx = ui.ctx();
            let hover = ctx.animate_bool_with_time(
                id.with("hover"),
                enabled && response.hovered(),
                Motion::secs(ctx, Motion::HOVER),
            );
            let press = ctx.animate_bool_with_time(
                id.with("press"),
                enabled && response.is_pointer_button_down_on(),
                Motion::secs(ctx, Motion::PRESS),
            );
            let state = ButtonState { hover, press, enabled, selected: false, confirming: false };
            let colors = ButtonColors::resolve(ButtonVariant::Secondary, &theme, state);
            if self.hairline {
                painter.rect_filled(rect, Radius::CONTROL, theme.control_fill);
                let lift = (hover + press * 0.5).min(1.0);
                if lift > 0.0 {
                    painter.rect_filled(rect, Radius::CONTROL, theme.hover_fill.gamma_multiply(lift));
                }
                let border = Stroke::new(1.0 / ctx.pixels_per_point(), theme.border);
                painter.rect_stroke(rect, Radius::CONTROL, border, StrokeKind::Inside);
            } else {
                painter.rect_filled(rect, Radius::CONTROL, colors.fill);
            }
            let pad = self.size.padding();
            let mid = rect.center().y;
            let text_color = match (self.color, self.selected()) {
                (Some(color), _) if enabled => color,
                (_, Some(_)) => colors.text,
                (_, None) => theme.text_secondary,
            };
            let galley = painter.layout_no_wrap(self.label().to_string(), font, text_color);
            let chevrons = if self.hairline {
                let right = rect.right() - pad;
                Rect::from_min_max(pos2(right - CHEVRON, rect.top()), pos2(right, rect.bottom()))
            } else {
                chevron_box(rect)
            };
            let text_rect = rect.with_max_x(chevrons.left() - Space::SM);
            painter.with_clip_rect(text_rect).galley(
                pos2(rect.left() + pad, mid - galley.size().y / 2.0),
                galley,
                text_color,
            );
            if self.hairline {
                let color = if enabled { theme.text_secondary } else { theme.text_tertiary };
                paint_chevrons(&painter, chevrons.center(), color);
            } else {
                paint_chevron_box(&painter, chevrons, &theme, enabled);
            }
            if response.has_focus() {
                painter.rect_stroke(rect, Radius::CONTROL, Stroke::new(2.0, theme.focus_ring), StrokeKind::Outside);
            }
        }
        response
    }
}

/// Where a pop-up button's chevron box sits in a control of `rect`: its
/// right end, inset a little. A combo box puts its menu button there too.
pub fn chevron_box(rect: Rect) -> Rect {
    Rect::from_min_max(
        pos2(rect.right() - Space::XXS - BOX, rect.top() + Space::XXS),
        pos2(rect.right() - Space::XXS, rect.bottom() - Space::XXS),
    )
}

/// Paints the up/down chevrons in `rect`, on an accent box while `enabled`.
pub fn paint_chevron_box(painter: &egui::Painter, rect: Rect, theme: &Theme, enabled: bool) {
    let chevron = if enabled {
        painter.rect_filled(rect, (Radius::CONTROL - Space::XXS).max(1.0), theme.accent);
        super::on_color(theme.accent, theme)
    } else {
        theme.text_tertiary
    };
    paint_chevrons(painter, rect.center(), chevron);
}

/// The stacked up/down chevron pair centred on `c`.
fn paint_chevrons(painter: &egui::Painter, c: egui::Pos2, color: Color32) {
    paint_icon(painter, pos2(c.x, c.y - CHEVRON * 0.3), Icon::ChevronUp, CHEVRON, color);
    paint_icon(painter, pos2(c.x, c.y + CHEVRON * 0.3), Icon::ChevronDown, CHEVRON, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Id;

    fn select(current: &mut u8) -> Select<'_, u8> {
        Select::new("t", current).option(1, "One").option(2, "Two").option(3, "Three")
    }

    #[test]
    fn label_follows_the_current_value() {
        let mut v = 2;
        assert_eq!(select(&mut v).label(), "Two");
        let mut v = 9;
        assert_eq!(select(&mut v).label(), "—");
        let mut v = 9;
        assert_eq!(select(&mut v).placeholder("None").label(), "None");
    }

    #[test]
    fn pick_sets_the_value_and_reports_a_change() {
        let mut v = 1;
        let mut s = select(&mut v);
        assert!(!s.pick(0));
        assert!(s.pick(2));
        assert!(!s.pick(7));
        assert_eq!(v, 3);
    }

    #[test]
    fn menu_checks_only_the_current_option() {
        let mut v = 2;
        let (menu, actions) = select(&mut v).menu().finish();
        assert_eq!(actions, vec![0, 1, 2]);
        let checks: Vec<_> = menu
            .entries
            .iter()
            .map(|e| match e {
                crate::menu::MenuEntry::Item(item) => item.checked,
                _ => None,
            })
            .collect();
        assert_eq!(checks, vec![Some(false), Some(true), Some(false)]);
    }

    #[test]
    fn a_native_pick_changes_the_value() {
        let ctx = egui::Context::default();
        let mut v = 1u8;
        let mut changed = false;
        let frame = |ctx: &egui::Context, v: &mut u8, changed: &mut bool| {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                *changed |= ui.add(select(v)).changed();
            })
            .textures_delta
            .clear();
        };
        frame(&ctx, &mut v, &mut changed);
        // What the host does for a click on "Three" in the native menu.
        let ui_id = find_owner(&ctx);
        select(&mut 1).menu().show(&ctx, ui_id);
        let _ = crate::menu::take_request(&ctx);
        crate::menu::deliver(&ctx, ui_id, "2");
        frame(&ctx, &mut v, &mut changed);
        assert!(changed);
        assert_eq!(v, 3);
    }

    /// The id the select's menu uses: the root ui's persistent id for "t".
    fn find_owner(ctx: &egui::Context) -> Id {
        let mut out = Id::NULL;
        ctx.run_ui(egui::RawInput::default(), |ui| out = ui.make_persistent_id(IdSalt::new("t")))
            .textures_delta
            .clear();
        out
    }
}
