//! Layout math: pane frames inside the window and the terminal grid that fits a frame.

use boo_core::{Id, Rect, SplitDirection, SplitTree};
use boo_term::TermSize;

/// Size of one terminal cell in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellMetrics {
    pub width: f32,
    pub height: f32,
}

impl CellMetrics {
    /// Rounds the glyph advance and line height to whole physical pixels, so
    /// cell edges never fall between pixels and leave seams.
    pub fn snapped(width: f32, height: f32, pixels_per_point: f32) -> Self {
        let ppp = if pixels_per_point > 0.0 { pixels_per_point } else { 1.0 };
        let snap = |v: f32| ((v * ppp).round().max(1.0)) / ppp;
        CellMetrics { width: snap(width), height: snap(height) }
    }
}

/// Columns and rows that fit `width`×`height` points; at least 1×1.
pub fn grid_size(width: f32, height: f32, cell: CellMetrics) -> TermSize {
    let fit = |space: f32, step: f32| {
        if step <= 0.0 || !space.is_finite() {
            return 1;
        }
        (space / step).floor().clamp(1.0, u16::MAX as f32) as u16
    };
    TermSize::new(fit(width, cell.width), fit(height, cell.height))
}

/// Frame of every pane of `tree` inside `outer`, leaving `gap` points between
/// neighbors (each inner edge gives up half) and none at the outer edges.
pub fn pane_rects(tree: &SplitTree, outer: Rect, gap: f64) -> Vec<(Id, Rect)> {
    const EPS: f64 = 0.5;
    let half = gap / 2.0;
    tree.leaf_frames(outer)
        .into_iter()
        .map(|(id, frame)| {
            let left = if frame.x > outer.x + EPS { half } else { 0.0 };
            let right = if frame.max_x() < outer.max_x() - EPS { half } else { 0.0 };
            let top = if frame.y > outer.y + EPS { half } else { 0.0 };
            let bottom = if frame.max_y() < outer.max_y() - EPS { half } else { 0.0 };
            let rect = Rect::new(
                frame.x + left,
                frame.y + top,
                (frame.width - left - right).max(0.0),
                (frame.height - top - bottom).max(0.0),
            );
            (id, rect)
        })
        .collect()
}

/// Where a point falls in a terminal grid: cell and which half of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellHit {
    pub row: usize,
    pub col: usize,
    /// Left half of the cell.
    pub left: bool,
}

/// The cell under (`x`, `y`) points from the grid's top-left, clamped into a
/// `size` grid (so a drag past an edge selects up to that edge).
pub fn cell_at(x: f32, y: f32, cell: CellMetrics, size: TermSize) -> CellHit {
    let clamp = |v: f32, step: f32, count: u16| {
        let index = if step > 0.0 && v.is_finite() { (v / step).floor() } else { 0.0 };
        index.clamp(0.0, count.saturating_sub(1) as f32) as usize
    };
    let col = clamp(x, cell.width, size.cols);
    let left = if x < 0.0 {
        true
    } else if x >= size.cols as f32 * cell.width {
        false
    } else {
        x - col as f32 * cell.width < cell.width / 2.0
    };
    CellHit { row: clamp(y, cell.height, size.rows), col, left }
}

/// Lines to scroll while a selection is dragged past the top (positive: into
/// history) or bottom (negative) of a grid spanning `top..bottom`: one per
/// frame at the edge, faster the farther out, at most `MAX`.
pub fn autoscroll_lines(y: f32, top: f32, bottom: f32, cell_height: f32) -> i32 {
    const MAX: f32 = 8.0;
    let step = cell_height.max(1.0);
    let lines = |distance: f32| (1.0 + (distance / step).floor()).min(MAX) as i32;
    if !y.is_finite() {
        0
    } else if y < top {
        lines(top - y)
    } else if y > bottom {
        -lines(y - bottom)
    } else {
        0
    }
}

/// The border between the two children of a split, for dragging.
#[derive(Clone, Debug, PartialEq)]
pub struct Divider {
    /// Which child to descend into from the root to reach the split: false = first.
    pub path: Vec<bool>,
    pub direction: SplitDirection,
    /// The area the split lays out; the ratio is measured across it.
    pub span: Rect,
    /// Where the border is: x for a horizontal split, y for a vertical one.
    pub position: f64,
    /// Panes each side stacks along the split, each of which needs its
    /// minimum: a side split the same way again gives way sooner.
    pub weights: (usize, usize),
}

impl Divider {
    /// A strip `thickness` wide centred on the border, as `(x, y, width, height)`.
    pub fn hit_rect(&self, thickness: f64) -> Rect {
        let half = thickness / 2.0;
        match self.direction {
            SplitDirection::Horizontal => Rect::new(self.position - half, self.span.y, thickness, self.span.height),
            SplitDirection::Vertical => Rect::new(self.span.x, self.position - half, self.span.width, thickness),
        }
    }

    /// The ratio that puts the border at `x`/`y`, keeping every pane on
    /// each side at least `min` points. A span too small for that gets the
    /// balanced ratio.
    pub fn ratio_at(&self, x: f64, y: f64, min: f64) -> f64 {
        let (start, length, at) = match self.direction {
            SplitDirection::Horizontal => (self.span.x, self.span.width, x),
            SplitDirection::Vertical => (self.span.y, self.span.height, y),
        };
        if length <= 0.0 {
            return 0.5;
        }
        let (a, b) = (self.weights.0.max(1) as f64, self.weights.1.max(1) as f64);
        let (low, high) = (min * a / length, 1.0 - min * b / length);
        if low > high {
            return a / (a + b);
        }
        ((at - start) / length).clamp(low, high)
    }
}

/// Every split's border inside `outer`, outermost first.
pub fn dividers(tree: &SplitTree, outer: Rect) -> Vec<Divider> {
    fn walk(tree: &SplitTree, rect: Rect, path: &mut Vec<bool>, out: &mut Vec<Divider>) {
        let SplitTree::Split { direction, first, second, ratio } = tree else { return };
        let (a, _) = SplitTree::child_sizes(rect.size(), *direction, *ratio);
        let (first_rect, second_rect, position) = match direction {
            SplitDirection::Horizontal => (
                Rect::new(rect.x, rect.y, a.width, rect.height),
                Rect::new(rect.x + a.width, rect.y, rect.width - a.width, rect.height),
                rect.x + a.width,
            ),
            SplitDirection::Vertical => (
                Rect::new(rect.x, rect.y, rect.width, a.height),
                Rect::new(rect.x, rect.y + a.height, rect.width, rect.height - a.height),
                rect.y + a.height,
            ),
        };
        let weights = (first.weight(*direction), second.weight(*direction));
        out.push(Divider { path: path.clone(), direction: *direction, span: rect, position, weights });
        path.push(false);
        walk(first, first_rect, path, out);
        path.pop();
        path.push(true);
        walk(second, second_rect, path, out);
        path.pop();
    }
    let mut out = Vec::new();
    walk(tree, outer, &mut Vec::new(), &mut out);
    out
}

/// `tree` with the split at `path` set to `ratio`; unchanged if `path` leads nowhere.
/// (`boo_core::SplitTree` has no ratio setter, so the GUI rebuilds the tree.)
pub fn with_ratio(tree: &SplitTree, path: &[bool], ratio: f64) -> SplitTree {
    let SplitTree::Split { direction, first, second, ratio: old } = tree else { return tree.clone() };
    match path.split_first() {
        None => SplitTree::split(*direction, (**first).clone(), (**second).clone(), ratio),
        Some((false, rest)) => SplitTree::split(*direction, with_ratio(first, rest, ratio), (**second).clone(), *old),
        Some((true, rest)) => SplitTree::split(*direction, (**first).clone(), with_ratio(second, rest, ratio), *old),
    }
}

/// `tree` with the split at `path` set to its balanced ratio: every leaf
/// along its direction gets the same share, as a double click on the divider
/// asks.
pub fn balanced(tree: &SplitTree, path: &[bool]) -> SplitTree {
    let mut node = tree;
    for &second in path {
        let SplitTree::Split { first, second: other, .. } = node else { return tree.clone() };
        node = if second { other } else { first };
    }
    match node.balanced_ratio() {
        Some(ratio) => with_ratio(tree, path, ratio),
        None => tree.clone(),
    }
}

/// Widths of `count` tabs sharing `available` points: each wants `preferred`,
/// shrinks evenly down to `min`, and never grows past `preferred`.
pub fn tab_width(available: f32, count: usize, preferred: f32, min: f32) -> f32 {
    if count == 0 {
        return preferred;
    }
    (available / count as f32).clamp(min, preferred)
}

/// Indices of the `widths` that fit in `available` points, `gap` apart, in
/// order. `keep` (the shown workspace) is always among them: items before it
/// give way from the end until it fits.
pub fn fit_items(widths: &[f32], gap: f32, available: f32, keep: Option<usize>) -> Vec<usize> {
    let total =
        |shown: &[usize], extra: f32| shown.iter().map(|i| widths[*i]).sum::<f32>() + extra + gap * shown.len() as f32;
    let mut shown: Vec<usize> = Vec::new();
    for (index, width) in widths.iter().enumerate() {
        if total(&shown, *width) > available {
            break;
        }
        shown.push(index);
    }
    if let Some(keep) = keep.filter(|k| *k < widths.len() && !shown.contains(k)) {
        while !shown.is_empty() && total(&shown, widths[keep]) > available {
            shown.pop();
        }
        shown.push(keep);
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflowing_items_drop_but_the_kept_one_stays() {
        let widths = [50.0, 50.0, 50.0, 50.0];
        assert_eq!(fit_items(&widths, 4.0, 500.0, Some(3)), vec![0, 1, 2, 3]);
        // 50 + 4 + 50 = 104 fits, a third needs 158.
        assert_eq!(fit_items(&widths, 4.0, 110.0, Some(0)), vec![0, 1]);
        assert_eq!(fit_items(&widths, 4.0, 110.0, Some(3)), vec![0, 3]);
        assert_eq!(fit_items(&widths, 4.0, 110.0, None), vec![0, 1]);
        // Too narrow for anything: the kept item still shows (clipped).
        assert_eq!(fit_items(&widths, 4.0, 10.0, Some(2)), vec![2]);
        assert_eq!(fit_items(&widths, 4.0, 10.0, None), Vec::<usize>::new());
        assert_eq!(fit_items(&[], 4.0, 10.0, Some(0)), Vec::<usize>::new());
    }

    #[test]
    fn cell_hits_clamp_and_pick_a_side() {
        let cell = CellMetrics { width: 10.0, height: 20.0 };
        let size = TermSize::new(5, 3);
        assert_eq!(cell_at(0.0, 0.0, cell, size), CellHit { row: 0, col: 0, left: true });
        assert_eq!(cell_at(14.0, 25.0, cell, size), CellHit { row: 1, col: 1, left: true });
        assert_eq!(cell_at(16.0, 25.0, cell, size), CellHit { row: 1, col: 1, left: false });
        // Past the edges: the edge cell, on the outer side.
        assert_eq!(cell_at(-5.0, -5.0, cell, size), CellHit { row: 0, col: 0, left: true });
        assert_eq!(cell_at(500.0, 500.0, cell, size), CellHit { row: 2, col: 4, left: false });
    }

    #[test]
    fn dividers_follow_the_tree_and_ratios_update() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let right = SplitTree::split(SplitDirection::Vertical, SplitTree::Leaf(b), SplitTree::Leaf(c), 0.5);
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), right, 0.25);
        let found = dividers(&tree, Rect::new(0.0, 0.0, 400.0, 100.0));
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].path, Vec::<bool>::new());
        assert_eq!(found[0].position, 100.0);
        assert_eq!(found[0].hit_rect(6.0), Rect::new(97.0, 0.0, 6.0, 100.0));
        assert_eq!(found[1].path, vec![true]);
        assert_eq!(found[1].direction, SplitDirection::Vertical);
        assert_eq!(found[1].span, Rect::new(100.0, 0.0, 300.0, 100.0));
        assert_eq!(found[1].position, 50.0);

        assert_eq!(found[0].ratio_at(200.0, 0.0, 0.0), 0.5);
        assert_eq!(found[0].ratio_at(-50.0, 0.0, 40.0), 0.1);
        assert_eq!(found[1].ratio_at(0.0, 75.0, 0.0), 0.75);

        let moved = with_ratio(&tree, &found[1].path, 0.75);
        let SplitTree::Split { ratio, second, .. } = &moved else { panic!() };
        assert_eq!(*ratio, 0.25);
        assert!(matches!(**second, SplitTree::Split { ratio, .. } if ratio == 0.75));
        assert!(moved.has_same_structure(&tree));
        assert_eq!(with_ratio(&tree, &[false, true], 0.9), tree);
    }

    #[test]
    fn balancing_a_split_shares_its_direction_evenly() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let right = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(b), SplitTree::Leaf(c), 0.9);
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), right, 0.8);
        // Three columns: the outer split gives the left one a third.
        let SplitTree::Split { ratio, second, .. } = balanced(&tree, &[]) else { panic!() };
        assert!((ratio - 1.0 / 3.0).abs() < 1e-9);
        // Only that split changes.
        assert!(matches!(*second, SplitTree::Split { ratio, .. } if ratio == 0.9));
        let SplitTree::Split { second, ratio, .. } = balanced(&tree, &[true]) else { panic!() };
        assert_eq!(ratio, 0.8);
        assert!(matches!(*second, SplitTree::Split { ratio, .. } if ratio == 0.5));
    }

    #[test]
    fn grid_fits_whole_cells() {
        let cell = CellMetrics { width: 8.0, height: 16.0 };
        assert_eq!(grid_size(800.0, 480.0, cell), TermSize::new(100, 30));
        assert_eq!(grid_size(807.9, 495.0, cell), TermSize::new(100, 30));
        assert_eq!(grid_size(0.0, 0.0, cell), TermSize::new(1, 1));
        assert_eq!(grid_size(-5.0, f32::NAN, cell), TermSize::new(1, 1));
        assert_eq!(grid_size(100.0, 100.0, CellMetrics { width: 0.0, height: 0.0 }), TermSize::new(1, 1));
    }

    #[test]
    fn dragging_past_an_edge_scrolls_faster_farther_out() {
        assert_eq!(autoscroll_lines(50.0, 10.0, 100.0, 20.0), 0);
        assert_eq!(autoscroll_lines(5.0, 10.0, 100.0, 20.0), 1);
        assert_eq!(autoscroll_lines(-35.0, 10.0, 100.0, 20.0), 3);
        assert_eq!(autoscroll_lines(105.0, 10.0, 100.0, 20.0), -1);
        assert_eq!(autoscroll_lines(10_000.0, 10.0, 100.0, 20.0), -8);
        assert_eq!(autoscroll_lines(f32::NAN, 10.0, 100.0, 20.0), 0);
    }

    #[test]
    fn metrics_snap_to_physical_pixels() {
        assert_eq!(CellMetrics::snapped(8.4, 16.6, 1.0), CellMetrics { width: 8.0, height: 17.0 });
        assert_eq!(CellMetrics::snapped(8.4, 16.6, 2.0), CellMetrics { width: 8.5, height: 16.5 });
        assert_eq!(CellMetrics::snapped(0.1, 0.1, 0.0), CellMetrics { width: 1.0, height: 1.0 });
    }

    #[test]
    fn single_pane_fills_outer() {
        let id = Id::new();
        let outer = Rect::new(10.0, 20.0, 300.0, 200.0);
        assert_eq!(pane_rects(&SplitTree::Leaf(id), outer, 4.0), vec![(id, outer)]);
    }

    #[test]
    fn split_leaves_gap_between_panes_only() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let right = SplitTree::split(SplitDirection::Vertical, SplitTree::Leaf(b), SplitTree::Leaf(c), 0.5);
        let tree = SplitTree::split(SplitDirection::Horizontal, SplitTree::Leaf(a), right, 0.5);
        let rects = pane_rects(&tree, Rect::new(0.0, 0.0, 200.0, 100.0), 4.0);
        assert_eq!(rects[0], (a, Rect::new(0.0, 0.0, 98.0, 100.0)));
        assert_eq!(rects[1], (b, Rect::new(102.0, 0.0, 98.0, 48.0)));
        assert_eq!(rects[2], (c, Rect::new(102.0, 52.0, 98.0, 48.0)));
    }

    #[test]
    fn tabs_shrink_between_min_and_preferred() {
        assert_eq!(tab_width(1000.0, 2, 180.0, 60.0), 180.0);
        assert_eq!(tab_width(300.0, 3, 180.0, 60.0), 100.0);
        assert_eq!(tab_width(100.0, 5, 180.0, 60.0), 60.0);
        assert_eq!(tab_width(100.0, 0, 180.0, 60.0), 180.0);
    }
}
