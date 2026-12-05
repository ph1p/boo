//! How panes share the window: where each pane goes, the borders between them
//! and how dragging a border resizes them. [`SplitLayout`] is the standard
//! split tree; another [`PaneLayout`] (tabs as columns, a floating quick
//! terminal) drops in through [`super::Chrome::layout`].

use boo_core::{Id, SplitDirection, SplitTree};
use boo_plugin::style::Space;
use eframe::egui::{self, CursorIcon, Painter, Pos2};

use super::dock::Hole;
use super::Tokens;
use crate::layout::{dividers, pane_rects, with_ratio, Divider};

/// Where a pane was drawn last frame, for mouse hit tests and overlays.
#[derive(Clone, Copy, Debug)]
pub struct PaneArea {
    pub pane: Id,
    /// The tab bar (empty when the pane has none).
    pub bar: egui::Rect,
    /// Below the tab bar: clicks here focus the pane.
    pub body: egui::Rect,
    /// The terminal grid inside the padding.
    pub inner: egui::Rect,
}

/// Places panes and their borders.
pub trait PaneLayout {
    /// Each pane's rect in `outer`, and the borders a drag can move.
    fn layout(&self, tree: &SplitTree, outer: boo_core::Rect) -> (Vec<(Id, boo_core::Rect)>, Vec<Divider>);
    /// The border under `pos`, if any.
    fn divider_at<'a>(&self, dividers: &'a [Divider], pos: Pos2) -> Option<&'a Divider>;
    /// The tree after `divider` is dragged to `pos`.
    fn resize(&self, tree: &SplitTree, divider: &Divider, pos: Pos2) -> SplitTree;
    /// Space between a pane's edge and its terminal grid.
    fn padding(&self) -> f32;
    /// Marks the focused pane's body; `panes` is how many show. The island
    /// card's `focus_border` already marks it, so the default draws nothing.
    fn paint_focus(&self, _painter: &Painter, _body: egui::Rect, _panes: usize, _tokens: &Tokens) {}
    /// Leaves `hole` free for a sidebar docked between pane columns (see
    /// [`super::dock`]); a layout without columns ignores it.
    fn set_hole(&mut self, _hole: Option<Hole>) {}
}

/// The split tree as Boo draws it: each pane its own island, the backdrop
/// showing in the gap between them; the gap is the divider to drag.
#[derive(Clone, Copy, Debug)]
pub struct SplitLayout {
    pub gap: f64,
    /// Width of the strip around a split border that grabs it.
    pub grab: f64,
    /// Smallest pane a divider drag leaves, in points.
    pub min_pane: f64,
    pub padding: f32,
    /// Room for a sidebar docked between columns.
    pub hole: Option<Hole>,
}

impl Default for SplitLayout {
    fn default() -> Self {
        let gap = boo_app::themes::chrome::metrics::GAP as f64;
        SplitLayout { gap, grab: gap + 4.0, min_pane: 80.0, padding: Space::XS, hole: None }
    }
}

impl PaneLayout for SplitLayout {
    fn layout(&self, tree: &SplitTree, outer: boo_core::Rect) -> (Vec<(Id, boo_core::Rect)>, Vec<Divider>) {
        let Some(hole) = self.hole else { return (pane_rects(tree, outer, self.gap), dividers(tree, outer)) };
        // Laid out without the hole, then moved apart around it.
        let narrow = boo_core::Rect::new(outer.x, outer.y, outer.width - hole.shift, outer.height);
        let rects = pane_rects(tree, narrow, self.gap).into_iter().map(|(id, r)| (id, hole.rect(r))).collect();
        let dividers = dividers(tree, narrow).iter().map(|d| hole.divider(d)).collect();
        (rects, dividers)
    }

    fn divider_at<'a>(&self, dividers: &'a [Divider], pos: Pos2) -> Option<&'a Divider> {
        let (x, y) = (pos.x as f64, pos.y as f64);
        dividers.iter().rev().find(|d| {
            let r = d.hit_rect(self.grab);
            x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
        })
    }

    fn resize(&self, tree: &SplitTree, divider: &Divider, pos: Pos2) -> SplitTree {
        let ratio = match self.hole {
            Some(hole) => hole.undo_divider(divider).ratio_at(hole.unshift(pos.x as f64), pos.y as f64, self.min_pane),
            None => divider.ratio_at(pos.x as f64, pos.y as f64, self.min_pane),
        };
        with_ratio(tree, &divider.path, ratio)
    }

    fn padding(&self) -> f32 {
        self.padding
    }

    fn set_hole(&mut self, hole: Option<Hole>) {
        self.hole = hole;
    }
}

/// Converts a layout rect to egui's.
pub fn to_egui(rect: boo_core::Rect) -> egui::Rect {
    egui::Rect::from_min_size(
        egui::pos2(rect.x as f32, rect.y as f32),
        egui::vec2(rect.width as f32, rect.height as f32),
    )
}

/// Converts an egui rect to the layout's.
pub fn to_core(rect: egui::Rect) -> boo_core::Rect {
    boo_core::Rect::new(rect.left() as f64, rect.top() as f64, rect.width() as f64, rect.height() as f64)
}

/// Resize arrows for a split border running in `direction`.
pub fn divider_cursor(ctx: &egui::Context, direction: Option<SplitDirection>) {
    match direction {
        Some(SplitDirection::Horizontal) => ctx.set_cursor_icon(CursorIcon::ResizeHorizontal),
        Some(SplitDirection::Vertical) => ctx.set_cursor_icon(CursorIcon::ResizeVertical),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects_round_trip() {
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(300.0, 200.0));
        assert_eq!(to_egui(to_core(rect)), rect);
    }
}
