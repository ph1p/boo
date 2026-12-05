//! Widgets the sidebar panels share, so every plugin looks the same. Sizes,
//! spacing and type come from [`crate::style`].

use egui::{vec2, Color32, Response, Sense, Ui};

use crate::style::{paint_icon, Icon, IconSize, Radius, Size, Space, Type, UiExt};
use crate::theme::Theme;

mod split_stack;
pub use split_stack::{dragged, fractions_of, heights, normalized, Split, SplitStack, HANDLE_GAP};

/// The height of a sidebar row ([`Size::ROW`]).
pub const ROW_HEIGHT: f32 = Size::ROW;

/// What leads a [`row`]: an icon, a short text badge (a git status letter),
/// or nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lead<'a> {
    None,
    Icon(Icon),
    Text(&'a str),
}

impl From<Icon> for Lead<'_> {
    fn from(icon: Icon) -> Self {
        Lead::Icon(icon)
    }
}

impl From<Option<Icon>> for Lead<'_> {
    fn from(icon: Option<Icon>) -> Self {
        icon.map_or(Lead::None, Lead::Icon)
    }
}

impl<'a> From<&'a str> for Lead<'a> {
    fn from(text: &'a str) -> Self {
        if text.is_empty() {
            Lead::None
        } else {
            Lead::Text(text)
        }
    }
}

impl<'a> From<&'a String> for Lead<'a> {
    fn from(text: &'a String) -> Self {
        text.as_str().into()
    }
}

/// A section header over a group of rows: [`Type::Section`], muted.
pub fn section(ui: &mut Ui, theme: &Theme, title: &str) {
    ui.add_space(Space::SM);
    ui.label(Type::Section.rich(title).color(theme.muted));
    ui.add_space(Space::XXS);
}

/// A gray line of text for an empty list or a missing tool.
pub fn empty(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(Type::Body.rich(text).color(theme.muted));
}

/// An error line.
pub fn error(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(Type::Body.rich(text).color(theme.red));
}

/// One clickable full-width row: a lead (icon or badge), a label and a
/// right-aligned detail. Hover and `selected` paint the background.
pub fn row<'a>(
    ui: &mut Ui,
    theme: &Theme,
    lead: impl Into<Lead<'a>>,
    label: &str,
    detail: &str,
    selected: bool,
) -> Response {
    row_colored(ui, theme, lead, theme.muted, label, detail, selected)
}

/// [`row`] with a lead color (status dots, file kinds).
pub fn row_colored<'a>(
    ui: &mut Ui,
    theme: &Theme,
    lead: impl Into<Lead<'a>>,
    lead_color: Color32,
    label: &str,
    detail: &str,
    selected: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), Size::ROW), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        if selected || response.hovered() {
            painter.rect_filled(rect, Radius::CONTROL, theme.highlight);
        }
        let mut x = rect.left() + Space::SM;
        match lead.into() {
            Lead::None => {}
            Lead::Icon(icon) => {
                let center = egui::pos2(x + IconSize::STANDARD / 2.0, rect.center().y);
                paint_icon(&painter, center, icon, IconSize::STANDARD, lead_color);
                x += IconSize::STANDARD + Space::ICON_GAP;
            }
            Lead::Text(text) => {
                let galley = painter.layout_no_wrap(text.to_owned(), Type::CaptionStrong.font(), lead_color);
                let width = galley.size().x.max(IconSize::STANDARD);
                let at = egui::pos2(x + (width - galley.size().x) / 2.0, rect.center().y - galley.size().y / 2.0);
                painter.galley(at, galley, lead_color);
                x += width + Space::ICON_GAP;
            }
        }
        let detail_width = if detail.is_empty() {
            0.0
        } else {
            let galley = painter.layout_no_wrap(detail.to_string(), Type::Caption.font(), theme.muted);
            let w = galley.size().x;
            painter.galley(
                egui::pos2(rect.right() - Space::SM - w, rect.center().y - galley.size().y / 2.0),
                galley,
                theme.muted,
            );
            w + Space::LG
        };
        let clip =
            egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(rect.right() - detail_width, rect.bottom()));
        painter.with_clip_rect(clip).text(
            egui::pos2(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            Type::Body.font(),
            theme.foreground,
        );
    }
    response
}

/// A search box that fills the width; returns its response.
pub fn search(ui: &mut Ui, query: &mut String, hint: &str) -> Response {
    ui.add(
        egui::TextEdit::singleline(query)
            .hint_text(Type::Body.rich(hint))
            .font(Type::Body.font())
            .margin(Space::margin_xy(Space::SM, Space::XS))
            .desired_width(f32::INFINITY),
    )
}

/// A toolbar icon button ([`UiExt::icon_button`]).
pub fn tool_button(ui: &mut Ui, icon: Icon, tooltip: &str) -> Response {
    ui.icon_button(icon, tooltip)
}

/// `bytes` as `1.2 GB`.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_read_well() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(3 * 1024 * 1024 * 1024), "3.0 GB");
    }
}
