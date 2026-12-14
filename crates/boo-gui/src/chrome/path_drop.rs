//! Paths dragged onto a terminal pane, from a panel (the file tree) or from
//! another app (Finder): the pane under the pointer gets a ring while the
//! drag hovers it, and on release the shell-quoted paths are typed into it,
//! as a paste.

use boo_plugin::dnd;
use boo_plugin::style::{Radius, Size};
use boo_plugin::theme::Theme;
use eframe::egui;

use super::panes::PaneArea;
use super::{ChromeAction, Model};
use crate::keys::encode_paste;

/// Highlights the target pane of a path drag and delivers the drop. Call
/// after the window is drawn; returns the pane to focus after a drop.
pub fn update(ctx: &egui::Context, model: &Model) -> Option<ChromeAction> {
    let (hovering, dropped) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), os_paths(&i.raw.dropped_files)));
    if hovering || !dropped.is_empty() {
        return os_files(ctx, model, &dropped);
    }
    let paths = dnd::payload(ctx)?;
    let (pos, released) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.any_released()));
    let pos = pos?;
    if ctx.layer_id_at(pos).is_some_and(|layer| layer.order != egui::Order::Background) {
        return None;
    }
    let area = model.area_at(pos)?;
    if released {
        let action = deliver(model, area, &paths);
        dnd::cancel(ctx);
        return action;
    }
    ring(ctx, area);
    ctx.set_cursor_icon(egui::CursorIcon::Copy);
    None
}

/// Files dragged in from another app: winit gives no pointer position for
/// them, so the OS is asked; without an answer the focused pane takes them.
fn os_files(ctx: &egui::Context, model: &Model, dropped: &[String]) -> Option<ChromeAction> {
    let pos = crate::native::pointer::in_viewport(ctx).or_else(|| ctx.input(|i| i.pointer.latest_pos()));
    if pos.is_some_and(|pos| ctx.layer_id_at(pos).is_some_and(|layer| layer.order != egui::Order::Background)) {
        return None;
    }
    let area = match pos {
        Some(pos) => model.area_at(pos)?,
        None => model.focused_area()?,
    };
    if !dropped.is_empty() {
        return deliver(model, area, dropped);
    }
    ring(ctx, area);
    // The pointer moves without events while the drag hovers.
    ctx.request_repaint();
    None
}

/// Types `paths` into the terminal of `area`; panes showing a panel take none.
fn deliver(model: &Model, area: PaneArea, paths: &[String]) -> Option<ChromeAction> {
    let (_, view) = model.pane_view(area.pane)?;
    view.write_input(&encode_paste(&dnd::shell_words(paths), view.bracketed_paste()));
    Some(ChromeAction::FocusPane(area.pane))
}

fn ring(ctx: &egui::Context, area: PaneArea) {
    let theme = Theme::of(ctx);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.path_drop")));
    painter.rect_stroke(
        area.body.shrink(Size::ACTIVE_RING / 2.0),
        Radius::corners(Radius::INNER),
        egui::Stroke::new(Size::ACTIVE_RING, theme.focus_ring),
        egui::StrokeKind::Inside,
    );
}

/// The paths of files dropped from another app.
fn os_paths(files: &[egui::DroppedFileHandle]) -> Vec<String> {
    files.iter().map(|file| file.path().to_string_lossy().into_owned()).filter(|path| !path.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct File(&'static str);

    impl egui::DroppedFile for File {
        fn path(&self) -> &std::path::Path {
            std::path::Path::new(self.0)
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn dropped_files_give_their_paths() {
        let files: Vec<egui::DroppedFileHandle> =
            vec![std::sync::Arc::new(File("/tmp/a b")), std::sync::Arc::new(File(""))];
        assert_eq!(os_paths(&files), vec!["/tmp/a b".to_string()]);
        assert_eq!(dnd::shell_words(&os_paths(&files)), "'/tmp/a b' ");
    }
}
