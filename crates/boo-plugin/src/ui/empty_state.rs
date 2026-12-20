//! [`EmptyState`]: the one placeholder every panel, island and viewer shows
//! when it has nothing to list, cannot reach its source or is still loading.
//!
//! Anatomy (styleguide "Empty state"), top to bottom and centred:
//!
//! 1. A [`IconSize::HERO`] glyph in `text_tertiary` (`error` for a failure),
//!    or a spinner while loading.
//! 2. A [`Type::BodyStrong`] title in `text`.
//! 3. One short [`Type::Caption`] line of help in `text_secondary`, wrapped.
//! 4. An optional large primary button, then an optional secondary one.
//!
//! By default the block fills the height left in the panel and sits a little
//! above its middle. [`EmptyState::inline`] draws it in place instead, for a
//! state inside one section of a longer panel.

use egui::{pos2, vec2, Align, Label, Layout, Rect, Sense, Ui, UiBuilder};

use crate::style::{paint_icon, Button, ButtonSize, Icon, IconSize, Size, Space, Type};
use crate::theme::Theme;

/// The widest the text column grows, so lines stay short in a wide tab.
pub const EMPTY_STATE_MAX_WIDTH: f32 = 320.0;
/// Where the block sits in the free height: 0 at the top, 0.5 in the middle.
/// A little above the middle reads as centred.
const OPTICAL_CENTRE: f32 = 0.4;
/// The error hero's strength, so it does not shout louder than the title.
const ERROR_HERO_ALPHA: f32 = 0.85;

/// What sits above the title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hero {
    Icon(Icon),
    Spinner,
}

/// A centred placeholder: icon, title, one line of help and up to two
/// buttons. Build it, then [`show`](Self::show) it.
///
/// ```ignore
/// let response = EmptyState::new(Icon::Bookmark, "No bookmarks yet")
///     .body("Save folders you open often.")
///     .action_icon("Add bookmark", Icon::Plus)
///     .show(ui, theme);
/// if response.action { /* ... */ }
/// ```
#[must_use = "an EmptyState draws nothing until `show` is called"]
#[derive(Clone, Debug)]
pub struct EmptyState<'a> {
    hero: Hero,
    title: &'a str,
    body: &'a str,
    action: Option<(&'a str, Option<Icon>)>,
    secondary: Option<&'a str>,
    error: bool,
    inline: bool,
}

/// Which of an [`EmptyState`]'s buttons was clicked this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EmptyResponse {
    /// The primary button.
    pub action: bool,
    /// The secondary button.
    pub secondary: bool,
}

impl<'a> EmptyState<'a> {
    /// A state with `icon` over `title`.
    pub fn new(icon: Icon, title: &'a str) -> Self {
        Self { hero: Hero::Icon(icon), title, body: "", action: None, secondary: None, error: false, inline: false }
    }

    /// A load in flight: a spinner over `title`.
    pub fn loading(title: &'a str) -> Self {
        Self { hero: Hero::Spinner, ..Self::new(Icon::Loader, title) }
    }

    /// A failure: the hero turns the error colour. Pair it with
    /// [`Icon::CircleAlert`] or an icon of the thing that failed.
    pub fn error(mut self) -> Self {
        self.error = true;
        self
    }

    /// The line of help under the title. Keep it to one short sentence.
    pub fn body(mut self, body: &'a str) -> Self {
        self.body = body;
        self
    }

    /// A large primary button under the text.
    pub fn action(mut self, label: &'a str) -> Self {
        self.action = Some((label, None));
        self
    }

    /// A large primary button with a leading icon.
    pub fn action_icon(mut self, label: &'a str, icon: Icon) -> Self {
        self.action = Some((label, Some(icon)));
        self
    }

    /// A secondary button, under the primary one when there is one.
    pub fn secondary(mut self, label: &'a str) -> Self {
        self.secondary = Some(label);
        self
    }

    /// Draws in place with a [`Space::XL`] margin above and below, instead
    /// of filling and centring in the height left.
    pub fn inline(mut self) -> Self {
        self.inline = true;
        self
    }

    /// Draws the state. Returns which button was clicked.
    pub fn show(self, ui: &mut Ui, theme: &Theme) -> EmptyResponse {
        self.show_with(ui, theme, |_| {}).0
    }

    /// Draws the state, then `extra` centred under its buttons (a row of
    /// buttons the builder does not cover).
    pub fn show_with<R>(self, ui: &mut Ui, theme: &Theme, extra: impl FnOnce(&mut Ui) -> R) -> (EmptyResponse, R) {
        let id = ui.scope_id().with(("boo_empty_state", self.title));
        let full = ui.available_rect_before_wrap();
        // In a scroll area the space below is unbounded: centre in what shows.
        let bottom = full.bottom().min(ui.clip_rect().bottom());
        let width = column_width(full.width());
        let free = (bottom - full.top()).max(0.0);
        let height = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or_else(|| self.estimate());
        let top = if self.inline { Space::XL } else { offset(free, height) };
        let area = Rect::from_min_max(
            pos2(full.center().x - width / 2.0, full.top() + top),
            pos2(full.center().x + width / 2.0, full.top() + top + height.max(Size::ROW)),
        );
        let inner = ui.scope_builder(UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Center)), |ui| {
            ui.set_width(width);
            self.content(ui, theme, extra)
        });
        let drawn = inner.response.rect.height();
        if (drawn - height).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(id, drawn));
            ui.ctx().request_discard("empty state measured");
        }
        let used = if self.inline { top + drawn + Space::XL } else { (top + drawn + Space::XL).max(free) };
        ui.advance_cursor_after_rect(Rect::from_min_size(full.min, vec2(full.width(), used)));
        inner.inner
    }

    fn content<R>(&self, ui: &mut Ui, theme: &Theme, extra: impl FnOnce(&mut Ui) -> R) -> (EmptyResponse, R) {
        ui.spacing_mut().item_spacing.y = 0.0;
        match self.hero {
            Hero::Icon(icon) => {
                let color = if self.error { theme.error.gamma_multiply(ERROR_HERO_ALPHA) } else { theme.text_tertiary };
                let (rect, _) = ui.allocate_exact_size(vec2(IconSize::HERO, IconSize::HERO), Sense::hover());
                paint_icon(ui.painter(), rect.center(), icon, IconSize::HERO, color);
            }
            Hero::Spinner => {
                ui.add(egui::Spinner::new().size(IconSize::HERO).color(theme.text_tertiary));
            }
        }
        ui.add_space(Space::MD);
        ui.add(Label::new(Type::BodyStrong.rich(self.title).color(theme.text)).wrap());
        if !self.body.is_empty() {
            ui.add_space(Space::XXS);
            ui.add(Label::new(Type::Caption.rich(self.body).color(theme.text_secondary)).wrap());
        }
        let mut response = EmptyResponse::default();
        if self.action.is_some() || self.secondary.is_some() {
            ui.add_space(Space::LG);
        }
        if let Some((label, icon)) = self.action {
            let mut button = Button::primary(label).size(ButtonSize::Lg);
            if let Some(icon) = icon {
                button = button.icon(icon);
            }
            response.action = ui.add(button).clicked();
        }
        if let Some(label) = self.secondary {
            if self.action.is_some() {
                ui.add_space(Space::XS);
            }
            response.secondary = ui.add(Button::secondary(label)).clicked();
        }
        let extra = extra(ui);
        (response, extra)
    }

    /// The block's height before it was ever drawn, close enough that the
    /// first frame does not jump.
    fn estimate(&self) -> f32 {
        let line = Size::ROW;
        let mut height = IconSize::HERO + Space::MD + line;
        if !self.body.is_empty() {
            height += Space::XXS + line;
        }
        if self.action.is_some() || self.secondary.is_some() {
            height += Space::LG + Size::CONTROL_LG;
        }
        if self.action.is_some() && self.secondary.is_some() {
            height += Space::XS + Size::CONTROL;
        }
        height
    }
}

/// The text column's width in a panel `available` wide.
fn column_width(available: f32) -> f32 {
    (available - 2.0 * Space::LG).clamp(0.0, EMPTY_STATE_MAX_WIDTH)
}

/// The gap above a block `height` high in `free` height: a little above the
/// middle, never closer to the top than [`Space::XL`].
fn offset(free: f32, height: f32) -> f32 {
    ((free - height) * OPTICAL_CENTRE).max(Space::XL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_sits_a_little_above_the_middle() {
        let top = offset(500.0, 100.0);
        assert!(top < (500.0 - 100.0) / 2.0);
        assert!(top > Space::XL);
    }

    #[test]
    fn a_short_panel_keeps_a_top_margin() {
        assert_eq!(offset(80.0, 100.0), Space::XL);
    }

    #[test]
    fn the_column_stays_narrow_in_wide_tabs_and_fits_narrow_ones() {
        assert_eq!(column_width(2000.0), EMPTY_STATE_MAX_WIDTH);
        assert_eq!(column_width(200.0), 200.0 - 2.0 * Space::LG);
        assert_eq!(column_width(10.0), 0.0);
    }

    #[test]
    fn buttons_report_no_click_without_input() {
        let ctx = egui::Context::default();
        let theme = Theme::default();
        let mut response = None;
        ctx.run_ui(Default::default(), |ui| {
            response = Some(
                EmptyState::new(Icon::Folder, "Nothing here")
                    .body("Open a folder to see its files.")
                    .action_icon("Open folder", Icon::Plus)
                    .secondary("Learn more")
                    .show(ui, &theme),
            );
        })
        .textures_delta
        .clear();
        assert_eq!(response, Some(EmptyResponse::default()));
    }

    #[test]
    fn a_filled_state_takes_the_height_left_and_an_inline_one_does_not() {
        let ctx = egui::Context::default();
        let theme = Theme::default();
        ctx.run_ui(Default::default(), |ui| {
            let free = ui.available_height();
            EmptyState::new(Icon::Folder, "Inline").inline().show(ui, &theme);
            let after_inline = ui.available_height();
            assert!(after_inline > free / 2.0, "inline took {} of {free}", free - after_inline);
            EmptyState::loading("Loading").show(ui, &theme);
            assert!(ui.available_height() < 1.0, "left {}", ui.available_height());
        })
        .textures_delta
        .clear();
    }
}
