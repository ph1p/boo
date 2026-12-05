//! Sections stacked top to bottom with a handle between each two: drag a
//! handle to trade height between its neighbours, double-click it to go back
//! to the default sizes. Every section keeps a minimum height.
//!
//! The sizes are fractions of the height the sections share (the handles
//! take the rest), so they survive a resize of the panel. Callers keep
//! them, and save them when [`Split::finished`] says so.

use egui::{pos2, vec2, CursorIcon, Id, Rect, Sense, Ui};

use crate::style::Size;

/// The gap between two sections; the handle sits in it.
pub const HANDLE_GAP: f32 = Size::RESIZE_HANDLE;

/// Heights for `fractions` of `available` points, each at least its entry in
/// `mins`. When the minimums do not fit, they shrink in proportion.
pub fn heights(available: f32, fractions: &[f32], mins: &[f32]) -> Vec<f32> {
    let n = fractions.len();
    let available = available.max(0.0);
    let min_total: f32 = mins.iter().take(n).sum();
    if n == 0 {
        return Vec::new();
    }
    if min_total >= available {
        let scale = if min_total > 0.0 { available / min_total } else { 0.0 };
        return (0..n).map(|i| mins.get(i).copied().unwrap_or(0.0) * scale).collect();
    }
    let weights = normalized(fractions);
    let mut fixed = vec![false; n];
    // Pin every section that falls under its minimum, then share what is
    // left among the others; repeat until nothing new falls under.
    loop {
        let pinned: f32 = (0..n).filter(|&i| fixed[i]).map(|i| mins.get(i).copied().unwrap_or(0.0)).sum();
        let free_weight: f32 = (0..n).filter(|&i| !fixed[i]).map(|i| weights[i]).sum();
        let room = available - pinned;
        let out: Vec<f32> = (0..n)
            .map(|i| {
                let min = mins.get(i).copied().unwrap_or(0.0);
                if fixed[i] {
                    min
                } else if free_weight > 0.0 {
                    room * weights[i] / free_weight
                } else {
                    room / (n - fixed.iter().filter(|f| **f).count()) as f32
                }
            })
            .collect();
        let mut changed = false;
        for i in 0..n {
            if !fixed[i] && out[i] < mins.get(i).copied().unwrap_or(0.0) {
                fixed[i] = true;
                changed = true;
            }
        }
        if !changed {
            return out;
        }
    }
}

/// `fractions` scaled to sum to 1; equal shares when they sum to nothing.
pub fn normalized(fractions: &[f32]) -> Vec<f32> {
    let sum: f32 = fractions.iter().map(|f| f.max(0.0)).sum();
    if sum <= f32::EPSILON || !sum.is_finite() {
        let n = fractions.len().max(1) as f32;
        return vec![1.0 / n; fractions.len()];
    }
    fractions.iter().map(|f| f.max(0.0) / sum).collect()
}

/// `heights` after moving handle `handle` (between sections `handle` and
/// `handle + 1`) down by `delta`: the two trade height, each kept at its
/// minimum; the others keep theirs.
pub fn dragged(heights: &[f32], mins: &[f32], handle: usize, delta: f32) -> Vec<f32> {
    let mut out = heights.to_vec();
    if handle + 1 >= heights.len() {
        return out;
    }
    let pair = heights[handle] + heights[handle + 1];
    let low = mins.get(handle).copied().unwrap_or(0.0);
    let high = (pair - mins.get(handle + 1).copied().unwrap_or(0.0)).max(low);
    let above = (heights[handle] + delta).clamp(low, high).min(pair);
    out[handle] = above;
    out[handle + 1] = pair - above;
    out
}

/// `heights` as fractions of their sum.
pub fn fractions_of(heights: &[f32]) -> Vec<f32> {
    normalized(heights)
}

/// What [`SplitStack::show`] laid out.
pub struct Split {
    /// Each section's rect, top to bottom.
    pub sections: Vec<Rect>,
    /// A drag ended or a double-click reset the sizes: save them now.
    pub finished: bool,
}

/// A stack of resizable sections. See the module docs.
pub struct SplitStack<'a> {
    id: Id,
    defaults: &'a [f32],
    mins: &'a [f32],
    accent: egui::Color32,
}

impl<'a> SplitStack<'a> {
    /// A stack with `defaults` as its starting fractions and `mins` as each
    /// section's minimum height. `id` must be unique per stack.
    pub fn new(id: Id, defaults: &'a [f32], mins: &'a [f32]) -> Self {
        SplitStack { id, defaults, mins, accent: egui::Color32::PLACEHOLDER }
    }

    /// The colour of a hovered or dragged handle's line; the selection
    /// colour by default.
    pub fn accent(mut self, color: egui::Color32) -> Self {
        self.accent = color;
        self
    }

    /// Lays the sections out in `rect` from `fractions` (one per section;
    /// the defaults when the count is wrong), handling the handles.
    pub fn show(&self, ui: &mut Ui, rect: Rect, fractions: &mut Vec<f32>) -> Split {
        let n = self.defaults.len();
        if fractions.len() != n {
            *fractions = self.defaults.to_vec();
        }
        let handles = n.saturating_sub(1) as f32 * HANDLE_GAP;
        let available = (rect.height() - handles).max(0.0);
        let mut sizes = heights(available, fractions, self.mins);
        let mut finished = false;
        let accent =
            if self.accent == egui::Color32::PLACEHOLDER { ui.visuals().selection.bg_fill } else { self.accent };

        let mut y = rect.top();
        for handle in 0..n.saturating_sub(1) {
            y += sizes[handle];
            let hit = Rect::from_min_max(pos2(rect.left(), y), pos2(rect.right(), y + HANDLE_GAP));
            let response = ui.interact(hit, self.id.with(("handle", handle)), Sense::click_and_drag());
            if response.double_clicked() {
                *fractions = self.defaults.to_vec();
                sizes = heights(available, fractions, self.mins);
                finished = true;
            } else if response.dragged() {
                let delta = response.drag_delta().y;
                if delta != 0.0 {
                    sizes = dragged(&sizes, self.mins, handle, delta);
                    *fractions = fractions_of(&sizes);
                }
            }
            if response.drag_stopped() {
                finished = true;
            }
            if response.hovered() || response.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
                let line = Rect::from_center_size(hit.center(), vec2(rect.width(), Size::RESIZE_LINE));
                ui.painter().rect_filled(line, Size::RESIZE_LINE / 2.0, accent);
            }
            y += HANDLE_GAP;
        }

        let mut top = rect.top();
        let sections = sizes
            .iter()
            .map(|height| {
                let section = Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), *height));
                top += height + HANDLE_GAP;
                section
            })
            .collect();
        Split { sections, finished }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01)
    }

    #[test]
    fn heights_follow_the_fractions() {
        assert!(close(&heights(300.0, &[2.0, 1.0], &[0.0, 0.0]), &[200.0, 100.0]));
        assert!(close(&heights(300.0, &[0.0, 0.0], &[0.0, 0.0]), &[150.0, 150.0]));
    }

    #[test]
    fn heights_keep_each_minimum() {
        assert!(close(&heights(300.0, &[0.95, 0.05], &[40.0, 60.0]), &[240.0, 60.0]));
        // Too small for both minimums: they shrink alike.
        assert!(close(&heights(50.0, &[0.5, 0.5], &[40.0, 60.0]), &[20.0, 30.0]));
    }

    #[test]
    fn a_drag_trades_height_between_neighbours_only() {
        let start = [100.0, 100.0, 100.0];
        assert!(close(&dragged(&start, &[30.0; 3], 0, 20.0), &[120.0, 80.0, 100.0]));
        assert!(close(&dragged(&start, &[30.0; 3], 1, -500.0), &[100.0, 30.0, 170.0]));
        assert!(close(&dragged(&start, &[30.0; 3], 0, 500.0), &[170.0, 30.0, 100.0]));
        assert!(close(&dragged(&start, &[30.0; 3], 2, 10.0), &start));
    }

    #[test]
    fn fractions_round_trip_through_heights() {
        let fractions = fractions_of(&[120.0, 80.0]);
        assert!(close(&fractions, &[0.6, 0.4]));
        assert!(close(&heights(200.0, &fractions, &[0.0, 0.0]), &[120.0, 80.0]));
    }
}
