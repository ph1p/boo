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

/// Tells the panels about files dragged in from another app. Call before the
/// window is drawn. winit gives no pointer position for them, so the OS is
/// asked.
pub fn begin(ctx: &egui::Context) {
    let (hovering, paths) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), os_paths(&i.raw.dropped_files)));
    let incoming = (hovering || !paths.is_empty()).then(|| {
        // The pointer moves without events while the drag hovers.
        ctx.request_repaint();
        let pos = crate::native::pointer::in_viewport(ctx).or_else(|| ctx.input(|i| i.pointer.latest_pos()));
        dnd::Incoming { paths, pos }
    });
    dnd::set_incoming(ctx, incoming);
}

/// Highlights the target pane of a path drag and delivers the drop. Call
/// after the window is drawn; returns the pane to focus after a drop.
pub fn update(ctx: &egui::Context, model: &Model) -> Option<ChromeAction> {
    if let Some(files) = dnd::incoming(ctx) {
        return os_files(ctx, model, &files);
    }
    let paths = dnd::payload(ctx)?;
    let (pos, released) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.any_released()));
    let pos = pos?;
    if dnd::covered(ctx, pos) {
        return None;
    }
    let area = model.area_at(pos)?;
    if released {
        let action = deliver(model, area, &paths);
        dnd::cancel(ctx);
        return action;
    }
    if ring(ctx, model, area) {
        ctx.set_cursor_icon(egui::CursorIcon::Copy);
    }
    None
}

/// Files dragged in from another app; without a pointer position the focused
/// pane takes them.
fn os_files(ctx: &egui::Context, model: &Model, files: &dnd::Incoming) -> Option<ChromeAction> {
    if files.pos.is_some_and(|pos| dnd::covered(ctx, pos)) {
        return None;
    }
    let area = match files.pos {
        Some(pos) => model.area_at(pos)?,
        None => model.focused_area()?,
    };
    if !files.paths.is_empty() {
        return deliver(model, area, &files.paths);
    }
    ring(ctx, model, area);
    None
}

/// Types `paths` into the terminal of `area`; panes showing a panel take none.
fn deliver(model: &Model, area: PaneArea, paths: &[String]) -> Option<ChromeAction> {
    let (_, view) = model.pane_view(area.pane)?;
    view.paste_input(&dnd::shell_words(paths));
    Some(ChromeAction::FocusPane(area.pane))
}

/// Rings `area` when it shows a terminal; false when it would take no paths.
fn ring(ctx: &egui::Context, model: &Model, area: PaneArea) -> bool {
    if model.pane_view(area.pane).is_none() {
        return false;
    }
    let theme = Theme::of(ctx);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.path_drop")));
    painter.rect_stroke(
        area.body.shrink(Size::ACTIVE_RING / 2.0),
        Radius::corners(Radius::INNER),
        egui::Stroke::new(Size::ACTIVE_RING, theme.focus_ring),
        egui::StrokeKind::Inside,
    );
    true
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
