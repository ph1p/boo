//! Where a dragged panel goes back into the sidebar's switcher: the
//! column's main card, and a band down each window edge. On the sidebar's
//! own edge a band tucks the panel in; on the other it moves the sidebar
//! there too. The sidebar's edge has no band while the column shows its
//! main card: the card takes the drop, and the column keeps its slots.
//!
//! The app publishes the bands each frame ([`publish`]); the drags of an
//! island, the main panel and a panel tab read them.

use boo_core::settings::SidebarPosition;
use boo_core::sidebar_layout::MAIN;
use boo_plugin::style::{Radius, Space, Type};
use boo_plugin::Theme;
use eframe::egui::{self, pos2, vec2, Pos2, Rect, Stroke};

use super::sidebar_column::{self, Placed};
use crate::core::GuiCore;

/// A band's width.
pub const BAND: f32 = 40.0;

/// A drop on a band: the switcher takes the panel, and the sidebar docks at
/// the band's edge (`left`) when it `moves`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EdgeDrop {
    pub left: bool,
    pub moves: bool,
}

/// Where a dragged panel goes back into the switcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tuck {
    /// The column's main card.
    Main,
    Edge(EdgeDrop),
}

/// The window edges, as the app published them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edges {
    pass: u64,
    /// The window under its toolbar: the bands never cover the traffic
    /// lights.
    pub area: Rect,
    /// The edge the sidebar docks at: left (`Some(true)`), right, or
    /// between panes (`None`).
    pub side: Option<bool>,
}

impl Edges {
    pub fn new(area: Rect, side: Option<bool>) -> Self {
        Self { pass: 0, area, side }
    }

    /// Each band and its drop. `main_shown`: the column shows its main
    /// card, which takes the drop on the sidebar's edge.
    pub fn bands(&self, main_shown: bool) -> Vec<(Rect, EdgeDrop)> {
        let band = BAND.min(self.area.width() / 4.0);
        [true, false]
            .into_iter()
            .filter_map(|left| {
                let here = self.side == Some(left);
                if here && main_shown {
                    return None;
                }
                let x = if left {
                    self.area.left()..=self.area.left() + band
                } else {
                    self.area.right() - band..=self.area.right()
                };
                Some((Rect::from_x_y_ranges(x, self.area.y_range()), EdgeDrop { left, moves: !here }))
            })
            .collect()
    }
}

/// The part of the main card that takes a drop: its middle half. Its top
/// and bottom quarters stay the column's slots, above and below it.
pub fn main_zone(placed: &[Placed]) -> Option<Rect> {
    let main = placed.iter().find(|p| p.id == MAIN && p.rect.is_positive())?;
    Some(main.rect.shrink2(vec2(0.0, main.rect.height() / 4.0)))
}

/// Where a drop at `pointer` tucks the panel in: the main card when `main`
/// may take it (not the main panel's own drag), else a band.
pub fn tuck_at(edges: &Edges, placed: &[Placed], main: bool, pointer: Pos2) -> Option<Tuck> {
    let zone = main_zone(placed);
    if main && zone.is_some_and(|z| z.contains(pointer)) {
        return Some(Tuck::Main);
    }
    edges.bands(zone.is_some()).into_iter().find(|(r, _)| r.contains(pointer)).map(|(_, drop)| Tuck::Edge(drop))
}

fn published_id() -> egui::Id {
    egui::Id::unique("boo.sidebar.edges")
}

/// Records the window under its toolbar and the sidebar's edge, while the
/// sidebar shows (a hidden one takes no panel back).
pub fn publish(ctx: &egui::Context, area: Rect, side: Option<bool>) {
    let edges = Edges { pass: ctx.cumulative_pass_nr(), area, side };
    ctx.data_mut(|data| data.insert_temp(published_id(), edges));
}

/// The bands published this frame or the last.
pub fn published(ctx: &egui::Context) -> Option<Edges> {
    ctx.data(|data| data.get_temp::<Edges>(published_id())).filter(|e| e.pass + 2 > ctx.cumulative_pass_nr())
}

/// The column's entries as drawn last, none when it did not draw.
fn placed(ctx: &egui::Context) -> Vec<Placed> {
    sidebar_column::published(ctx).map(|c| c.placed).unwrap_or_default()
}

/// Where a drop at `pointer` tucks the panel in, by what was published.
pub fn target(ctx: &egui::Context, main: bool, pointer: Pos2) -> Option<Tuck> {
    tuck_at(&published(ctx)?, &placed(ctx), main, pointer)
}

/// Docks the sidebar at the band's edge when the drop `moves` it.
pub fn dock(core: &GuiCore, drop: EdgeDrop) {
    if drop.moves {
        let side = if drop.left { SidebarPosition::Left } else { SidebarPosition::Right };
        core.write_settings(|s| {
            s.set_sidebar_position(side);
            s.set_sidebar_dock_column(0);
        });
    }
}

/// Paints every place the panel can go back into the switcher: each band
/// and the main card (when `main`) faint, the one under `pointer` strong
/// and named.
pub fn paint(ctx: &egui::Context, theme: &Theme, main: bool, pointer: Option<Pos2>) {
    let Some(edges) = published(ctx) else { return };
    let placed = placed(ctx);
    let hot = pointer.and_then(|p| tuck_at(&edges, &placed, main, p));
    let painter =
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.sidebar.edges.paint")));
    let zone = main_zone(&placed);
    if let Some(zone) = zone.filter(|_| main) {
        paint_zone(&painter, theme, zone.shrink(Space::XS), hot == Some(Tuck::Main), "Show in Sidebar", None);
    }
    for (band, drop) in edges.bands(zone.is_some()) {
        let name = if drop.moves { "Move Sidebar Here" } else { "Back to Sidebar" };
        let r = band.shrink(Space::XS);
        paint_zone(&painter, theme, r, hot == Some(Tuck::Edge(drop)), name, Some(drop.left));
    }
}

/// One drop zone: a faint band, strong and named when `hot`. A band along
/// an edge (`edge` its side) is too narrow for its name: a tag beside it.
fn paint_zone(painter: &egui::Painter, theme: &Theme, r: Rect, hot: bool, name: &str, edge: Option<bool>) {
    let accent = theme.accent;
    let fill = accent.gamma_multiply(if hot { 0.22 } else { 0.06 });
    let stroke = Stroke::new(if hot { 1.5 } else { 1.0 }, accent.gamma_multiply(if hot { 0.9 } else { 0.3 }));
    painter.rect(r, Radius::CONTROL, fill, stroke, egui::StrokeKind::Inside);
    if !hot {
        return;
    }
    let Some(left) = edge else {
        painter.text(r.center(), egui::Align2::CENTER_CENTER, name, Type::Caption.font(), theme.foreground);
        return;
    };
    let galley = painter.layout_no_wrap(name.to_owned(), Type::Caption.font(), theme.foreground);
    let size = galley.size() + vec2(Space::SM, Space::XS) * 2.0;
    let x = if left { r.right() + Space::XS } else { r.left() - Space::XS - size.x };
    let tag = Rect::from_min_size(pos2(x, r.center().y - size.y / 2.0), size);
    painter.rect(tag, Radius::CONTROL, theme.surface, Stroke::new(1.0, accent), egui::StrokeKind::Inside);
    painter.galley(tag.center() - galley.size() / 2.0, galley, theme.foreground);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect::from_min_max(pos2(0.0, 40.0), pos2(1000.0, 800.0))
    }

    fn main_card() -> Vec<Placed> {
        let rect = Rect::from_min_max(pos2(8.0, 48.0), pos2(248.0, 448.0));
        vec![Placed { index: 0, id: MAIN.to_string(), rect }]
    }

    #[test]
    fn the_sidebars_edge_has_a_band_only_without_a_main_card() {
        let edges = Edges::new(area(), Some(true));
        let bands = edges.bands(true);
        assert_eq!(bands.len(), 1);
        assert_eq!(bands[0].1, EdgeDrop { left: false, moves: true });
        assert_eq!(bands[0].0.right(), 1000.0);
        let bands = edges.bands(false);
        assert_eq!(bands[0].1, EdgeDrop { left: true, moves: false });
        assert_eq!(bands[0].0.top(), 40.0, "under the toolbar");
    }

    #[test]
    fn a_sidebar_between_panes_moves_on_either_band() {
        let edges = Edges::new(area(), None);
        assert!(edges.bands(true).iter().all(|(_, drop)| drop.moves));
    }

    #[test]
    fn the_main_cards_middle_tucks_its_edges_stay_slots() {
        let edges = Edges::new(area(), Some(true));
        let placed = main_card();
        assert_eq!(tuck_at(&edges, &placed, true, pos2(100.0, 250.0)), Some(Tuck::Main));
        assert_eq!(tuck_at(&edges, &placed, true, pos2(100.0, 60.0)), None, "top quarter");
        assert_eq!(tuck_at(&edges, &placed, false, pos2(100.0, 250.0)), None, "the main panel's own drag");
        assert_eq!(
            tuck_at(&edges, &placed, true, pos2(990.0, 250.0)),
            Some(Tuck::Edge(EdgeDrop { left: false, moves: true }))
        );
        assert_eq!(tuck_at(&edges, &placed, true, pos2(500.0, 250.0)), None);
        assert_eq!(tuck_at(&edges, &placed, true, pos2(990.0, 20.0)), None, "over the toolbar");
    }
}
