//! Where the sidebar docks: at the left or right window edge, or between two
//! pane columns. Dragging its grip ([`super::sidebar`]) picks one of the
//! [`targets`]; the choice is saved as `sidebarPosition` plus
//! `sidebarDockColumn` (0 = at the edge, k = after the k-th column gap).
//!
//! Docked between columns, the panes leave a [`Hole`] for it: the pane layout
//! lays the panes out as if the sidebar were not there, then moves every
//! pane right of the hole over by the sidebar's width.

use boo_core::settings::SidebarPosition;
use boo_core::{Rect, SplitDirection, SplitTree};
use boo_plugin::style::Size;
use eframe::egui;

use crate::layout::{pane_rects, Divider};

/// One place the sidebar can dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dock {
    Left,
    Right,
    /// After the k-th full-height gap between pane columns (from 1).
    Between(usize),
}

impl Dock {
    /// The settings that keep this dock: the side and the column.
    pub fn settings(self, side: SidebarPosition) -> (SidebarPosition, i64) {
        match self {
            Dock::Left => (SidebarPosition::Left, 0),
            Dock::Right => (SidebarPosition::Right, 0),
            Dock::Between(k) => (side, k as i64),
        }
    }
}

/// A dock and where its drop line goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub dock: Dock,
    pub x: f32,
}

/// The x of every gap between pane columns that runs the full height:
/// the middle between one column's right edge and the next one's left.
pub fn column_gaps(spans: &[(f64, f64)]) -> Vec<f64> {
    const EPS: f64 = 0.5;
    let mut spans = spans.to_vec();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut gaps = Vec::new();
    let mut right = f64::NEG_INFINITY;
    for (left, max) in spans {
        if right.is_finite() && left > right + EPS {
            gaps.push((right + left) / 2.0);
        }
        right = right.max(max);
    }
    gaps
}

/// The docks `panes` (each pane's rect on screen) offer, left to right.
pub fn targets(panes: &[egui::Rect]) -> Vec<Target> {
    let Some(first) = panes.first() else { return Vec::new() };
    let all = panes.iter().fold(*first, |all, r| all.union(*r));
    let spans: Vec<(f64, f64)> = panes.iter().map(|r| (r.left() as f64, r.right() as f64)).collect();
    let mut out = vec![Target { dock: Dock::Left, x: all.left() }];
    out.extend(
        column_gaps(&spans).into_iter().enumerate().map(|(k, x)| Target { dock: Dock::Between(k + 1), x: x as f32 }),
    );
    out.push(Target { dock: Dock::Right, x: all.right() });
    out
}

/// Whether a sidebar drawn in `sidebar` sits between `panes` (panes on
/// both sides): its resize handle is then on its right edge.
pub fn between(sidebar: egui::Rect, panes: &[egui::Rect]) -> bool {
    panes.iter().any(|p| p.right() <= sidebar.left()) && panes.iter().any(|p| p.left() >= sidebar.right())
}

/// The target nearest to `x`.
pub fn nearest(targets: &[Target], x: f32) -> Option<Target> {
    targets.iter().copied().min_by(|a, b| (a.x - x).abs().total_cmp(&(b.x - x).abs()))
}

/// The gap a docked sidebar takes in the panes: panes right of `x` move
/// over by `shift`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hole {
    pub x: f64,
    pub shift: f64,
}

impl Hole {
    const EPS: f64 = 0.5;

    /// Where `x` goes: points right of the hole move over. A left edge on
    /// the hole is the next column's, so it moves too.
    fn left_edge(&self, x: f64) -> f64 {
        if x >= self.x {
            x + self.shift
        } else {
            x
        }
    }

    /// A right edge (or a divider) on the hole stays left of it. The hole
    /// comes from pane edges, the divider from the split ratio: their float
    /// math can differ by a hair, so "on" has a tolerance.
    fn right_edge(&self, x: f64) -> f64 {
        if x > self.x + Self::EPS {
            x + self.shift
        } else {
            x
        }
    }

    /// The inverse of the move: a point inside the hole is on its edge.
    pub fn unshift(&self, x: f64) -> f64 {
        if x >= self.x + self.shift {
            x - self.shift
        } else {
            x.min(self.x)
        }
    }

    pub fn rect(&self, r: Rect) -> Rect {
        let left = self.left_edge(r.x);
        Rect::new(left, r.y, self.right_edge(r.max_x()) - left, r.height)
    }

    /// The divider where it shows: its border and the span it measures.
    pub fn divider(&self, d: &Divider) -> Divider {
        let mut out = d.clone();
        out.span = self.rect(d.span);
        if d.direction == SplitDirection::Horizontal {
            out.position = self.right_edge(d.position);
        }
        out
    }

    /// Whether `d` is the border the hole sits on: the one between the
    /// column left of the sidebar and the column right of it.
    pub fn on_edge(&self, d: &Divider) -> bool {
        d.direction == SplitDirection::Horizontal && (d.position - self.x).abs() <= Self::EPS
    }

    /// The pointer `x` as the split tree sees a drag of `d`. The border on
    /// the hole is the sidebar's left edge: it moves with the pointer and
    /// the sidebar rides along, so the pointer is already in tree
    /// coordinates. Any other border undoes the hole.
    pub fn drag_x(&self, d: &Divider, x: f64) -> f64 {
        if self.on_edge(d) {
            x
        } else {
            self.unshift(x)
        }
    }

    /// The divider as the split tree sees it, without the hole.
    pub fn undo_divider(&self, d: &Divider) -> Divider {
        let mut out = d.clone();
        let left = self.unshift(d.span.x);
        out.span = Rect::new(left, d.span.y, self.unshift(d.span.max_x()) - left, d.span.height);
        if d.direction == SplitDirection::Horizontal {
            out.position = self.unshift(d.position);
        }
        out
    }
}

/// How a sidebar docked between columns resizes. The panes share what the
/// sidebar leaves (split ratios stay), so growing it by `d` moves its right
/// edge by only `(1 - share) * d`: `share` is the part of the room left of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeDrag {
    /// Fraction of the panes' room (without the sidebar) left of the sidebar.
    pub share: f32,
    /// Widest the sidebar may get before a pane drops under the minimum.
    pub cap: f32,
}

impl EdgeDrag {
    /// For a sidebar in `sidebar` between pane `frames` (tiled panes only),
    /// `gap` from each side, with no pane under `min_pane` wide.
    pub fn new(sidebar: egui::Rect, frames: &[egui::Rect], gap: f32, min_pane: f32) -> Option<EdgeDrag> {
        let first = frames.first()?;
        let all = frames.iter().fold(*first, |all, r| all.union(*r));
        let narrow = all.width() - sidebar.width() - gap;
        if narrow <= 0.0 {
            return None;
        }
        let share = ((sidebar.left() - gap / 2.0 - all.left()) / narrow).clamp(0.0, 0.95);
        // Every pane scales with `narrow`: the narrowest one sets the floor.
        let narrowest = frames.iter().map(|r| r.width()).fold(f32::INFINITY, f32::min);
        let floor = if narrowest > 0.0 { (min_pane * narrow / narrowest).min(narrow) } else { narrow };
        let cap = (all.width() - gap - floor).max(sidebar.width());
        Some(EdgeDrag { share, cap })
    }

    /// The width that puts the right edge where the pointer is: `from`
    /// plus the pointer's move `delta`, scaled up since the edge moves
    /// slower than the width. Never wider than the cap.
    pub fn width(&self, from: f32, delta: f32) -> f32 {
        (from + delta / (1.0 - self.share)).min(self.cap)
    }
}

/// Where the hole for a sidebar `width` wide goes after column gap
/// `column` when the panes take `outer` (which includes the sidebar's room),
/// and the sidebar's left edge in it. `None` when there is no such gap.
pub fn hole_in(tree: &SplitTree, outer: Rect, gap: f64, column: usize, width: f64) -> Option<(Hole, f64)> {
    let shift = width + gap;
    let column = column.checked_sub(1)?;
    let narrow = Rect::new(outer.x, outer.y, outer.width - shift, outer.height);
    let spans: Vec<(f64, f64)> = pane_rects(tree, narrow, gap).into_iter().map(|(_, r)| (r.x, r.max_x())).collect();
    let x = *column_gaps(&spans).get(column)?;
    Some((Hole { x, shift }, x + gap / 2.0))
}

/// Where the sidebar, `width` wide, would land on `target`: inside the
/// window edge, or centred on a column gap. `span` is its vertical extent.
pub fn ghost_rect(target: Target, width: f32, span: egui::Rangef) -> egui::Rect {
    let left = match target.dock {
        Dock::Left => target.x,
        Dock::Right => target.x - width,
        Dock::Between(_) => target.x - width / 2.0,
    };
    egui::Rect::from_x_y_ranges(egui::Rangef::new(left, left + width), span)
}

/// The sidebar ghost while it drags: `width` wide from `left`, kept inside
/// the panes' horizontal extent, and always `span` tall. It never moves
/// vertically.
pub fn slide_rect(left: f32, width: f32, span: egui::Rangef, frames: &[egui::Rect]) -> egui::Rect {
    let across = frames.iter().fold(egui::Rangef::NOTHING, |r, f| r.union(f.x_range()));
    let left = if across.span() > width { left.clamp(across.min, across.max - width) } else { left };
    egui::Rect::from_x_y_ranges(egui::Rangef::new(left, left + width), span)
}

/// Paints the drop lines of `targets` while the sidebar drags, the one it
/// would land on (`hot`) strong. `span` is the panes' vertical extent.
pub fn paint_targets(
    painter: &egui::Painter,
    targets: &[Target],
    hot: Option<Dock>,
    span: egui::Rangef,
    accent: egui::Color32,
) {
    for target in targets {
        let strong = Some(target.dock) == hot;
        let width = if strong { Size::DROP_LINE * 2.0 } else { Size::DROP_LINE };
        let color = if strong { accent } else { accent.gamma_multiply(0.35) };
        let line = egui::Rect::from_x_y_ranges(egui::Rangef::new(target.x - width / 2.0, target.x + width / 2.0), span);
        painter.rect_filled(line, width / 2.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_core::Id;
    use eframe::egui::{pos2, Rect as ERect};

    #[test]
    fn only_full_height_gaps_count() {
        // Two columns; the right one split in two rows.
        let spans = [(0.0, 100.0), (110.0, 200.0), (110.0, 200.0)];
        assert_eq!(column_gaps(&spans), vec![105.0]);
        // Left column split in two columns in its top row only: the bottom
        // pane spans it, so no gap there.
        let spans = [(0.0, 40.0), (50.0, 100.0), (0.0, 100.0), (110.0, 200.0)];
        assert_eq!(column_gaps(&spans), vec![105.0]);
        assert!(column_gaps(&[(0.0, 100.0)]).is_empty());
    }

    #[test]
    fn targets_run_edge_gaps_edge_and_the_nearest_wins() {
        let panes = [
            ERect::from_min_max(pos2(10.0, 0.0), pos2(100.0, 50.0)),
            ERect::from_min_max(pos2(110.0, 0.0), pos2(200.0, 50.0)),
        ];
        let all = targets(&panes);
        let docks: Vec<Dock> = all.iter().map(|t| t.dock).collect();
        assert_eq!(docks, vec![Dock::Left, Dock::Between(1), Dock::Right]);
        assert_eq!(nearest(&all, 0.0).unwrap().dock, Dock::Left);
        assert_eq!(nearest(&all, 120.0).unwrap().dock, Dock::Between(1));
        assert_eq!(nearest(&all, 190.0).unwrap().dock, Dock::Right);
        assert!(targets(&[]).is_empty());
        let span = egui::Rangef::new(0.0, 50.0);
        assert_eq!(ghost_rect(all[2], 40.0, span).right(), 200.0);
        assert_eq!(ghost_rect(all[0], 40.0, span).left(), 10.0);
        assert_eq!(ghost_rect(all[1], 40.0, span).center().x, 105.0);
        // The dragged ghost keeps `span` and stays inside the panes.
        let frames = [ERect::from_min_max(pos2(10.0, 5.0), pos2(200.0, 40.0))];
        let slid = slide_rect(-80.0, 40.0, span, &frames);
        assert_eq!((slid.left(), slid.y_range()), (10.0, span));
        assert_eq!(slide_rect(500.0, 40.0, span, &frames).right(), 200.0);
        assert_eq!(slide_rect(70.0, 40.0, span, &frames).left(), 70.0);
        let side = ERect::from_min_max(pos2(101.0, 0.0), pos2(109.0, 50.0));
        assert!(between(side, &panes));
        assert!(!between(ERect::from_min_max(pos2(201.0, 0.0), pos2(260.0, 50.0)), &panes));
    }

    #[test]
    fn a_dock_keeps_its_side_and_column() {
        assert_eq!(Dock::Left.settings(SidebarPosition::Right), (SidebarPosition::Left, 0));
        assert_eq!(Dock::Between(2).settings(SidebarPosition::Right), (SidebarPosition::Right, 2));
    }

    #[test]
    fn the_hole_moves_the_right_column_and_undoes_cleanly() {
        let (a, b) = (Id::new(), Id::new());
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), SplitTree::Leaf(b), 0.5);
        let outer = Rect::new(0.0, 0.0, 410.0, 100.0);
        // The sidebar takes 100 + a gap of 10: the panes split 300.
        let (hole, left) = hole_in(&tree, outer, 10.0, 1, 100.0).unwrap();
        assert_eq!(hole, Hole { x: 150.0, shift: 110.0 });
        assert_eq!(left, 155.0);
        let right = hole.rect(Rect::new(155.0, 0.0, 145.0, 100.0));
        assert_eq!(right, Rect::new(265.0, 0.0, 145.0, 100.0));
        // The sidebar sits a gap from both columns.
        assert_eq!(right.x - (left + 100.0), 10.0);
        assert_eq!(hole.rect(Rect::new(0.0, 0.0, 145.0, 100.0)), Rect::new(0.0, 0.0, 145.0, 100.0));
        // A border right of the hole moves; its span stretches over the hole.
        let d = Divider {
            path: vec![],
            direction: SplitDirection::Horizontal,
            span: Rect::new(0.0, 0.0, 300.0, 100.0),
            position: 150.0,
        };
        assert_eq!(hole.divider(&d).position, 150.0);
        assert_eq!(hole.divider(&d).span.width, 410.0);
        assert_eq!(hole.undo_divider(&hole.divider(&d)), d);
        // A divider a hair right of the hole still sits on its left side.
        let near = Divider { position: 150.0 + 1e-9, ..d.clone() };
        assert!((hole.divider(&near).position - 150.0).abs() < 1e-6);
        assert_eq!(hole.unshift(200.0), 150.0);
        assert_eq!(hole.unshift(300.0), 190.0);
        assert!(hole_in(&tree, outer, 10.0, 2, 100.0).is_none());
        assert!(hole_in(&tree, outer, 10.0, 0, 100.0).is_none());
    }

    /// The layout of `tree` in 410 points with a 100 wide sidebar after column 1.
    fn docked(tree: &SplitTree) -> (crate::chrome::panes::SplitLayout, Vec<Divider>, Hole) {
        use crate::chrome::panes::{PaneLayout, SplitLayout};
        let outer = Rect::new(0.0, 0.0, 410.0, 400.0);
        let (hole, _) = hole_in(tree, outer, 10.0, 1, 100.0).unwrap();
        let layout = SplitLayout { hole: Some(hole), gap: 10.0, grab: 14.0, ..SplitLayout::default() };
        let (_, dividers) = layout.layout(tree, outer);
        (layout, dividers, hole)
    }

    #[test]
    fn dragging_the_left_edge_tracks_the_pointer_one_to_one() {
        use crate::chrome::panes::PaneLayout;
        let (a, b) = (Id::new(), Id::new());
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), SplitTree::Leaf(b), 0.5);
        let (layout, dividers, hole) = docked(&tree);
        let edge = layout.divider_at(&dividers, egui::pos2(150.0, 50.0)).unwrap().clone();
        assert!(hole.on_edge(&edge));
        let outer = Rect::new(0.0, 0.0, 410.0, 100.0);
        // Left of the old edge, inside the old sidebar, and almost at the right clamp.
        for pointer in [100.0_f32, 200.0, 215.0] {
            let moved = layout.resize(&tree, &edge, egui::pos2(pointer, 50.0));
            let (hole, left) = hole_in(&moved, outer, 10.0, 1, 100.0).unwrap();
            assert!((hole.x - pointer as f64).abs() < 1e-9, "{pointer}: {hole:?}");
            // The sidebar keeps its width and rides along.
            assert!((left - (pointer as f64 + 5.0)).abs() < 1e-9);
            assert_eq!(hole.shift, 110.0);
        }
    }

    #[test]
    fn the_left_edge_stops_before_a_column_collapses() {
        use crate::chrome::panes::PaneLayout;
        let (a, b) = (Id::new(), Id::new());
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), SplitTree::Leaf(b), 0.5);
        let (layout, dividers, _) = docked(&tree);
        let edge = layout.divider_at(&dividers, egui::pos2(150.0, 50.0)).unwrap().clone();
        let outer = Rect::new(0.0, 0.0, 410.0, 100.0);
        for (pointer, want) in [(-50.0_f32, 80.0), (5000.0, 220.0)] {
            let moved = layout.resize(&tree, &edge, egui::pos2(pointer, 50.0));
            let (hole, _) = hole_in(&moved, outer, 10.0, 1, 100.0).unwrap();
            assert!((hole.x - want).abs() < 1e-9, "{pointer}: {hole:?}");
        }
    }

    #[test]
    fn stacked_left_panes_keep_their_divider_in_the_column() {
        use crate::chrome::panes::PaneLayout;
        let (a, c, b) = (Id::new(), Id::new(), Id::new());
        let left = SplitTree::split(SplitDirection::Vertical, SplitTree::Leaf(a), SplitTree::Leaf(c), 0.5);
        let tree = SplitTree::split(SplitDirection::Horizontal, left, SplitTree::Leaf(b), 0.5);
        let (layout, dividers, hole) = docked(&tree);
        let stacked = dividers.iter().find(|d| d.direction == SplitDirection::Vertical).unwrap();
        assert!(stacked.span.x >= 0.0 && stacked.span.max_x() <= hole.x + 1e-9, "{:?}", stacked.span);
        // Over the sidebar and the right pane, no divider; the top border
        // of the stacked panes is only grabbed inside the left column.
        assert!(layout.divider_at(&dividers, egui::pos2(210.0, 50.0)).is_none());
        assert!(layout.divider_at(&dividers, egui::pos2(350.0, 50.0)).is_none());
        let grabbed = layout.divider_at(&dividers, egui::pos2(50.0, 200.0)).unwrap();
        assert_eq!(grabbed.direction, SplitDirection::Vertical);
        // Dragging it moves y only: the ratio is the pointer's share of the column's height.
        let moved = layout.resize(&tree, grabbed, egui::pos2(900.0, 100.0));
        let SplitTree::Split { first, ratio, .. } = &moved else { panic!() };
        assert_eq!(*ratio, 0.5);
        assert!(matches!(**first, SplitTree::Split { ratio, .. } if (ratio - 0.25).abs() < 1e-9));
    }

    #[test]
    fn a_border_in_the_right_column_undoes_the_hole() {
        use crate::chrome::panes::PaneLayout;
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let right = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(b), SplitTree::Leaf(c), 0.5);
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), right, 0.5);
        let (layout, dividers, hole) = docked(&tree);
        let layout = crate::chrome::panes::SplitLayout { min_pane: 0.0, ..layout };
        let inner = dividers.iter().find(|d| d.path == vec![true]).unwrap().clone();
        assert!(!hole.on_edge(&inner));
        // Right column spans 260..410 as the tree sees it shifted; its border: 225 + 110.
        assert!((inner.position - 335.0).abs() < 1e-9, "{inner:?}");
        let moved = layout.resize(&tree, &inner, egui::pos2(300.0, 50.0));
        let SplitTree::Split { second, .. } = &moved else { panic!() };
        // 300 on screen is 190 in the tree: (190 - 150) / 150.
        assert!(matches!(**second, SplitTree::Split { ratio, .. } if (ratio - 40.0 / 150.0).abs() < 1e-9));
    }

    #[test]
    fn the_right_edge_follows_the_pointer_and_stays_inside_the_minimums() {
        // Left column 0..145, sidebar 155..255, right pane 265..410.
        let panes = [
            ERect::from_min_max(pos2(0.0, 0.0), pos2(145.0, 100.0)),
            ERect::from_min_max(pos2(265.0, 0.0), pos2(410.0, 100.0)),
        ];
        let side = ERect::from_min_max(pos2(155.0, 0.0), pos2(255.0, 100.0));
        let drag = EdgeDrag::new(side, &panes, 10.0, 80.0).unwrap();
        assert_eq!(drag.share, 0.5);
        // The right edge moves half as far as the width: the width doubles the move.
        assert_eq!(drag.width(100.0, 10.0), 120.0);
        assert_eq!(drag.width(100.0, -10.0), 80.0);
        // Each 145 wide pane keeps 80 when the room (300 now) shrinks to 165.5.
        assert!((drag.cap - 234.4828).abs() < 1e-3, "{}", drag.cap);
        assert_eq!(drag.width(100.0, 5000.0), drag.cap);
        // Already too narrow: no jump down.
        let tight = [
            ERect::from_min_max(pos2(0.0, 0.0), pos2(40.0, 100.0)),
            ERect::from_min_max(pos2(150.0, 0.0), pos2(410.0, 100.0)),
        ];
        let side = ERect::from_min_max(pos2(50.0, 0.0), pos2(140.0, 100.0));
        let drag = EdgeDrag::new(side, &tight, 10.0, 80.0).unwrap();
        assert!(drag.cap >= 90.0);
        assert!(EdgeDrag::new(side, &[], 10.0, 80.0).is_none());
    }
}

/// Pictures of a sidebar docked between two pane columns, at rest and while
/// its grip drags (drop lines and the landing ghost). Run with `--ignored`.
#[cfg(test)]
mod snapshots {
    use boo_core::Id;
    use boo_plugin::style::{Radius, Space, Type};
    use eframe::egui::{pos2, vec2, Rect as ERect, Stroke, StrokeKind};

    use super::super::drag::paint_ghost;
    use super::super::panes::{to_core, to_egui, PaneLayout, SplitLayout};
    use super::super::snapshot::{self, Shot};
    use super::super::Tokens;
    use super::*;

    fn island(painter: &egui::Painter, rect: ERect, fill: egui::Color32, tokens: &Tokens, label: &str) {
        painter.rect_filled(rect, Radius::ISLAND, fill);
        painter.rect_stroke(rect, Radius::ISLAND, Stroke::new(1.0, tokens.border), StrokeKind::Inside);
        let font = Type::Body.font();
        painter.text(rect.min + vec2(Space::LG, Space::LG), egui::Align2::LEFT_TOP, label, font, tokens.text_muted);
    }

    #[test]
    #[ignore]
    fn snapshot_docked_sidebar() {
        let size = vec2(900.0, 420.0);
        let gap = f64::from(super::super::islands::Metrics::default().gap);
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let right = SplitTree::split(SplitDirection::Vertical, SplitTree::Leaf(b), SplitTree::Leaf(c), 0.5);
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), right, 0.5);
        for (case, dragging) in [("docked", false), ("dragging", true)] {
            for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
                let name = format!("sidebar-{case}-{suffix}");
                let shot = Shot { name: &name, theme, size, pointer: None };
                let path = shot.render(&snapshot::model(), |ui, cx| {
                    let painter = ui.painter().clone();
                    let outer = ERect::from_min_max(pos2(8.0, 8.0), pos2(size.x - 8.0, size.y - 8.0));
                    let width = 220.0;
                    let (hole, left) = hole_in(&tree, to_core(outer), gap, 1, width).unwrap();
                    let layout = SplitLayout { hole: Some(hole), ..SplitLayout::default() };
                    let (rects, _) = layout.layout(&tree, to_core(outer));
                    let frames: Vec<ERect> = rects.iter().map(|(_, r)| to_egui(*r)).collect();
                    for (i, frame) in frames.iter().enumerate() {
                        island(&painter, *frame, cx.tokens.pane, cx.tokens, ["zsh", "cargo test", "git log"][i]);
                    }
                    let side = ERect::from_min_size(pos2(left as f32, outer.top()), vec2(width as f32, outer.height()));
                    island(&painter, side, cx.tokens.surface, cx.tokens, "Agents");
                    let grip = ERect::from_center_size(
                        pos2(side.center().x, side.top() + Space::MD / 2.0),
                        vec2(Size::CONTROL_SM, Space::XXS + 1.0),
                    );
                    painter.rect_filled(grip, grip.height() / 2.0, cx.tokens.text_faint);
                    if dragging {
                        let all = targets(&frames);
                        let hot = all.last().copied();
                        paint_targets(&painter, &all, hot.map(|t| t.dock), outer.y_range(), cx.tokens.accent);
                        if let Some(hot) = hot {
                            let ghost = ghost_rect(hot, Size::SIDEBAR_MIN, outer.y_range());
                            paint_ghost(ui.ctx(), "sidebar-shot", ghost, Radius::ISLAND, |p| {
                                p.rect_filled(ghost, Radius::ISLAND, cx.tokens.raised);
                                p.rect_stroke(
                                    ghost,
                                    Radius::ISLAND,
                                    Stroke::new(Size::DROP_LINE, cx.tokens.accent),
                                    StrokeKind::Inside,
                                );
                            });
                        }
                    }
                });
                eprintln!("{}", path.display());
            }
        }
    }
}
