//! Where the sidebar column's islands go: the plugin switcher, the main
//! panel it switches, and the islands kept open beside them
//! ([`SidebarLayout`]). Pure geometry; the plugin host draws into it.

use boo_core::sidebar_layout::{self, SidebarLayout, SwitcherPlace, MAIN, SWITCHER};
use eframe::egui::{self, pos2, Pos2, Rect};

/// One entry of the column as laid out: its stack index, id and card.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub index: usize,
    pub id: String,
    pub rect: Rect,
}

/// The switcher rail beside the column (`Left`/`Right`), and the column.
pub fn split_rail(rect: Rect, place: SwitcherPlace, rail: f32, gap: f32) -> (Option<Rect>, Rect) {
    let width = rail.min(rect.width());
    match place {
        SwitcherPlace::Left => {
            let r = Rect::from_min_max(rect.min, pos2(rect.left() + width, rect.bottom()));
            (Some(r), Rect::from_min_max(pos2((r.right() + gap).min(rect.right()), rect.top()), rect.max))
        }
        SwitcherPlace::Right => {
            let r = Rect::from_min_max(pos2(rect.right() - width, rect.top()), rect.max);
            (Some(r), Rect::from_min_max(rect.min, pos2((r.left() - gap).max(rect.left()), rect.bottom())))
        }
        SwitcherPlace::Stack | SwitcherPlace::Toolbar => (None, rect),
    }
}

/// Stacks `entries` (stack index and id) top to bottom in `rect`: the
/// switcher `strip` tall, each island its height, the main panel the rest.
pub fn lay_out(layout: &SidebarLayout, entries: &[(usize, &str)], rect: Rect, strip: f32, gap: f32) -> Vec<Placed> {
    let ids: Vec<&str> = entries.iter().map(|(_, id)| *id).collect();
    let heights = sidebar_layout::heights(layout, &ids, f64::from(rect.height()), f64::from(strip), f64::from(gap));
    let mut y = rect.top();
    entries
        .iter()
        .zip(heights)
        .map(|(&(index, id), height)| {
            let top = y;
            y = (top + height as f32).min(rect.bottom());
            let placed = Placed { index, id: id.to_string(), rect: Rect::from_x_y_ranges(rect.x_range(), top..=y) };
            y += gap;
            placed
        })
        .collect()
}

/// The stack slot a drop at `y` lands in: before the first entry whose
/// middle is below `y`, else after the last one. `stack_len` is the whole
/// stack's length (entries not drawn included).
pub fn slot_at(placed: &[Placed], y: f32, stack_len: usize) -> usize {
    placed.iter().find(|p| y < p.rect.center().y).map_or(stack_len, |p| p.index)
}

/// The y of the drop line for a drop in `slot`: the gap above that entry,
/// or under the last one.
pub fn slot_y(placed: &[Placed], slot: usize, gap: f32) -> Option<f32> {
    placed
        .iter()
        .find(|p| p.index >= slot)
        .map(|p| p.rect.top() - gap / 2.0)
        .or_else(|| placed.last().map(|p| p.rect.bottom() + gap / 2.0))
}

/// The drop zones of a dragged switcher over the sidebar `rect` (rail
/// included), each `card` deep: the toolbar band above it (right of
/// `lead`, clear of the traffic lights), a band down each side, and the
/// column's top and bottom. A column with no panel or
/// island has no top or bottom: the switcher cannot stack alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwitcherZones {
    pub toolbar: Rect,
    pub left: Rect,
    pub right: Rect,
    pub top: Option<Rect>,
    pub bottom: Option<Rect>,
}

impl SwitcherZones {
    pub fn new(rect: Rect, placed: &[Placed], card: f32, lead: f32) -> Self {
        let card = card.min(rect.width() / 3.0).min(rect.height() / 3.0);
        let toolbar_left = rect.left().max(lead).min(rect.right() - card);
        let toolbar = Rect::from_x_y_ranges(toolbar_left..=rect.right(), rect.top() - card..=rect.top());
        let left = Rect::from_x_y_ranges(rect.left()..=rect.left() + card, rect.y_range());
        let right = Rect::from_x_y_ranges(rect.right() - card..=rect.right(), rect.y_range());
        let inner = left.right()..=right.left();
        let stacks = placed.iter().any(|p| p.id != SWITCHER);
        let top = stacks.then(|| Rect::from_x_y_ranges(inner.clone(), rect.top()..=rect.top() + card));
        let bottom = stacks.then(|| Rect::from_x_y_ranges(inner, rect.bottom() - card..=rect.bottom()));
        Self { toolbar, left, right, top, bottom }
    }
}

/// Where a switcher dropped at `pointer` goes among `zones`: the toolbar,
/// a rail, or the top, bottom or a slot between of the stack. `None` (it
/// snaps back) elsewhere, and over a column it cannot stack in.
pub fn switcher_drop(
    zones: &SwitcherZones,
    placed: &[Placed],
    stack_len: usize,
    pointer: Pos2,
) -> Option<(SwitcherPlace, Option<usize>)> {
    if zones.toolbar.contains(pointer) {
        return Some((SwitcherPlace::Toolbar, None));
    }
    if zones.left.contains(pointer) {
        return Some((SwitcherPlace::Left, None));
    }
    if zones.right.contains(pointer) {
        return Some((SwitcherPlace::Right, None));
    }
    let (top, bottom) = (zones.top?, zones.bottom?);
    // Next to the switcher's own entry it stays put.
    let others: Vec<Placed> = placed.iter().filter(|p| p.id != SWITCHER).cloned().collect();
    if top.contains(pointer) {
        return Some((SwitcherPlace::Stack, Some(others.first().map_or(0, |p| p.index))));
    }
    if bottom.contains(pointer) {
        return Some((SwitcherPlace::Stack, Some(stack_len)));
    }
    let column = Rect::from_x_y_ranges(top.x_range(), top.top()..=bottom.bottom());
    column.contains(pointer).then(|| (SwitcherPlace::Stack, Some(slot_at(&others, pointer.y, stack_len))))
}

/// The resize between `above` and `below`: the island that takes the
/// change (the one that is not the main panel or switcher), and whether a
/// drag down grows it.
pub fn resized<'a>(above: &'a str, below: &'a str) -> Option<(&'a str, bool)> {
    if !sidebar_layout::is_fixed(above) {
        Some((above, true))
    } else if !sidebar_layout::is_fixed(below) {
        Some((below, false))
    } else {
        None
    }
}

/// Where the column drew, for drops other parts run (a pane tab let go
/// over the sidebar).
#[derive(Clone, Debug)]
pub struct Published {
    pass: u64,
    /// The whole sidebar, rail included.
    pub rect: Rect,
    pub placed: Vec<Placed>,
    /// The whole stack's length, entries not drawn included.
    pub stack_len: usize,
}

/// Each window publishes its own column: the context's data is shared by
/// all, and a drop must not land in another window's sidebar.
fn published_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("boo.sidebar.column").with(ctx.viewport_id())
}

/// Records the column drawn this frame: `rect` (rail included) and its
/// entries.
pub fn publish(ctx: &egui::Context, rect: Rect, placed: &[Placed], stack_len: usize) {
    let published = Published { pass: ctx.cumulative_pass_nr(), rect, placed: placed.to_vec(), stack_len };
    // The key first: `viewport_id` locks the context, which `data_mut` holds.
    let id = published_id(ctx);
    ctx.data_mut(|data| data.insert_temp(id, published));
}

/// The column drawn this frame or the last (a part drawn before it reads
/// the last frame's).
pub fn published(ctx: &egui::Context) -> Option<Published> {
    let id = published_id(ctx);
    ctx.data(|data| data.get_temp::<Published>(id)).filter(|p| p.pass + 2 > ctx.cumulative_pass_nr())
}

/// The stack slot a drop at `pointer` lands in, when it is over the column.
pub fn drop_slot(ctx: &egui::Context, pointer: Pos2) -> Option<usize> {
    let published = published(ctx).filter(|p| p.rect.contains(pointer))?;
    Some(slot_at(&published.placed, pointer.y, published.stack_len))
}

/// Whether the main panel shows: something is left to switch to.
pub fn shows_main(id: &str, has_selection: bool) -> bool {
    id != MAIN || has_selection
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    fn rect() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(240.0, 600.0))
    }

    #[test]
    fn a_rail_takes_its_side() {
        let (rail, column) = split_rail(rect(), SwitcherPlace::Left, 40.0, 8.0);
        assert_eq!(rail, Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(40.0, 600.0))));
        assert_eq!(column.left(), 48.0);
        let (rail, column) = split_rail(rect(), SwitcherPlace::Right, 40.0, 8.0);
        assert_eq!(rail.unwrap().left(), 200.0);
        assert_eq!(column.right(), 192.0);
        assert_eq!(split_rail(rect(), SwitcherPlace::Stack, 40.0, 8.0), (None, rect()));
    }

    #[test]
    fn entries_stack_with_gaps() {
        let mut layout = SidebarLayout::default();
        layout.insert("git", None);
        layout.set_height("git", 100.0);
        let placed = lay_out(&layout, &[(0, MAIN), (1, SWITCHER), (2, "git")], rect(), 40.0, 8.0);
        assert_eq!(placed[0].rect.height(), 600.0 - 16.0 - 40.0 - 100.0);
        assert_eq!(placed[1].rect.top(), placed[0].rect.bottom() + 8.0);
        assert_eq!(placed[2].rect.bottom(), 600.0);
    }

    #[test]
    fn drops_land_by_entry_middles() {
        let layout = SidebarLayout::default();
        let placed = lay_out(&layout, &[(0, MAIN), (1, SWITCHER)], rect(), 40.0, 8.0);
        assert_eq!(slot_at(&placed, 10.0, 2), 0);
        assert_eq!(slot_at(&placed, 500.0, 2), 1);
        assert_eq!(slot_at(&placed, 599.0, 2), 2);
        assert_eq!(slot_y(&placed, 1, 8.0), Some(placed[1].rect.top() - 4.0));
        assert_eq!(slot_y(&placed, 2, 8.0), Some(604.0));
    }

    #[test]
    fn the_switcher_drops_on_a_side_the_toolbar_or_the_stack() {
        let layout = SidebarLayout::default();
        let placed = lay_out(&layout, &[(0, MAIN), (1, SWITCHER)], rect(), 40.0, 8.0);
        let zones = SwitcherZones::new(rect(), &placed, 40.0, 0.0);
        let drop = |x: f32, y: f32| switcher_drop(&zones, &placed, 2, pos2(x, y));
        assert_eq!(drop(5.0, 300.0), Some((SwitcherPlace::Left, None)));
        assert_eq!(drop(235.0, 300.0), Some((SwitcherPlace::Right, None)));
        assert_eq!(drop(120.0, -10.0), Some((SwitcherPlace::Toolbar, None)));
        assert_eq!(drop(120.0, -60.0), None, "above the toolbar band");
        assert_eq!(drop(120.0, 10.0), Some((SwitcherPlace::Stack, Some(0))));
        assert_eq!(drop(120.0, 590.0), Some((SwitcherPlace::Stack, Some(2))));
        assert_eq!(drop(400.0, 300.0), None);
        // A column with only the switcher: the toolbar or a side, no stack.
        let alone = lay_out(&layout, &[(1, SWITCHER)], rect(), 40.0, 8.0);
        let zones = SwitcherZones::new(rect(), &alone, 40.0, 0.0);
        // Clear of the traffic lights: the toolbar band starts past them.
        let lit = SwitcherZones::new(rect(), &alone, 40.0, 78.0);
        assert_eq!(lit.toolbar.left(), 78.0);
        assert_eq!(switcher_drop(&lit, &alone, 2, pos2(30.0, -10.0)), None);
        assert_eq!((zones.top, zones.bottom), (None, None));
        assert_eq!(switcher_drop(&zones, &alone, 2, pos2(120.0, 300.0)), None);
        assert_eq!(switcher_drop(&zones, &alone, 2, pos2(5.0, 300.0)), Some((SwitcherPlace::Left, None)));
    }

    #[test]
    fn a_drop_over_the_published_column_lands_in_a_slot() {
        let ctx = egui::Context::default();
        assert_eq!(drop_slot(&ctx, pos2(120.0, 10.0)), None, "nothing published");
        let placed = lay_out(&SidebarLayout::default(), &[(0, MAIN), (1, SWITCHER)], rect(), 40.0, 8.0);
        publish(&ctx, rect(), &placed, 2);
        assert_eq!(drop_slot(&ctx, pos2(120.0, 10.0)), Some(0));
        assert_eq!(drop_slot(&ctx, pos2(120.0, 599.0)), Some(2));
        assert_eq!(drop_slot(&ctx, pos2(400.0, 10.0)), None, "outside the column");
    }

    #[test]
    fn a_resize_moves_the_island_not_the_panel() {
        assert_eq!(resized(MAIN, "git"), Some(("git", false)));
        assert_eq!(resized("git", SWITCHER), Some(("git", true)));
        assert_eq!(resized(MAIN, SWITCHER), None);
        assert!(!shows_main(MAIN, false));
        assert!(shows_main("git", false));
    }
}
