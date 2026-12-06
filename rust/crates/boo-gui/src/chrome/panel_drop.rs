//! Where a plugin dragged out of the switcher opens among the panes: as
//! one more card of the panel pane when there is one, else as a new pane
//! split off the pane under the pointer, toward its nearest edge. Pure
//! geometry; the plugin host paints the preview and opens the panel.

use boo_core::{Id, PaneDirection};
use eframe::egui::{self, pos2, Pos2, Rect};

/// The tiled panes drawn this frame, for a plugin dragged over them.
#[derive(Clone, Debug, Default)]
pub struct Panes {
    pass: u64,
    pub panes: Vec<(Id, Rect)>,
    /// The pane of plugin panels, which takes every new panel.
    pub panel: Option<Id>,
}

/// Where a drop at the pointer opens the panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Landing {
    pub pane: Id,
    /// The side split off `pane`; `None` adds a card to the panel pane.
    pub edge: Option<PaneDirection>,
    /// What the new pane or card takes, for the preview.
    pub preview: Rect,
}

fn panes_id() -> egui::Id {
    egui::Id::unique("boo.panel.drop")
}

/// Records the tiled panes drawn this frame.
pub fn publish(ctx: &egui::Context, panes: Vec<(Id, Rect)>, panel: Option<Id>) {
    let published = Panes { pass: ctx.cumulative_pass_nr(), panes, panel };
    ctx.data_mut(|data| data.insert_temp(panes_id(), published));
}

/// The panes drawn this frame or the last.
pub fn published(ctx: &egui::Context) -> Option<Panes> {
    ctx.data(|data| data.get_temp::<Panes>(panes_id())).filter(|p| p.pass + 2 > ctx.cumulative_pass_nr())
}

/// The pane's side nearest `pointer`, relative to its size.
pub fn nearest_edge(rect: Rect, pointer: Pos2) -> PaneDirection {
    let x = (pointer.x - rect.left()) / rect.width().max(1.0);
    let y = (pointer.y - rect.top()) / rect.height().max(1.0);
    let sides = [
        (x, PaneDirection::Left),
        (1.0 - x, PaneDirection::Right),
        (y, PaneDirection::Up),
        (1.0 - y, PaneDirection::Down),
    ];
    sides.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map_or(PaneDirection::Right, |(_, side)| side)
}

/// The half of `rect` a split toward `edge` gives the new pane.
pub fn half(rect: Rect, edge: PaneDirection) -> Rect {
    let c = rect.center();
    match edge {
        PaneDirection::Left => Rect::from_min_max(rect.min, pos2(c.x, rect.bottom())),
        PaneDirection::Right => Rect::from_min_max(pos2(c.x, rect.top()), rect.max),
        PaneDirection::Up => Rect::from_min_max(rect.min, pos2(rect.right(), c.y)),
        PaneDirection::Down => Rect::from_min_max(pos2(rect.left(), c.y), rect.max),
    }
}

impl Panes {
    /// Every pane together.
    pub fn area(&self) -> Option<Rect> {
        self.panes.iter().map(|(_, r)| *r).reduce(|a, b| a.union(b))
    }

    /// Where a drop at `pointer` opens the panel: anywhere over the panes
    /// lands in the panel pane when there is one.
    pub fn landing(&self, pointer: Pos2) -> Option<Landing> {
        if !self.area()?.contains(pointer) {
            return None;
        }
        if let Some((pane, rect)) = self.panel.and_then(|id| self.panes.iter().find(|(p, _)| *p == id)) {
            return Some(Landing { pane: *pane, edge: None, preview: *rect });
        }
        let (pane, rect) = self.panes.iter().find(|(_, r)| r.contains(pointer))?;
        let edge = nearest_edge(*rect, pointer);
        Some(Landing { pane: *pane, edge: Some(edge), preview: half(*rect, edge) })
    }
}

/// The control protocol's name for `edge`.
pub fn direction_name(edge: PaneDirection) -> &'static str {
    match edge {
        PaneDirection::Left => "left",
        PaneDirection::Right => "right",
        PaneDirection::Up => "up",
        PaneDirection::Down => "down",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    fn rect(x: f32, w: f32) -> Rect {
        Rect::from_min_size(pos2(x, 0.0), vec2(w, 400.0))
    }

    #[test]
    fn the_nearest_edge_takes_the_split() {
        let r = rect(0.0, 400.0);
        assert_eq!(nearest_edge(r, pos2(390.0, 200.0)), PaneDirection::Right);
        assert_eq!(nearest_edge(r, pos2(10.0, 200.0)), PaneDirection::Left);
        assert_eq!(nearest_edge(r, pos2(200.0, 5.0)), PaneDirection::Up);
        assert_eq!(nearest_edge(r, pos2(200.0, 395.0)), PaneDirection::Down);
        assert_eq!(half(r, PaneDirection::Right), Rect::from_min_max(pos2(200.0, 0.0), pos2(400.0, 400.0)));
    }

    #[test]
    fn a_drop_splits_the_pane_under_it_or_joins_the_panel_pane() {
        let (a, b) = (Id::new(), Id::new());
        let mut panes = Panes { pass: 0, panes: vec![(a, rect(0.0, 300.0)), (b, rect(300.0, 300.0))], panel: None };
        let landing = panes.landing(pos2(580.0, 200.0)).unwrap();
        assert_eq!((landing.pane, landing.edge), (b, Some(PaneDirection::Right)));
        assert_eq!(panes.landing(pos2(700.0, 200.0)), None, "outside the panes");
        panes.panel = Some(b);
        let landing = panes.landing(pos2(20.0, 200.0)).unwrap();
        assert_eq!((landing.pane, landing.edge, landing.preview), (b, None, rect(300.0, 300.0)));
    }
}
