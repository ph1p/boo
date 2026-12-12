//! The theme picker of the settings Theme page: a grid of cards, each a live
//! mini terminal in the theme's own colors (a prompt, a listing, a cursor and
//! the ANSI swatches) over its name. The selected card has an accent ring and
//! a check badge.

use boo_plugin::egui::{self, pos2, vec2, Align2, Color32, Rect, Response, Sense, Stroke, StrokeKind, Ui};
use boo_plugin::style::{paint_icon, Icon, Motion, Radius, Space, Type};
use boo_plugin::{Theme, ThemePreview};

use crate::form;

/// The narrowest card; the grid fits as many columns as this allows.
pub const MIN_WIDTH: f32 = 148.0;
/// The mini terminal.
const PREVIEW_HEIGHT: f32 = 62.0;
/// The name row under it.
const NAME_HEIGHT: f32 = 26.0;
/// Between the card edge and the mini terminal.
const PAD: f32 = Space::XS;
/// The selected card's ring.
const RING: f32 = 2.0;
/// The check badge's diameter.
const BADGE: f32 = 16.0;

/// One theme in the grid.
pub struct Card<'a> {
    pub name: &'a str,
    pub custom: bool,
    pub preview: &'a ThemePreview,
}

/// How many cards fit across `width`.
pub fn columns(width: f32) -> usize {
    (((width + form::GAP) / (MIN_WIDTH + form::GAP)).floor() as usize).max(1)
}

/// A heading over a grid, like a form group's title, with an optional
/// accent `detail` after it ("Active now").
pub fn heading(ui: &mut Ui, theme: &Theme, title: &str, detail: &str) {
    ui.add_space(Space::XL);
    ui.horizontal(|ui| {
        ui.add_space(Space::XXS);
        ui.label(Type::Section.rich(title).color(theme.text_secondary));
        if !detail.is_empty() {
            ui.label(Type::Caption.rich(detail).color(theme.accent));
        }
    });
    ui.add_space(Space::XS);
}

/// The cards in rows; the card named `selected` is marked. Returns the name
/// of a clicked card.
pub fn grid(ui: &mut Ui, theme: &Theme, cards: &[Card], selected: &str) -> Option<String> {
    let width = ui.available_width();
    let cols = columns(width);
    let card_width = (width - form::GAP * (cols - 1) as f32) / cols as f32;
    let height = PAD + PREVIEW_HEIGHT + NAME_HEIGHT;
    let mut picked = None;
    for (r, row) in cards.chunks(cols).enumerate() {
        if r > 0 {
            ui.add_space(form::GAP - ui.spacing().item_spacing.y);
        }
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        for (i, card) in row.iter().enumerate() {
            let min = rect.min + vec2(i as f32 * (card_width + form::GAP), 0.0);
            let rect = Rect::from_min_size(min, vec2(card_width, height));
            if card_ui(ui, theme, rect, card, card.name == selected).clicked() {
                picked = Some(card.name.to_string());
            }
        }
    }
    picked
}

fn card_ui(ui: &mut Ui, theme: &Theme, rect: Rect, card: &Card, selected: bool) -> Response {
    let id = ui.make_persistent_id(("theme-card", card.name));
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, card.name));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let ctx = ui.ctx();
    let hover = ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(ctx, Motion::HOVER));
    let painter = ui.painter();
    let radius = Radius::corners(Radius::ISLAND);
    painter.rect_filled(rect, radius, theme.raised);
    let line = form::hairline(ui);
    let border = if selected {
        Stroke::new(RING, theme.accent)
    } else {
        Stroke::new(line + hover, theme.border.lerp_to_gamma(theme.text_tertiary, hover))
    };
    painter.rect_stroke(rect, radius, border, StrokeKind::Inside);
    if response.has_focus() {
        painter.rect_stroke(rect, radius, Stroke::new(2.0, theme.focus_ring), StrokeKind::Outside);
    }

    let preview = Rect::from_min_size(rect.min + vec2(PAD, PAD), vec2(rect.width() - 2.0 * PAD, PREVIEW_HEIGHT));
    paint_preview(ui, preview, card.preview);

    // The name, and "Custom" for a theme of the user's own.
    let name_rect =
        Rect::from_min_max(pos2(rect.left() + Space::SM, preview.bottom()), rect.max - vec2(Space::SM, 0.0));
    let mid = name_rect.center().y;
    let mut right = name_rect.right();
    if card.custom {
        let detail = painter.layout_no_wrap("Custom".into(), Type::Caption.font(), theme.text_tertiary);
        right -= detail.size().x;
        painter.galley(pos2(right, mid - detail.size().y / 2.0), detail, theme.text_tertiary);
        right -= Space::XS;
    }
    let font = if selected { Type::ControlStrong.font() } else { Type::Control.font() };
    let name = painter.layout_no_wrap(card.name.to_string(), font, theme.text);
    let clip = name_rect.with_max_x(right);
    painter.with_clip_rect(clip).galley(pos2(name_rect.left(), mid - name.size().y / 2.0), name, theme.text);

    if selected {
        let center = pos2(preview.right() - BADGE / 2.0 - Space::XS, preview.top() + BADGE / 2.0 + Space::XS);
        painter.circle_filled(center, BADGE / 2.0, theme.accent);
        paint_icon(painter, center, Icon::Check, BADGE - 5.0, contrast_on(theme.accent));
    }
    response
}

/// A mini terminal: a prompt with a cursor, a listing, and the eight normal
/// ANSI colors as swatches along the bottom.
pub fn paint_preview(ui: &Ui, rect: Rect, p: &ThemePreview) {
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, Radius::corners(Radius::CONTROL), p.background);
    painter.rect_stroke(
        rect,
        Radius::corners(Radius::CONTROL),
        Stroke::new(form::hairline(ui), p.foreground.gamma_multiply(0.12)),
        StrokeKind::Inside,
    );
    let font = Type::MonoCaption.font();
    let row = font.size + 3.0;
    let left = rect.left() + Space::SM;
    let mut y = rect.top() + Space::SM;

    let mut x = left;
    for (text, color) in [("~/boo", p.ansi[4]), (" main", p.ansi[5]), (" $ ", p.foreground), ("ls", p.foreground)] {
        x = painter.text(pos2(x, y), Align2::LEFT_TOP, text, font.clone(), color).right();
    }
    let cursor = Rect::from_min_size(pos2(x + 1.0, y), vec2(font.size * 0.6, font.size + 1.0));
    painter.rect_filled(cursor, 0.0, p.cursor);

    y += row;
    let mut x = left;
    for (text, color) in [("src ", p.ansi[4]), ("Cargo.toml ", p.foreground), ("run.sh", p.ansi[2])] {
        x = painter.text(pos2(x, y), Align2::LEFT_TOP, text, font.clone(), color).right();
    }

    let swatch = 8.0;
    let gap = 3.0;
    let y = rect.bottom() - Space::SM - swatch;
    for (i, color) in p.ansi[..8].iter().enumerate() {
        let min = pos2(left + i as f32 * (swatch + gap), y);
        painter.rect_filled(Rect::from_min_size(min, vec2(swatch, swatch)), 2.0, *color);
    }
}

/// Black or white, whichever reads on `fill`.
fn contrast_on(fill: Color32) -> Color32 {
    let luma = 0.299 * fill.r() as f32 + 0.587 * fill.g() as f32 + 0.114 * fill.b() as f32;
    if luma > 160.0 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fit_the_width() {
        assert_eq!(columns(0.0), 1);
        assert_eq!(columns(MIN_WIDTH), 1);
        assert_eq!(columns(2.0 * MIN_WIDTH + form::GAP), 2);
        assert_eq!(columns(2.0 * MIN_WIDTH + form::GAP - 1.0), 1);
    }

    #[test]
    fn badge_text_reads_on_the_accent() {
        assert_eq!(contrast_on(Color32::from_rgb(10, 132, 255)), Color32::WHITE);
        assert_eq!(contrast_on(Color32::from_rgb(250, 220, 80)), Color32::BLACK);
    }
}
