//! How a file tree row is painted: the chevron column, the file icon, the
//! name and an optional badge, with indent guides for the folders above.
//! Shared by the local and the remote file tree, so both look the same.

use std::f32::consts::FRAC_PI_2;

use egui::{pos2, Align2, Color32, Painter, Rect, Stroke};

use crate::style::{paint_icon, paint_icon_rotated, Icon, IconSize, Size, Space, Type, UserFont};
use crate::Theme;

/// One level of nesting.
pub const INDENT: f32 = Space::XL;
/// From the panel's left edge to the first chevron.
pub const LEFT: f32 = Space::XS;
pub const ROW: f32 = Size::TREE_ROW;
/// The chevron column.
pub const CHEVRON: f32 = IconSize::INLINE;
/// From the chevron column to the file icon.
pub const CHEVRON_GAP: f32 = Space::XXS;
/// A hairline: indent guides, sticky headers' bottom edge, the focus ring.
pub const HAIRLINE: f32 = 1.0;

/// The left edge of a row's chevron column at `depth`.
pub fn indent_x(rect: Rect, depth: usize) -> f32 {
    rect.left() + LEFT + depth as f32 * INDENT
}

/// Where a row's icon (or, without icons, its name) starts.
pub fn content_x(rect: Rect, depth: usize) -> f32 {
    indent_x(rect, depth) + CHEVRON + CHEVRON_GAP
}

/// What one painted tree row shows.
pub struct RowLook<'a> {
    pub depth: usize,
    /// For a folder: how open its chevron is, 0 (closed) to 1 (open).
    pub chevron: Option<f32>,
    pub icon: Option<(Icon, Color32)>,
    pub name: &'a str,
    pub color: Color32,
    pub badge: Option<(&'a str, Color32)>,
}

/// The faint vertical lines that show which folder a row belongs to.
pub fn paint_guides(painter: &Painter, theme: &Theme, rect: Rect, depth: usize) {
    for level in 0..depth {
        let x = indent_x(rect, level) + CHEVRON / 2.0;
        painter.vline(x, rect.y_range(), Stroke::new(HAIRLINE, theme.separator));
    }
}

pub fn paint_row(painter: &Painter, theme: &Theme, rect: Rect, look: &RowLook) {
    let y = rect.center().y;
    if let Some(open) = look.chevron {
        let center = pos2(indent_x(rect, look.depth) + CHEVRON / 2.0, y);
        let angle = open * FRAC_PI_2;
        paint_icon_rotated(painter, center, Icon::ChevronRight, IconSize::INLINE, angle, theme.text_tertiary);
    }
    let mut x = content_x(rect, look.depth);
    if let Some((icon, color)) = look.icon {
        paint_icon(painter, pos2(x + IconSize::STANDARD / 2.0, y), icon, IconSize::STANDARD, color);
        x += IconSize::STANDARD + Space::ICON_GAP;
    }
    let mut right = rect.right() - Space::SM;
    if let Some((badge, color)) = look.badge {
        let galley = painter.layout_no_wrap(badge.to_string(), Type::CaptionStrong.font(), color);
        right -= galley.size().x;
        painter.galley(pos2(right, y - galley.size().y / 2.0), galley, color);
        right -= Space::SM;
    }
    let clip =
        Rect::from_min_max(pos2(x, rect.top()), pos2(right.max(x), rect.bottom())).intersect(painter.clip_rect());
    let font = UserFont::sidebar(painter.ctx());
    painter.with_clip_rect(clip).text(pos2(x, y), Align2::LEFT_CENTER, look.name, font, look.color);
}

/// A placeholder line inside an open folder.
pub fn paint_note(painter: &Painter, rect: Rect, depth: usize, text: &str, color: Color32) {
    let pos = pos2(content_x(rect, depth), rect.center().y);
    painter.text(pos, Align2::LEFT_CENTER, text, UserFont::sidebar(painter.ctx()), color);
}
