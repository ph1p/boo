//! Where the sidebar docks: at the left or right window edge, or between two
//! pane columns. Dragging its grip ([`super::sidebar`]) picks one of the
//! [`targets`]; the choice is saved as `sidebarPosition` plus
//! `sidebarDockColumn` (0 = at the edge, k = after the k-th column gap).
//!
//! Docked between columns, the panes leave a [`Hole`] for it: the pane layout
//! lays the panes out as if the sidebar were not there, then moves every
//! pane right of the hole over by the sidebar's width.

use boo_core::settings::SidebarPosition;
use boo_core::{Id, Rect, SplitDirection, SplitTree};
use boo_plugin::style::Size;
use eframe::egui;

use crate::layout::{dividers, pane_rects, with_ratio, Divider};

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

/// Where the sidebar would dock, while its grip drags and while it glides
/// into the slot: the layout puts the slot there at once, so the panes
/// make room live. `None` at rest.
pub fn preview(ctx: &egui::Context) -> Option<Dock> {
    ctx.data(|d| d.get_temp::<Option<Dock>>(preview_id())).flatten()
}

/// Sets [`preview`]; the layout picks it up next frame.
pub fn set_preview(ctx: &egui::Context, dock: Option<Dock>) {
    ctx.data_mut(|d| d.insert_temp(preview_id(), dock));
}

fn preview_id() -> egui::Id {
    egui::Id::unique("boo.sidebar.dock_preview")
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

/// How a sidebar docked between columns resizes from one of its edges: the
/// dragged edge follows the pointer 1:1 and the other one stays put.
/// From the right edge the panes right of the sidebar give up the room and
/// every border at or left of it keeps its place; from the left edge the
/// panes left of it give it up and every border right of it keeps its place
/// on screen. The split tree is re-ratioed as it goes.
#[derive(Clone, Debug, PartialEq)]
pub struct EdgeDrag {
    /// The split tree when the drag began.
    tree: SplitTree,
    /// The panes' room without the sidebar when it began, as the tree lays
    /// it out: the window's pane area less the hole.
    narrow: Rect,
    /// The border the sidebar's left edge sits on, in tree coordinates.
    hole_x: f64,
    /// The sidebar's width when the drag began.
    from: f32,
    min_pane: f64,
    /// Widest the sidebar may get before a pane on the dragged side drops
    /// under the minimum.
    pub cap: f32,
    /// Dragged by its left edge (else its right edge).
    left: bool,
}

impl EdgeDrag {
    /// For a sidebar in `sidebar` between pane `frames` (tiled panes only,
    /// laid out from `tree`), `gap` from each side, with no pane under
    /// `min_pane` wide. `None` when no pane is right of it.
    pub fn new(
        tree: &SplitTree,
        sidebar: egui::Rect,
        frames: &[egui::Rect],
        gap: f32,
        min_pane: f32,
        left: bool,
    ) -> Option<EdgeDrag> {
        let first = frames.first()?;
        let all = frames.iter().fold(*first, |all, r| all.union(*r));
        // The side the edge moves into gives the room.
        if left {
            frames.iter().find(|r| r.right() <= sidebar.left())?;
        } else {
            frames.iter().find(|r| r.left() >= sidebar.right())?;
        }
        let narrow = Rect::new(
            all.left() as f64,
            all.top() as f64,
            (all.width() - sidebar.width() - gap) as f64,
            all.height() as f64,
        );
        if narrow.width <= 0.0 {
            return None;
        }
        let mut drag = EdgeDrag {
            tree: tree.clone(),
            narrow,
            hole_x: (sidebar.left() - gap / 2.0) as f64,
            from: sidebar.width(),
            min_pane: min_pane as f64,
            cap: sidebar.width(),
            left,
        };
        drag.cap = if left { drag.widest_left(gap as f64) } else { drag.widest(gap as f64) };
        Some(drag)
    }

    /// The width that puts the dragged edge where the pointer is: the
    /// width at the press changed by the pointer's move `delta`. Never wider
    /// than the cap.
    pub fn width(&self, delta: f32) -> f32 {
        let delta = if self.left { -delta } else { delta };
        (self.from + delta).min(self.cap)
    }

    /// The split tree for the sidebar `width` wide: the undragged side
    /// where it was when the drag began.
    pub fn tree(&self, width: f32) -> SplitTree {
        let to = self.narrowed(width);
        if self.left {
            anchor_right(&self.tree, self.narrow, to, self.hole_x, (width - self.from) as f64, self.min_pane)
        } else {
            anchor_left(&self.tree, self.narrow, to, self.hole_x, self.min_pane)
        }
    }

    /// The widest the sidebar gets from its left edge: the border under it
    /// reaches the pointer, every pane left of it at least the minimum wide
    /// (never under the width it has).
    fn widest_left(&self, gap: f64) -> f32 {
        let left: Vec<Id> = pane_rects(&self.tree, self.narrow, gap)
            .into_iter()
            .filter(|(_, r)| r.max_x() <= self.hole_x + Hole::EPS)
            .map(|(id, _)| id)
            .collect();
        let fits = |width: f32| {
            let (narrow, tree) = (self.narrowed(width), self.tree(width));
            let edge = self.hole_x - (width - self.from) as f64;
            let reached = dividers(&tree, narrow)
                .iter()
                .any(|d| d.direction == SplitDirection::Horizontal && (d.position - edge).abs() < 1e-3);
            reached
                && pane_rects(&tree, narrow, gap)
                    .iter()
                    .filter(|(id, _)| left.contains(id))
                    .all(|(_, r)| r.width + gap / 2.0 >= self.min_pane)
        };
        let (mut lo, mut hi) = (self.from, self.from + self.narrow.width as f32);
        if !fits(lo) {
            return lo;
        }
        for _ in 0..24 {
            let mid = (lo + hi) / 2.0;
            if fits(mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    }

    fn narrowed(&self, width: f32) -> Rect {
        let mut narrow = self.narrow;
        narrow.width -= (width - self.from) as f64;
        narrow
    }

    /// The widest the sidebar gets with every pane right of it at least the
    /// minimum wide (never under the width it has).
    fn widest(&self, gap: f64) -> f32 {
        // The borders left of the hole as they are; a narrower room may
        // only take from the right, never push one of them left.
        let anchored: Vec<Divider> = dividers(&self.tree, self.narrow)
            .into_iter()
            .filter(|d| d.direction == SplitDirection::Horizontal && d.position <= self.hole_x + Hole::EPS)
            .collect();
        let fits = |width: f32| {
            let (narrow, tree) = (self.narrowed(width), self.tree(width));
            let now = dividers(&tree, narrow);
            let kept =
                anchored.iter().all(|d| now.iter().any(|n| n.path == d.path && (n.position - d.position).abs() < 1e-6));
            kept && pane_rects(&tree, narrow, gap)
                .iter()
                .filter(|(_, r)| r.x >= self.hole_x)
                .all(|(_, r)| r.width + gap / 2.0 >= self.min_pane)
        };
        let (mut lo, mut hi) = (self.from, self.from + self.narrow.width as f32);
        if !fits(lo) {
            return lo;
        }
        for _ in 0..24 {
            let mid = (lo + hi) / 2.0;
            if fits(mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    }
}

/// `tree` re-ratioed for the panes' room going from `from` to `to` (same
/// left edge): every column border at or left of `x` stays where it was,
/// the rest keep their ratios. Outer splits go first, so an inner border
/// is placed in its parent's new span.
pub fn anchor_left(tree: &SplitTree, from: Rect, to: Rect, x: f64, min: f64) -> SplitTree {
    const EPS: f64 = 0.5;
    let mut out = tree.clone();
    for old in dividers(tree, from) {
        if old.direction != SplitDirection::Horizontal || old.position > x + EPS {
            continue;
        }
        let Some(now) = dividers(&out, to).into_iter().find(|d| d.path == old.path) else { continue };
        out = with_ratio(&out, &old.path, now.ratio_at(old.position, 0.0, min));
    }
    out
}

/// `tree` re-ratioed for the panes' room going from `from` to `to` (same
/// left edge, `grow` narrower) as the sidebar on the border at `x` grows by
/// `grow` to the left: that border moves left by `grow`, borders left of it
/// stay, and borders right of it move left by `grow` in the tree, so they
/// keep their place on screen (the hole shifts them back by `grow` more).
pub fn anchor_right(tree: &SplitTree, from: Rect, to: Rect, x: f64, grow: f64, min: f64) -> SplitTree {
    const EPS: f64 = 0.5;
    let mut out = tree.clone();
    for old in dividers(tree, from) {
        if old.direction != SplitDirection::Horizontal {
            continue;
        }
        let target = if old.position < x - EPS { old.position } else { old.position - grow };
        let Some(now) = dividers(&out, to).into_iter().find(|d| d.path == old.path) else { continue };
        out = with_ratio(&out, &old.path, now.ratio_at(target, 0.0, min));
    }
    out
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
        let side = ERect::from_min_max(pos2(101.0, 0.0), pos2(109.0, 50.0));
        assert!(between(side, &panes));
        assert!(!between(ERect::from_min_max(pos2(201.0, 0.0), pos2(260.0, 50.0)), &panes));
    }

    #[test]
    fn the_preview_lives_in_the_context_until_cleared() {
        let ctx = egui::Context::default();
        assert_eq!(preview(&ctx), None);
        set_preview(&ctx, Some(Dock::Between(2)));
        assert_eq!(preview(&ctx), Some(Dock::Between(2)));
        set_preview(&ctx, None);
        assert_eq!(preview(&ctx), None);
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
            weights: (1, 1),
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
    fn the_sidebars_left_edge_is_no_pane_divider() {
        use crate::chrome::panes::PaneLayout;
        let (a, b) = (Id::new(), Id::new());
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), SplitTree::Leaf(b), 0.5);
        let (layout, dividers, _) = docked(&tree);
        // The sidebar's own handle resizes it from there.
        assert!(layout.divider_at(&dividers, egui::pos2(150.0, 50.0)).is_none());
    }

    #[test]
    fn the_left_edge_follows_the_pointer_and_the_right_column_stays() {
        use crate::chrome::panes::{PaneLayout, SplitLayout};
        let (a, b) = (Id::new(), Id::new());
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), SplitTree::Leaf(b), 0.5);
        // Left column 0..145, sidebar 155..255, right pane 265..410.
        let panes = [
            ERect::from_min_max(pos2(0.0, 0.0), pos2(145.0, 100.0)),
            ERect::from_min_max(pos2(265.0, 0.0), pos2(410.0, 100.0)),
        ];
        let side = ERect::from_min_max(pos2(155.0, 0.0), pos2(255.0, 100.0));
        let drag = EdgeDrag::new(&tree, side, &panes, 10.0, 80.0, true).unwrap();
        // Left grows it, right shrinks it.
        assert_eq!(drag.width(-10.0), 110.0);
        assert_eq!(drag.width(10.0), 90.0);
        let outer = Rect::new(0.0, 0.0, 410.0, 100.0);
        for width in [60.0_f32, 100.0, 140.0] {
            let moved = drag.tree(width);
            let (hole, left) = hole_in(&moved, outer, 10.0, 1, width as f64).unwrap();
            // The sidebar's right edge is where it was; its left edge moves with the width.
            assert!((left + width as f64 - 255.0).abs() < 1e-6, "{width}: {hole:?}");
            let layout = SplitLayout { hole: Some(hole), gap: 10.0, ..SplitLayout::default() };
            let (rects, _) = layout.layout(&moved, outer);
            let right = rects.iter().find(|(id, _)| *id == b).unwrap().1;
            assert!((right.x - 265.0).abs() < 1e-6, "{width}: {right:?}");
            assert!((right.max_x() - 410.0).abs() < 1e-6, "{width}: {right:?}");
            let first = rects.iter().find(|(id, _)| *id == a).unwrap().1;
            assert!((first.max_x() - (left - 10.0)).abs() < 1e-6, "{width}: {first:?}");
        }
        // The left column (150 as the tree sees it) keeps 80: the sidebar
        // grows by 70 at most.
        assert!((drag.cap - 170.0).abs() < 0.01, "{}", drag.cap);
        assert_eq!(drag.width(-5000.0), drag.cap);
        // No pane left of it: nothing to give room.
        assert!(EdgeDrag::new(&tree, side, &panes[1..], 10.0, 80.0, true).is_none());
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
    fn the_right_edge_follows_the_pointer_and_the_left_column_stays() {
        use crate::chrome::panes::{PaneLayout, SplitLayout};
        let (a, b) = (Id::new(), Id::new());
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), SplitTree::Leaf(b), 0.5);
        // Left column 0..145, sidebar 155..255, right pane 265..410.
        let panes = [
            ERect::from_min_max(pos2(0.0, 0.0), pos2(145.0, 100.0)),
            ERect::from_min_max(pos2(265.0, 0.0), pos2(410.0, 100.0)),
        ];
        let side = ERect::from_min_max(pos2(155.0, 0.0), pos2(255.0, 100.0));
        let drag = EdgeDrag::new(&tree, side, &panes, 10.0, 80.0, false).unwrap();
        assert_eq!(drag.width(10.0), 110.0);
        assert_eq!(drag.width(-10.0), 90.0);
        let outer = Rect::new(0.0, 0.0, 410.0, 100.0);
        for width in [60.0_f32, 100.0, 140.0] {
            let moved = drag.tree(width);
            let (hole, left) = hole_in(&moved, outer, 10.0, 1, width as f64).unwrap();
            // The sidebar's left edge is where it was; its right edge moves with the width.
            assert!((hole.x - 150.0).abs() < 1e-9, "{width}: {hole:?}");
            assert!((left - 155.0).abs() < 1e-9);
            let layout = SplitLayout { hole: Some(hole), gap: 10.0, ..SplitLayout::default() };
            let (rects, _) = layout.layout(&moved, outer);
            let right = rects.iter().find(|(id, _)| *id == b).unwrap().1;
            assert!((right.x - (155.0 + width as f64 + 10.0)).abs() < 1e-9, "{width}: {right:?}");
        }
        // The right column (150 as the tree sees it) keeps 80: the sidebar
        // grows by 70 at most.
        assert!((drag.cap - 170.0).abs() < 0.01, "{}", drag.cap);
        assert_eq!(drag.width(5000.0), drag.cap);
        // Already too narrow: no jump down.
        let tight = [
            ERect::from_min_max(pos2(0.0, 0.0), pos2(300.0, 100.0)),
            ERect::from_min_max(pos2(370.0, 0.0), pos2(410.0, 100.0)),
        ];
        let side = ERect::from_min_max(pos2(310.0, 0.0), pos2(360.0, 100.0));
        let narrow = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), SplitTree::Leaf(b), 0.85);
        let drag = EdgeDrag::new(&narrow, side, &tight, 10.0, 80.0, false).unwrap();
        assert_eq!(drag.cap, 50.0);
        assert!(EdgeDrag::new(&tree, side, &[], 10.0, 80.0, false).is_none());
        // No pane right of it: nothing to give room.
        assert!(EdgeDrag::new(&tree, side, &panes[..1], 10.0, 80.0, false).is_none());
    }

    #[test]
    fn anchoring_keeps_every_border_left_of_the_hole() {
        // Three columns, the right two nested: a | (b | c); hole after b.
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let right = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(b), SplitTree::Leaf(c), 0.5);
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), right, 0.4);
        let from = Rect::new(0.0, 0.0, 500.0, 100.0);
        let to = Rect::new(0.0, 0.0, 400.0, 100.0);
        let before = dividers(&tree, from);
        let hole = before.iter().find(|d| d.path == vec![true]).unwrap().position;
        let moved = anchor_left(&tree, from, to, hole, 0.0);
        let after = dividers(&moved, to);
        for d in &before {
            let now = after.iter().find(|n| n.path == d.path).unwrap();
            assert!((now.position - d.position).abs() < 1e-9, "{:?} moved to {}", d.path, now.position);
        }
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
