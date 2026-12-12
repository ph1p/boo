//! Tearing a tab off into a window of its own: dropped outside every Boo
//! window, the tab (with its helpers) moves into a new window opening under
//! the pointer. While it would, the ghost grows from the tab's pill into a
//! small window. Only the last tab of the last window stays; it slides back.

use boo_core::Id;
use boo_plugin::style::Radius;
use eframe::egui;

use super::super::{drag, Cx};
use super::Dragged;

/// The new window's frame (screen points) a drop of `tab` at `pointer`
/// opens, when it tears off.
pub(super) fn frame(ctx: &egui::Context, cx: &Cx, tab: Id, pointer: egui::Pos2) -> Option<egui::Rect> {
    let frame = drag::tear_off_frame(ctx, pointer)?;
    cx.core.handler().with_state(|state| state.can_tear_off(tab)).then_some(frame)
}

/// Paints the dragged tab at `ghost`: its pill, grown into a window ghost
/// under `pointer` while a drop would tear it off (`away`).
pub(super) fn paint(
    ctx: &egui::Context,
    cx: &Cx,
    dragged: &Dragged,
    ghost: egui::Rect,
    pointer: egui::Pos2,
    away: bool,
) {
    // Per drag (and window): every drag starts as a pill.
    let target = if away { 1.0 } else { 0.0 };
    let t = super::controller().anim_id(ctx, "tear_off").map_or(target, |id| drag::animate(ctx, id, target));
    if t < 0.01 {
        super::paint_ghost(ctx, cx, dragged, ghost);
        return;
    }
    drag::paint_window_ghost(ctx, "tab", (pointer, t), ghost, Radius::CONTROL, &dragged.face.label, cx.tokens);
}
