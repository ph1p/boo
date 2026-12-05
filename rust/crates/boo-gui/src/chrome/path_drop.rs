//! Paths dragged from a panel (the file tree) onto a terminal pane: the pane
//! under the pointer gets a ring while the drag hovers it, and on release
//! the shell-quoted paths are typed into it, as a paste.

use boo_plugin::dnd;
use boo_plugin::style::{Radius, Size};
use boo_plugin::theme::Theme;
use eframe::egui;

use super::{ChromeAction, Model};
use crate::keys::encode_paste;

/// Highlights the target pane of a path drag and delivers the drop. Call
/// after the window is drawn; returns the pane to focus after a drop.
pub fn update(ctx: &egui::Context, model: &Model) -> Option<ChromeAction> {
    let paths = dnd::payload(ctx)?;
    let (pos, released) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.any_released()));
    let pos = pos?;
    if ctx.layer_id_at(pos).is_some_and(|layer| layer.order != egui::Order::Background) {
        return None;
    }
    let area = model.area_at(pos)?;
    let (_, view) = model.pane_view(area.pane)?;
    if released {
        view.write_input(&encode_paste(&dnd::shell_words(&paths), view.bracketed_paste()));
        dnd::cancel(ctx);
        return Some(ChromeAction::FocusPane(area.pane));
    }
    let theme = Theme::of(ctx);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.path_drop")));
    painter.rect_stroke(
        area.body.shrink(Size::ACTIVE_RING / 2.0),
        Radius::corners(Radius::INNER),
        egui::Stroke::new(Size::ACTIVE_RING, theme.focus_ring),
        egui::StrokeKind::Inside,
    );
    ctx.set_cursor_icon(egui::CursorIcon::Copy);
    None
}
