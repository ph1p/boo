//! Paths dragged over panels: out of one, or in from another app.
//!
//! A panel (the file tree) starts a drag with [`start`]; the host reads
//! [`payload`] each frame and, when the pointer lets go over a terminal pane,
//! types the shell-quoted paths into it. The payload rides on egui's
//! [`egui::DragAndDrop`], which drops it at the end of the frame the pointer
//! is released in.
//!
//! Files dragged in from another app (Finder) reach a window without a
//! pointer position, so the host works one out and publishes it with
//! [`set_incoming`] before it draws. A panel that takes files asks [`over`]
//! with its rect; it covers both kinds of drag.

use std::any::Any;
use std::sync::Arc;

use egui::{Context, DragAndDrop, Event, Id, Key, Order, Pos2, Rect};

/// File system paths being dragged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraggedPaths(pub Vec<String>);

/// Files from another app over a window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Incoming {
    /// The dropped files; empty while the drag still hovers.
    pub paths: Vec<String>,
    /// Where the pointer is, when known.
    pub pos: Option<Pos2>,
}

/// A path drag over a panel, from [`over`].
#[derive(Clone, Debug, PartialEq)]
pub struct Over {
    pub pos: Pos2,
    /// Empty while files from another app still hover.
    pub paths: Vec<String>,
    /// Let go this frame: the panel takes the files now.
    pub released: bool,
    /// From another app, not from a panel of this one.
    pub external: bool,
}

/// Publishes the files another app drags over this window this frame. The
/// host calls it every frame, before panels draw; `None` ends the drag.
pub fn set_incoming(ctx: &Context, incoming: Option<Incoming>) {
    let id = incoming_id(ctx);
    ctx.data_mut(|data| {
        if let Some(incoming) = incoming {
            data.insert_temp(id, incoming);
        } else {
            data.remove_temp::<Incoming>(id);
        }
    });
}

/// The files another app drags over this window, if any.
pub fn incoming(ctx: &Context) -> Option<Incoming> {
    // Before `data`: the id locks the context too, and a nested read
    // deadlocks once another thread waits to write (a repaint request).
    let id = incoming_id(ctx);
    ctx.data(|data| data.get_temp(id))
}

/// Per window: each has its own drag state.
fn incoming_id(ctx: &Context) -> Id {
    Id::unique("boo.dnd.incoming").with(ctx.viewport_id())
}

/// The path drag over `rect`, if any. A dialog or menu on top blocks it.
pub fn over(ctx: &Context, rect: Rect) -> Option<Over> {
    if let Some(Incoming { paths, pos }) = incoming(ctx) {
        let pos = pos.filter(|pos| hits(ctx, rect, *pos))?;
        return Some(Over { pos, released: !paths.is_empty(), paths, external: true });
    }
    let (dragged, pos, released) = over_payload::<DraggedPaths>(ctx, rect)?;
    Some(Over { pos, paths: dragged.0.clone(), released, external: false })
}

/// The panel drag of a `T` over `rect`, if any: what is dragged, where, and
/// whether it was let go this frame. For what is not a local path.
pub fn over_payload<T: Any + Send + Sync>(ctx: &Context, rect: Rect) -> Option<(Arc<T>, Pos2, bool)> {
    let dragged = DragAndDrop::payload::<T>(ctx)?;
    let (pos, released) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.any_released()));
    let pos = pos.filter(|pos| hits(ctx, rect, *pos))?;
    Some((dragged, pos, released))
}

fn hits(ctx: &Context, rect: Rect, pos: Pos2) -> bool {
    rect.contains(pos) && !covered(ctx, pos)
}

/// Whether the user asked to paste this frame. For a panel that has the
/// keyboard focus and takes files, which are not in the event: it reads them
/// from [`crate::Host::clipboard_files`].
pub fn paste_requested(ctx: &Context) -> bool {
    let mac = cfg!(target_os = "macos");
    ctx.input(|i| i.events.iter().any(|event| is_paste(event, mac)))
}

/// macOS sends Cmd+V through the Edit menu, which arrives as a paste.
/// Elsewhere Ctrl+V is a plain key, and a paste only comes with text.
fn is_paste(event: &Event, mac: bool) -> bool {
    match event {
        Event::Paste(_) => true,
        Event::Key { key, physical_key, pressed: true, repeat: false, modifiers, .. } => {
            !mac && modifiers.command_only() && (*key == Key::V || *physical_key == Some(Key::V))
        }
        _ => false,
    }
}

/// Whether a window, dialog or menu lies over the panels at `pos`.
pub fn covered(ctx: &Context, pos: Pos2) -> bool {
    ctx.layer_id_at(pos).is_some_and(|layer| layer.order != Order::Background)
}

/// Starts dragging `paths`.
pub fn start(ctx: &Context, paths: Vec<String>) {
    if !paths.is_empty() {
        DragAndDrop::set_payload(ctx, DraggedPaths(paths));
    }
}

/// The paths being dragged, if any.
pub fn payload(ctx: &Context) -> Option<Vec<String>> {
    DragAndDrop::payload::<DraggedPaths>(ctx).map(|p| p.0.clone())
}

/// Drops the drag without delivering it.
pub fn cancel(ctx: &Context) {
    DragAndDrop::clear_payload(ctx);
}

pub use crate::host::shell_quote;

/// `paths` quoted and joined by spaces, with a trailing space so the next
/// word does not stick to the last path.
pub fn shell_words(paths: &[String]) -> String {
    let mut out = paths.iter().map(|p| shell_quote(p)).collect::<Vec<_>>().join(" ");
    if !out.is_empty() {
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_only_what_needs_it() {
        assert_eq!(shell_quote("/usr/bin/env"), "/usr/bin/env");
        assert_eq!(shell_quote("/tmp/a b"), "'/tmp/a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote("$HOME"), "'$HOME'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn joins_words_with_a_trailing_space() {
        assert_eq!(shell_words(&["a".into(), "b c".into()]), "a 'b c' ");
        assert_eq!(shell_words(&[]), "");
    }

    #[test]
    fn payload_round_trips() {
        let ctx = Context::default();
        assert_eq!(payload(&ctx), None);
        start(&ctx, vec!["/a".into()]);
        assert_eq!(payload(&ctx), Some(vec!["/a".to_string()]));
        cancel(&ctx);
        assert_eq!(payload(&ctx), None);
    }

    #[test]
    fn a_paste_is_an_event_or_ctrl_v() {
        let v = |modifiers| Event::Key { key: Key::V, physical_key: None, pressed: true, repeat: false, modifiers };
        assert!(is_paste(&Event::Paste("a.txt".into()), true));
        assert!(is_paste(&v(egui::Modifiers::COMMAND), false));
        assert!(!is_paste(&v(egui::Modifiers::NONE), false));
        assert!(!is_paste(&v(egui::Modifiers::COMMAND), true), "the Edit menu sends the paste");
    }

    #[test]
    fn over_finds_files_from_another_app() {
        let ctx = Context::default();
        let rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 100.0));
        let at = |x: f32, paths: &[&str]| {
            Some(Incoming { paths: paths.iter().map(|p| p.to_string()).collect(), pos: Some(Pos2::new(x, 5.0)) })
        };
        assert_eq!(over(&ctx, rect), None);
        set_incoming(&ctx, at(5.0, &[]));
        let hovering = Over { pos: Pos2::new(5.0, 5.0), paths: vec![], released: false, external: true };
        assert_eq!(over(&ctx, rect), Some(hovering));
        set_incoming(&ctx, at(5.0, &["/a"]));
        assert!(over(&ctx, rect).is_some_and(|o| o.released && o.paths == ["/a"]));
        set_incoming(&ctx, at(500.0, &["/a"]));
        assert_eq!(over(&ctx, rect), None);
        set_incoming(&ctx, None);
        assert_eq!(incoming(&ctx), None);
    }

    /// A nested context lock hangs as soon as another thread queues a write.
    #[test]
    fn incoming_does_not_deadlock_with_repaint_requests() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let ctx = Context::default();
        let done = Arc::new(AtomicBool::new(false));
        for _ in 0..2 {
            let (ctx, done) = (ctx.clone(), done.clone());
            std::thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    ctx.request_repaint();
                }
            });
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for _ in 0..20_000 {
                incoming(&ctx);
            }
            let _ = tx.send(());
        });
        // Under the 10 s after which egui's debug locks give up and free the rest.
        let finished = rx.recv_timeout(Duration::from_secs(5));
        done.store(true, Ordering::Relaxed);
        assert!(finished.is_ok(), "incoming deadlocked");
    }
}
