//! The aside: a column of islands on the window edge across from the
//! sidebar, for panels dropped on that edge ([`super::sidebar_edges`]).
//! The sidebar stays where it is. The aside shows while it holds an island
//! and closes with its last one; it saves with the sidebar's layout
//! ([`boo_core::sidebar_layout::SidebarLayout::aside`]).
//!
//! Its inner edge resizes it, as the sidebar's does; a double-click gives
//! the default width back.

use boo_plugin::style::{Motion, Size};
use eframe::egui::{self, CursorIcon, Rect, Sense};

use super::islands::{Border, Card, Fill, IslandStyle, Metrics, Radius};
use super::sidebar::{clamp_width, dragged_width, handle_rect};
use super::{ChromeAction, Cx, Part, Slot};
use crate::plugin_host::PluginHost;

/// A drag of the inner edge: the width when it began, the pointer's x at
/// the press, and the width so far.
#[derive(Clone, Copy, Debug)]
struct Drag {
    from: f32,
    press_x: f32,
    to: f32,
}

#[derive(Default)]
pub struct Aside {
    drag: Option<Drag>,
    /// The width this frame: it eases open and shut, as the sidebar does.
    shown: f32,
    /// The width is still easing: the panes hold their grids meanwhile.
    animating: bool,
}

impl Aside {
    /// The aside sits on the left window edge when the sidebar is on the
    /// right.
    fn left(cx: &Cx) -> bool {
        !cx.model.sidebar_left
    }

    /// The saved width, clamped as the sidebar's.
    fn saved(cx: &Cx) -> f32 {
        let width = cx.core.sidebar_layout(&cx.model.ws).aside_width;
        clamp_width(width.map_or(Size::SIDEBAR_DEFAULT, |w| w as f32))
    }

    /// A drag of the inner edge follows the pointer, and saves the width
    /// once let go.
    fn follow(&mut self, ctx: &egui::Context, cx: &Cx) {
        let Some(drag) = self.drag.as_mut() else { return };
        let (down, x) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos().map(|p| p.x)));
        if let Some(x) = x {
            // It grows toward the panes: away from its window edge.
            drag.to = clamp_width(dragged_width(drag.from, drag.press_x, x, Self::left(cx)));
        }
        if down {
            ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
        } else {
            let width = f64::from(drag.to);
            cx.core.edit_sidebar_layout(|layout| layout.aside_width = Some(width));
            self.drag = None;
        }
    }
}

impl Part for Aside {
    fn id(&self) -> &'static str {
        "aside"
    }

    fn slot(&self, cx: &Cx) -> Slot {
        if Self::left(cx) {
            Slot::Left
        } else {
            Slot::Right
        }
    }

    fn extent(&self, _cx: &Cx) -> f32 {
        self.shown
    }

    fn prepare(&mut self, ctx: &egui::Context, cx: &Cx) -> Vec<ChromeAction> {
        self.follow(ctx, cx);
        let target = if cx.core.sidebar_layout(&cx.model.ws).aside.is_empty() {
            0.0
        } else {
            self.drag.map_or_else(|| Self::saved(cx), |d| d.to)
        };
        // A drag moves the edge at once; a panel arriving or leaving eases
        // it. Per window: each has its own aside.
        let secs = if self.drag.is_some() { 0.0 } else { Motion::SIDEBAR };
        let id = egui::Id::unique("boo.aside.width").with(ctx.viewport_id());
        self.shown = Motion::ease(ctx, id, target, secs);
        self.animating = (self.shown - target).abs() > 0.5;
        Vec::new()
    }

    fn resizing(&self) -> bool {
        self.drag.is_some() || self.animating
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx, plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let mut actions = Vec::new();
        if rect.width() <= 0.0 {
            return actions;
        }
        let metrics = Metrics::default();
        // Its islands look like the sidebar's.
        let card = cx.model.sidebar_card.unwrap_or(Card {
            fill: Fill::Surface,
            border: Border::Chrome,
            radius: Radius::Outer,
            focus: false,
        });
        let style = IslandStyle::of(&card, cx.tokens, &metrics, false);
        if plugins.draw_aside(ui, rect, cx.core, &cx.model.ws, style) {
            actions.push(ChromeAction::Refresh);
        }
        // The inner edge faces the panes: right of a left aside.
        let handle = handle_rect(rect, Self::left(cx), metrics.gap);
        let response = ui.interact(handle, egui::Id::unique("boo.aside.resize"), Sense::click_and_drag());
        if response.double_clicked() {
            self.drag = None;
            cx.core.edit_sidebar_layout(|layout| layout.aside_width = None);
            actions.push(ChromeAction::Refresh);
        } else if response.drag_started() && self.drag.is_none() {
            let press_x = ui.input(|i| i.pointer.press_origin()).map_or(handle.center().x, |p| p.x);
            let from = rect.width();
            self.drag = Some(Drag { from, press_x, to: from });
        }
        let dragged = self.drag.is_some();
        if response.hovered() || dragged {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            boo_plugin::ui::resize_grip(ui.painter(), handle, true, dragged, cx.tokens.accent_emphasis);
        }
        actions
    }
}
