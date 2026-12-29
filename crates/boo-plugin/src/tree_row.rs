//! How a file tree row is painted: the chevron column, the file icon, the
//! name and an optional badge, with indent guides for the folders above.
//! Shared by the local and the remote file tree, so both look the same.

use std::f32::consts::FRAC_PI_2;

use egui::{pos2, vec2, Align2, Color32, Context, Id, LayerId, Order, Painter, Pos2, Rect, Stroke, StrokeKind, Ui};

use crate::style::{paint_icon, paint_icon_rotated, Icon, IconSize, Radius, Size, Space, Type, UserFont};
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

/// The folder a drop on line `line` of a tree with `len` lines goes in: the
/// folder there, or the one that holds the item there. Gives its line and the
/// last line inside it; `None` for the root.
pub fn drop_folder(
    len: usize,
    line: usize,
    depth: impl Fn(usize) -> usize,
    is_folder: impl Fn(usize) -> bool,
) -> Option<(usize, usize)> {
    if line >= len {
        return None;
    }
    let folder =
        if is_folder(line) { line } else { (0..line).rev().find(|&i| is_folder(i) && depth(i) < depth(line))? };
    let inside = (folder + 1..len).take_while(|&i| depth(i) > depth(folder)).count();
    Some((folder, folder + inside))
}

/// Marks `rect` as the folder a drag would drop into.
pub fn paint_drop_target(ui: &Ui, theme: &Theme, rect: Rect) {
    let painter = ui.painter();
    painter.rect_filled(rect, Radius::CONTROL, theme.focus_ring.gamma_multiply(0.12));
    painter.rect_stroke(rect, Radius::CONTROL, Stroke::new(HAIRLINE, theme.focus_ring), StrokeKind::Inside);
}

/// The dragged item's icon and name beside the pointer.
pub fn paint_drag_ghost(ctx: &Context, theme: &Theme, name: &str, icon: Icon, tint: Color32) {
    let Some(pointer) = ctx.input(|i| i.pointer.latest_pos().filter(|_| i.pointer.any_down())) else { return };
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("boo.tree.ghost")));
    let galley = painter.layout_no_wrap(name.to_string(), UserFont::sidebar(ctx), theme.text);
    let width = Space::SM + IconSize::STANDARD + Space::ICON_GAP + galley.size().x + Space::MD;
    // Beside the pointer, not under it, so what lies below stays the target.
    let rect = Rect::from_min_size(pointer + vec2(Space::LG, Space::XS), vec2(width, ROW));
    painter.rect_filled(rect, Radius::CONTROL, theme.floating);
    painter.rect_stroke(rect, Radius::CONTROL, Stroke::new(HAIRLINE, theme.border), StrokeKind::Inside);
    let icon_center = pos2(rect.left() + Space::SM + IconSize::STANDARD / 2.0, rect.center().y);
    paint_icon(&painter, icon_center, icon, IconSize::STANDARD, tint);
    let text =
        pos2(icon_center.x + IconSize::STANDARD / 2.0 + Space::ICON_GAP, rect.center().y - galley.size().y / 2.0);
    painter.galley(text, galley, theme.text);
}

/// Scrolls the tree while a drag waits at the top or bottom edge of `clip`.
pub fn autoscroll(ui: &Ui, clip: Rect, pos: Pos2) {
    let speed = if pos.y < clip.top() + ROW {
        1.0
    } else if pos.y > clip.bottom() - ROW {
        -1.0
    } else {
        return;
    };
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    ui.scroll_with_delta(vec2(0.0, speed * ROW * 12.0 * dt));
    ui.ctx().request_repaint();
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
