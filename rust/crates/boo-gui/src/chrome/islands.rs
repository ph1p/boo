//! The island design as data. Every major region of the window (header,
//! workspace strip, sidebar, panes, status bar) is a rectangle carved off the
//! window in list order, with the gaps Swift Boo's `IslandMetrics` gives it.
//! Some regions paint a rounded card ("island") on the window backdrop; the
//! header, the side workspace strip and the status bar are bare strips.
//!
//! [`IslandLayout`] is plain serializable data: rearranging the window (the
//! sidebar on the right, the status bar on top, the workspaces in a side
//! strip) is a change to that data, never to code. [`resolve`] turns it into
//! rects and [`paint_island`] draws a card.

use boo_app::themes::chrome::metrics as m;
use boo_core::settings::WorkspacesSlot;
use eframe::egui::{pos2, Color32, CornerRadius, Painter, Rect, Stroke, StrokeKind};
use serde::{Deserialize, Serialize};

use super::Tokens;

/// The window as an ordered list of regions. Regions are carved off the
/// window in list order; the one `fill` region (the panes) takes what is left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IslandLayout {
    pub regions: Vec<Region>,
}

/// One region of the window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Region {
    /// A stable name: `header`, `workspaces`, `sidebar`, `panes`, `status`.
    pub id: String,
    /// The parts that may draw it, by `Part::id`; the first one present in
    /// the chrome wins. Empty for the panes.
    #[serde(default)]
    pub parts: Vec<String>,
    pub edge: Edge,
    #[serde(default)]
    pub size: Size,
    #[serde(default = "yes")]
    pub visible: bool,
    /// Space between the region and the window edge it is carved from; none
    /// when a region before it was carved from that edge (its `inner` gap is
    /// the space). For `fill`: on each edge nothing was carved from.
    #[serde(default)]
    pub outer: Spacing,
    /// Space between the region and what is left after it.
    #[serde(default)]
    pub inner: Spacing,
    /// Inset on both ends across the edge (a top bar's left and right).
    #[serde(default)]
    pub cross: Spacing,
    /// The card it paints; `None` for a bare strip. On the `fill` region it
    /// is the card of each pane.
    #[serde(default)]
    pub card: Option<Card>,
}

fn yes() -> bool {
    true
}

/// Which window edge a region is carved from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
    /// What is left after every other region (the panes).
    Fill,
}

/// A region's height (top, bottom) or width (left, right).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Size {
    /// The drawing part's `extent`.
    #[default]
    Part,
    /// A fixed size in points; a part whose `extent` is 0 still hides it.
    Fixed(f32),
}

/// A gap, by its `IslandMetrics` name so the numbers stay in one place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Spacing {
    #[default]
    None,
    Gap,
    BarGap,
    HeaderBottomGap,
    FooterTopGap,
    FooterBottomGap,
    Points(f32),
}

/// A rounded card on the window backdrop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub fill: Fill,
    pub border: Border,
    pub radius: Radius,
    /// The focused one strokes its edge with the focus ring (panes).
    #[serde(default)]
    pub focus: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fill {
    /// The chrome surface (`surfaceChrome`): the sidebar.
    Surface,
    /// The terminal background: panes.
    Pane,
    /// The bar color.
    Bar,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Border {
    /// `borderChrome`, blended over the chrome surface.
    Chrome,
    /// `borderPane`, blended over the terminal background.
    Pane,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Radius {
    /// Top-level islands.
    Outer,
    /// Islands nested in another (a pane inside a split).
    Inner,
    Control,
    None,
}

/// The island geometry in points. Defaults are Swift's `IslandMetrics`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub gap: f32,
    pub bar_gap: f32,
    pub header_bottom_gap: f32,
    pub footer_top_gap: f32,
    pub footer_bottom_gap: f32,
    pub radius: f32,
    pub inner_radius: f32,
    pub control_radius: f32,
    pub border_width: f32,
}

impl Default for Metrics {
    fn default() -> Self {
        Metrics {
            gap: m::GAP,
            bar_gap: m::BAR_GAP,
            header_bottom_gap: m::HEADER_BOTTOM_GAP,
            footer_top_gap: m::FOOTER_TOP_GAP,
            footer_bottom_gap: m::FOOTER_BOTTOM_GAP,
            radius: m::RADIUS,
            inner_radius: m::INNER_RADIUS,
            control_radius: m::CONTROL_RADIUS,
            border_width: m::BORDER_WIDTH,
        }
    }
}

impl Metrics {
    pub fn spacing(&self, spacing: Spacing) -> f32 {
        match spacing {
            Spacing::None => 0.0,
            Spacing::Gap => self.gap,
            Spacing::BarGap => self.bar_gap,
            Spacing::HeaderBottomGap => self.header_bottom_gap,
            Spacing::FooterTopGap => self.footer_top_gap,
            Spacing::FooterBottomGap => self.footer_bottom_gap,
            Spacing::Points(points) => points.max(0.0),
        }
    }

    pub fn radius(&self, radius: Radius) -> f32 {
        match radius {
            Radius::Outer => self.radius,
            Radius::Inner => self.inner_radius,
            Radius::Control => self.control_radius,
            Radius::None => 0.0,
        }
    }
}

/// Where the user put things: the settings the standard layout follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrangement {
    /// `workspacesSlot`: the title bar or a panel of the sidebar.
    pub slot: WorkspacesSlot,
    /// `sidebarPosition` is left.
    pub sidebar_left: bool,
    /// The status bar along the top instead of the bottom (no Swift setting).
    pub status_top: bool,
}

impl Default for Arrangement {
    fn default() -> Self {
        // The app passes the user's settings.
        Arrangement { slot: WorkspacesSlot::Titlebar, sidebar_left: false, status_top: false }
    }
}

/// Part ids the standard layout names.
pub mod part {
    pub const HEADER: &str = "header";
    pub const SIDEBAR: &str = "sidebar";
    pub const STATUS_BAR: &str = "status-bar";
}

impl IslandLayout {
    /// The window for `arrangement`: header, optional workspace rail,
    /// sidebar island, pane islands, status bar.
    pub fn standard(arrangement: Arrangement) -> Self {
        let strip = |id: &str, parts: &[&str], edge, size, outer, inner| Region {
            id: id.into(),
            parts: parts.iter().map(|p| p.to_string()).collect(),
            edge,
            size,
            visible: true,
            outer,
            inner,
            cross: Spacing::Gap,
            card: None,
        };
        let sidebar_edge = if arrangement.sidebar_left { Edge::Left } else { Edge::Right };
        // A compact strip: the workspace row, or the shown workspace's name.
        let header = strip(
            "header",
            &[part::HEADER],
            Edge::Top,
            Size::Fixed(m::COMPACT_TOOLBAR_HEIGHT),
            Spacing::BarGap,
            Spacing::HeaderBottomGap,
        );
        let status = if arrangement.status_top {
            // Under the header: the tight footer gaps mirrored.
            strip(
                "status",
                &[part::STATUS_BAR],
                Edge::Top,
                Size::Fixed(m::STATUS_BAR_HEIGHT),
                Spacing::BarGap,
                Spacing::HeaderBottomGap,
            )
        } else {
            strip(
                "status",
                &[part::STATUS_BAR],
                Edge::Bottom,
                Size::Fixed(m::STATUS_BAR_HEIGHT),
                Spacing::FooterBottomGap,
                Spacing::FooterTopGap,
            )
        };
        let mut regions = Vec::new();
        if arrangement.status_top {
            // The header stays at the very top, the status bar right under it.
            regions.push(header);
            regions.push(status);
        } else {
            regions.push(status);
            regions.push(header);
        }
        regions.push(Region {
            id: "sidebar".into(),
            parts: vec![part::SIDEBAR.into()],
            edge: sidebar_edge,
            size: Size::Part,
            visible: true,
            outer: Spacing::Gap,
            // The split divider between sidebar and panes is the gap.
            inner: Spacing::Gap,
            cross: Spacing::None,
            card: Some(Card { fill: Fill::Surface, border: Border::Chrome, radius: Radius::Outer, focus: false }),
        });
        regions.push(Region {
            id: "panes".into(),
            parts: Vec::new(),
            edge: Edge::Fill,
            size: Size::Part,
            visible: true,
            outer: Spacing::Gap,
            inner: Spacing::None,
            cross: Spacing::None,
            card: Some(Card { fill: Fill::Pane, border: Border::Pane, radius: Radius::Inner, focus: true }),
        });
        IslandLayout { regions }
    }

    /// The `fill` region (the panes), if any.
    pub fn fill(&self) -> Option<&Region> {
        self.regions.iter().find(|r| r.edge == Edge::Fill)
    }
}

impl Default for IslandLayout {
    fn default() -> Self {
        Self::standard(Arrangement::default())
    }
}

/// A region placed in the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    /// Index into [`IslandLayout::regions`].
    pub region: usize,
    pub rect: Rect,
}

/// What [`resolve`] computed: each shown region's rect, and the panes' rect.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    /// Carved regions in layout order (the `fill` region is not listed).
    pub placed: Vec<Placed>,
    /// The `fill` region's rect: where the panes go.
    pub fill: Rect,
}

impl Resolved {
    /// The rect of the region named `id`, if it shows.
    pub fn rect(&self, layout: &IslandLayout, id: &str) -> Option<Rect> {
        self.placed.iter().find(|p| layout.regions[p.region].id == id).map(|p| p.rect)
    }
}

/// Lays `layout` out in `window`. `extent(region)` gives the size of a region
/// sized by its part, or `None` (or 0) when no part draws it, which hides it.
/// A region with a fixed size is still hidden when `extent` says 0 or `None`,
/// unless it names no parts.
pub fn resolve(
    layout: &IslandLayout,
    window: Rect,
    metrics: &Metrics,
    extent: &dyn Fn(&Region) -> Option<f32>,
) -> Resolved {
    let mut rest = window;
    // Edges something was carved from: the panes need no gap of their own there.
    let (mut top, mut bottom, mut left, mut right) = (false, false, false, false);
    let mut placed = Vec::new();
    let mut fill_region = None;
    for (index, region) in layout.regions.iter().enumerate() {
        if !region.visible {
            continue;
        }
        if region.edge == Edge::Fill {
            fill_region.get_or_insert(region);
            continue;
        }
        let part = if region.parts.is_empty() { Some(f32::INFINITY) } else { extent(region) };
        let size = match (region.size, part) {
            (_, None) => continue,
            (_, Some(e)) if e <= 0.0 => continue,
            (Size::Part, Some(e)) if e.is_finite() => e,
            (Size::Part, Some(_)) => continue,
            (Size::Fixed(points), Some(_)) => points,
        };
        if size <= 0.0 {
            continue;
        }
        // A region already carved from this edge left its `inner` gap: the
        // `outer` gap is only against the window edge.
        let carved = match region.edge {
            Edge::Top => top,
            Edge::Bottom => bottom,
            Edge::Left => left,
            Edge::Right => right,
            Edge::Fill => true,
        };
        let outer = if carved { 0.0 } else { metrics.spacing(region.outer) };
        let inner = metrics.spacing(region.inner);
        let cross = metrics.spacing(region.cross);
        let rect = match region.edge {
            Edge::Top => {
                let y0 = (rest.top() + outer).min(rest.bottom());
                let y1 = (y0 + size).min(rest.bottom());
                rest.min.y = (y1 + inner).min(rest.bottom());
                top = true;
                span_x(rest, cross, y0, y1)
            }
            Edge::Bottom => {
                let y1 = (rest.bottom() - outer).max(rest.top());
                let y0 = (y1 - size).max(rest.top());
                rest.max.y = (y0 - inner).max(rest.top());
                bottom = true;
                span_x(rest, cross, y0, y1)
            }
            Edge::Left => {
                // A side region takes at most half the width.
                let width = size.min((rest.width() - outer) / 2.0).max(0.0);
                let x0 = (rest.left() + outer).min(rest.right());
                let x1 = (x0 + width).min(rest.right());
                rest.min.x = (x1 + inner).min(rest.right());
                left = true;
                span_y(rest, cross, x0, x1)
            }
            Edge::Right => {
                let width = size.min((rest.width() - outer) / 2.0).max(0.0);
                let x1 = (rest.right() - outer).max(rest.left());
                let x0 = (x1 - width).max(rest.left());
                rest.max.x = (x0 - inner).max(rest.left());
                right = true;
                span_y(rest, cross, x0, x1)
            }
            Edge::Fill => unreachable!(),
        };
        placed.push(Placed { region: index, rect });
    }
    let gap = fill_region.map_or(0.0, |r| metrics.spacing(r.outer));
    let pick = |carved: bool| if carved { 0.0 } else { gap };
    let mut fill = Rect::from_min_max(
        pos2(rest.left() + pick(left), rest.top() + pick(top)),
        pos2(rest.right() - pick(right), rest.bottom() - pick(bottom)),
    );
    fill.max.x = fill.max.x.max(fill.min.x);
    fill.max.y = fill.max.y.max(fill.min.y);
    Resolved { placed, fill }
}

/// A top or bottom band of `rest` from `y0` to `y1`, inset by `cross` on
/// both sides. `rest` already lost the band, but keeps its x range.
fn span_x(rest: Rect, cross: f32, y0: f32, y1: f32) -> Rect {
    let x0 = rest.left() + cross;
    Rect::from_min_max(pos2(x0, y0), pos2((rest.right() - cross).max(x0), y1))
}

/// A left or right band of `rest` from `x0` to `x1`, inset by `cross`.
fn span_y(rest: Rect, cross: f32, x0: f32, x1: f32) -> Rect {
    let y0 = rest.top() + cross;
    Rect::from_min_max(pos2(x0, y0), pos2(x1, (rest.bottom() - cross).max(y0)))
}

/// The focused pane's border width, in points.
const FOCUS_BORDER: f32 = boo_plugin::style::Size::FOCUS_RING;

/// How [`paint_island`] draws one card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IslandStyle {
    pub fill: Color32,
    pub border: Stroke,
    pub radius: f32,
}

impl IslandStyle {
    /// `card` in `tokens`' colors; `focused` takes the focus border.
    pub fn of(card: &Card, tokens: &Tokens, metrics: &Metrics, focused: bool) -> Self {
        let fill = match card.fill {
            Fill::Surface => tokens.surface,
            Fill::Pane => tokens.pane,
            Fill::Bar => tokens.bar,
            Fill::None => Color32::TRANSPARENT,
        };
        let border = match card.border {
            // Heavier and stronger than any other edge: at the border's own
            // weight and the faint `focus_border`, the focused pane is hard
            // to tell from the rest.
            _ if focused && card.focus => Stroke::new(FOCUS_BORDER, tokens.focus_ring),
            Border::Chrome => Stroke::new(metrics.border_width, tokens.border),
            Border::Pane => Stroke::new(metrics.border_width, tokens.border_pane),
            Border::None => Stroke::new(metrics.border_width, Color32::TRANSPARENT),
        };
        IslandStyle { fill, border, radius: metrics.radius(card.radius) }
    }

    /// Only the fill: paint it before the content.
    pub fn fill_only(self) -> Self {
        IslandStyle { border: Stroke::NONE, ..self }
    }

    /// Only the edge: paint it over the content.
    pub fn border_only(self) -> Self {
        IslandStyle { fill: Color32::TRANSPARENT, ..self }
    }
}

/// Paints a rounded card: its fill, then its hairline inside the edge.
pub fn paint_island(painter: &Painter, rect: Rect, style: &IslandStyle) {
    let radius = CornerRadius::from(style.radius);
    if style.fill != Color32::TRANSPARENT {
        painter.rect_filled(rect, radius, style.fill);
    }
    if style.border.width > 0.0 && style.border.color != Color32::TRANSPARENT {
        painter.rect_stroke(rect, radius, style.border, StrokeKind::Inside);
    }
}

/// Rounds only the top corners (a tab strip at the top of a pane island).
pub fn top_corners(radius: f32) -> CornerRadius {
    let r = radius.round().clamp(0.0, 255.0) as u8;
    CornerRadius { nw: r, ne: r, sw: 0, se: 0 }
}

/// Rounds only the left corners (a vertical tab list on a pane's left).
pub fn left_corners(radius: f32) -> CornerRadius {
    let r = radius.round().clamp(0.0, 255.0) as u8;
    CornerRadius { nw: r, ne: 0, sw: r, se: 0 }
}

#[cfg(test)]
mod tests;
