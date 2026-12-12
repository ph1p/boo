//! Where a dragged panel lands along the window's sides: back in the
//! sidebar's switcher (the column's main card, or a band down the sidebar's
//! edge), or in the aside, the column of islands across from the sidebar (a
//! band down the other edge, or a slot of the aside once it shows). The
//! sidebar's edge has no band while the column shows its main card: the
//! card takes the drop, and the column keeps its slots.
//!
//! The app publishes the bands each frame ([`publish`]), the aside its
//! islands ([`publish_aside`]); the drags of an island, the main panel and a
//! panel tab read them.

use boo_core::sidebar_layout::{MAIN, WORKSPACES};
use boo_plugin::style::{Radius, Space, Type};
use boo_plugin::Theme;
use eframe::egui::{self, pos2, vec2, Pos2, Rect, Stroke};

use super::sidebar_column::{self, Placed};

/// A band's width.
pub const BAND: f32 = 40.0;

/// A band: along the left window edge or the right, and whether it opens
/// the aside (across from the sidebar) or tucks the panel back in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EdgeDrop {
    pub left: bool,
    pub aside: bool,
}

/// Where a dragged panel goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tuck {
    /// Back in the switcher, on the column's main card.
    Main,
    /// Back in the switcher, on the sidebar's band.
    Back,
    /// Into the aside at a slot, or last.
    Aside(Option<usize>),
}

impl Tuck {
    /// Whether the panel goes back into the switcher.
    pub fn tucks(self) -> bool {
        matches!(self, Tuck::Main | Tuck::Back)
    }
}

/// The window edges, as the app published them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edges {
    pass: u64,
    /// The window under its toolbar: the bands never cover the traffic
    /// lights.
    pub area: Rect,
    /// The sidebar docks at the left edge (else the right); the aside sits
    /// across from it.
    pub sidebar_left: bool,
    /// The sidebar docks between panes: no edge is its own.
    pub between: bool,
}

impl Edges {
    pub fn new(area: Rect, sidebar_left: bool, between: bool) -> Self {
        Self { pass: 0, area, sidebar_left, between }
    }

    /// Each band and its drop. `main_shown`: the column shows its main
    /// card, which takes the drop on the sidebar's edge. `aside_shown`: the
    /// aside's own slots take the drop on its edge.
    pub fn bands(&self, main_shown: bool, aside_shown: bool) -> Vec<(Rect, EdgeDrop)> {
        let band = BAND.min(self.area.width() / 4.0);
        [true, false]
            .into_iter()
            .filter_map(|left| {
                let aside = left != self.sidebar_left;
                if (aside && aside_shown) || (!aside && main_shown && !self.between) {
                    return None;
                }
                let x = if left {
                    self.area.left()..=self.area.left() + band
                } else {
                    self.area.right() - band..=self.area.right()
                };
                Some((Rect::from_x_y_ranges(x, self.area.y_range()), EdgeDrop { left, aside }))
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

/// What a panel being dragged may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mover {
    /// It may go back into the switcher (a plugin's main panel).
    pub tucks: bool,
    /// The main card takes it (not the main panel's own drag).
    pub main: bool,
}

impl Mover {
    /// A panel `id` dragged: only a plugin's main panel has a switcher tab.
    pub fn of(id: &str, main: bool) -> Self {
        Self { tucks: !id.contains('/') && id != WORKSPACES, main }
    }
}

/// Where a drop at `pointer` goes: a slot of the shown `aside`, the main
/// card, or a band.
pub fn tuck_at(edges: &Edges, placed: &[Placed], aside: Option<&Aside>, mover: Mover, pointer: Pos2) -> Option<Tuck> {
    if let Some(aside) = aside.filter(|a| a.rect.contains(pointer)) {
        return Some(Tuck::Aside(Some(aside.slot_at(pointer.y))));
    }
    let zone = main_zone(placed);
    if mover.tucks && mover.main && zone.is_some_and(|z| z.contains(pointer)) {
        return Some(Tuck::Main);
    }
    let (_, drop) = edges.bands(zone.is_some(), aside.is_some()).into_iter().find(|(r, _)| r.contains(pointer))?;
    match drop.aside {
        true => Some(Tuck::Aside(None)),
        false => mover.tucks.then_some(Tuck::Back),
    }
}

fn published_id() -> egui::Id {
    egui::Id::unique("boo.sidebar.edges")
}

/// Records the window under its toolbar and where the sidebar docks.
pub fn publish(ctx: &egui::Context, area: Rect, sidebar_left: bool, between: bool) {
    let edges = Edges { pass: ctx.cumulative_pass_nr(), area, sidebar_left, between };
    ctx.data_mut(|data| data.insert_temp(published_id(), edges));
}

/// The bands published this frame or the last.
pub fn published(ctx: &egui::Context) -> Option<Edges> {
    ctx.data(|data| data.get_temp::<Edges>(published_id())).filter(|e| e.pass + 2 > ctx.cumulative_pass_nr())
}

/// The aside as drawn: its rect and islands (`index` their place in it).
#[derive(Clone, Debug, PartialEq)]
pub struct Aside {
    pass: u64,
    pub rect: Rect,
    pub placed: Vec<Placed>,
}

impl Aside {
    /// The slot a drop at height `y` lands in.
    pub fn slot_at(&self, y: f32) -> usize {
        sidebar_column::slot_at(&self.placed, y, self.placed.len())
    }
}

fn aside_id() -> egui::Id {
    egui::Id::unique("boo.sidebar.aside")
}

/// Records the aside drawn this frame.
pub fn publish_aside(ctx: &egui::Context, rect: Rect, placed: &[Placed]) {
    let aside = Aside { pass: ctx.cumulative_pass_nr(), rect, placed: placed.to_vec() };
    ctx.data_mut(|data| data.insert_temp(aside_id(), aside));
}

/// The aside drawn this frame or the last, none when it did not draw.
pub fn published_aside(ctx: &egui::Context) -> Option<Aside> {
    ctx.data(|data| data.get_temp::<Aside>(aside_id())).filter(|a| a.pass + 2 > ctx.cumulative_pass_nr())
}

/// The column's entries as drawn last, none when it did not draw.
fn placed(ctx: &egui::Context) -> Vec<Placed> {
    sidebar_column::published(ctx).map(|c| c.placed).unwrap_or_default()
}

/// Where a drop at `pointer` goes, by what was published.
pub fn target(ctx: &egui::Context, mover: Mover, pointer: Pos2) -> Option<Tuck> {
    tuck_at(&published(ctx)?, &placed(ctx), published_aside(ctx).as_ref(), mover, pointer)
}

/// Paints every place the panel can go: each band and the main card faint,
/// the one under `pointer` strong and named; over the aside, a line at the
/// slot it lands in.
pub fn paint(ctx: &egui::Context, theme: &Theme, mover: Mover, pointer: Option<Pos2>) {
    let Some(edges) = published(ctx) else { return };
    let placed = placed(ctx);
    let aside = published_aside(ctx);
    let hot = pointer.and_then(|p| tuck_at(&edges, &placed, aside.as_ref(), mover, p));
    let painter =
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.sidebar.edges.paint")));
    let zone = main_zone(&placed);
    if let Some(zone) = zone.filter(|_| mover.main && mover.tucks) {
        paint_zone(&painter, theme, zone.shrink(Space::XS), hot == Some(Tuck::Main), "Show in Sidebar", None);
    }
    for (band, drop) in edges.bands(zone.is_some(), aside.is_some()) {
        if !drop.aside && !mover.tucks {
            continue;
        }
        let (name, tuck) =
            if drop.aside { ("Keep on This Side", Tuck::Aside(None)) } else { ("Back to Sidebar", Tuck::Back) };
        paint_zone(&painter, theme, band.shrink(Space::XS), hot == Some(tuck), name, Some(drop.left));
    }
    if let (Some(aside), Some(Tuck::Aside(Some(slot)))) = (&aside, hot) {
        let gap = super::islands::Metrics::default().gap;
        if let Some(y) = sidebar_column::slot_y(&aside.placed, slot, gap) {
            painter.hline(aside.rect.x_range().shrink(Space::SM), y, Stroke::new(2.0, theme.accent));
        }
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

    const PLUGIN: Mover = Mover { tucks: true, main: true };

    #[test]
    fn the_sidebars_edge_has_a_band_only_without_a_main_card() {
        let edges = Edges::new(area(), true, false);
        let bands = edges.bands(true, false);
        assert_eq!(bands.len(), 1);
        assert_eq!(bands[0].1, EdgeDrop { left: false, aside: true });
        assert_eq!(bands[0].0.right(), 1000.0);
        let bands = edges.bands(false, false);
        assert_eq!(bands[0].1, EdgeDrop { left: true, aside: false });
        assert_eq!(bands[0].0.top(), 40.0, "under the toolbar");
    }

    #[test]
    fn the_far_edge_opens_the_aside_and_never_moves_the_sidebar() {
        let edges = Edges::new(area(), true, false);
        let placed = main_card();
        assert_eq!(tuck_at(&edges, &placed, None, PLUGIN, pos2(990.0, 250.0)), Some(Tuck::Aside(None)));
        // An island of a plugin has no switcher tab, but takes the aside.
        let island = Mover::of("git/branches", true);
        assert_eq!(tuck_at(&edges, &placed, None, island, pos2(990.0, 250.0)), Some(Tuck::Aside(None)));
        assert_eq!(tuck_at(&edges, &placed, None, island, pos2(100.0, 250.0)), None);
    }

    #[test]
    fn a_shown_aside_takes_drops_at_its_slots() {
        let edges = Edges::new(area(), true, false);
        let card = |index, top: f32| Placed {
            index,
            id: format!("p{index}"),
            rect: Rect::from_min_max(pos2(760.0, top), pos2(992.0, top + 200.0)),
        };
        let aside = Aside {
            pass: 0,
            rect: Rect::from_min_max(pos2(760.0, 48.0), pos2(992.0, 792.0)),
            placed: vec![card(0, 48.0), card(1, 256.0)],
        };
        let at = |y| tuck_at(&edges, &[], Some(&aside), PLUGIN, pos2(900.0, y));
        assert_eq!(at(60.0), Some(Tuck::Aside(Some(0))));
        assert_eq!(at(300.0), Some(Tuck::Aside(Some(1))));
        assert_eq!(at(700.0), Some(Tuck::Aside(Some(2))));
        // Its own edge has no band left: the aside's slots take it.
        assert!(edges.bands(false, true).iter().all(|(_, drop)| !drop.aside));
    }

    #[test]
    fn the_main_cards_middle_tucks_its_edges_stay_slots() {
        let edges = Edges::new(area(), true, false);
        let placed = main_card();
        assert_eq!(tuck_at(&edges, &placed, None, PLUGIN, pos2(100.0, 250.0)), Some(Tuck::Main));
        assert_eq!(tuck_at(&edges, &placed, None, PLUGIN, pos2(100.0, 60.0)), None, "top quarter");
        let own = Mover { tucks: true, main: false };
        assert_eq!(tuck_at(&edges, &placed, None, own, pos2(100.0, 250.0)), None, "the main panel's own drag");
        assert_eq!(tuck_at(&edges, &placed, None, PLUGIN, pos2(500.0, 250.0)), None);
        assert_eq!(tuck_at(&edges, &placed, None, PLUGIN, pos2(990.0, 20.0)), None, "over the toolbar");
    }
}
