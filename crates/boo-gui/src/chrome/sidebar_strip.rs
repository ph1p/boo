//! The sidebar's panel strip: drag a panel icon to reorder the strip, and
//! right-click one to open it as an island or hide it from the strip.
//!
//! The order is the `sidebarPluginOrder` setting and hiding writes
//! `sidebarHiddenPanels`: the plugin stays on, only its cell goes. The
//! strip's "…" menu shows a hidden panel again. The plugin host draws the
//! cells and calls in here.

use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{Icon, Radius};
use eframe::egui::{self, Color32, Rect, Stroke};

use super::drag::{paint_ghost, DragController, Step};
use crate::core::GuiCore;

/// What the strip menu of one panel picked, by plugin id.
#[derive(Clone, Debug, PartialEq)]
pub enum StripChoice {
    /// Show the panel as a tab of its own in a new split (an "island").
    Island(String),
    /// Keep the panel open as an island of the sidebar column.
    Pin(String),
    /// Leave the panel out of the strip; its plugin stays on.
    Hide(String),
}

/// The drag of one strip icon, by plugin id.
pub fn drag() -> DragController<String> {
    DragController::new("sidebar-tab")
}

fn menu_owner() -> egui::Id {
    egui::Id::unique("boo.sidebar.tab_menu")
}

/// Sorts `tabs` by the saved order. Tabs the order does not list keep their
/// own order, after the listed ones.
pub fn sort_by_saved<T>(tabs: &mut [T], id: impl Fn(&T) -> &str, saved: &[String]) {
    tabs.sort_by_key(|tab| saved.iter().position(|s| s == id(tab)).unwrap_or(usize::MAX));
}

/// `order` with `from` moved to sit before position `before` (`order.len()`
/// is the end). `None` when it would not move or `from` is not listed.
pub fn reorder(order: &[String], from: &str, before: usize) -> Option<Vec<String>> {
    let at = order.iter().position(|id| id == from)?;
    let before = before.min(order.len());
    if before == at || before == at + 1 {
        return None;
    }
    let mut next = order.to_vec();
    let id = next.remove(at);
    next.insert(if before > at { before - 1 } else { before }, id);
    Some(next)
}

/// The tab index a drop at `at` (x, or y for a `vertical` rail) lands
/// before, given the drawn `cells` (tab index and rect, in order): before
/// the first cell whose centre is past `at`, else after the last one.
pub fn insertion(cells: &[(usize, Rect)], at: f32, vertical: bool) -> usize {
    let along = |rect: &Rect| if vertical { rect.center().y } else { rect.center().x };
    cells
        .iter()
        .find(|(_, rect)| at < along(rect))
        .map_or_else(|| cells.last().map_or(0, |&(index, _)| index + 1), |&(index, _)| index)
}

/// The x (y for a `vertical` rail) of the drop indicator for a drop
/// before tab `before`.
fn indicator_x(cells: &[(usize, Rect)], before: usize, vertical: bool) -> Option<f32> {
    let edges = |rect: &Rect| if vertical { (rect.top(), rect.bottom()) } else { (rect.left(), rect.right()) };
    cells
        .iter()
        .find(|(index, _)| *index == before)
        .map(|(_, rect)| edges(rect).0)
        .or_else(|| cells.last().map(|(_, rect)| edges(rect).1))
}

/// Opens the hide menu when `response` (the tab `id`, named `name`) was
/// right-clicked.
pub fn context_menu(ctx: &egui::Context, response: &egui::Response, id: &str, name: &str) {
    if !response.secondary_clicked() {
        return;
    }
    let mut menu = ActionMenu::new();
    menu.add(MenuItem::new("", "Open as Island").icon(Icon::Columns2), StripChoice::Island(id.to_string()));
    menu.add(MenuItem::new("", "Keep in Sidebar").icon(Icon::Pin), StripChoice::Pin(id.to_string()));
    menu.add(MenuItem::new("", format!("Hide {name}")).icon(Icon::EyeOff), StripChoice::Hide(id.to_string()));
    menu.show(ctx, menu_owner());
}

/// Applies a hide picked in the strip menu; an island pick is returned for
/// the host, which knows the panel's name and icon.
pub fn take_choice(ctx: &egui::Context, core: &GuiCore) -> Option<String> {
    match ActionMenu::<StripChoice>::take(ctx, menu_owner())? {
        StripChoice::Hide(id) => {
            core.write_settings(|s| s.set_sidebar_panel_hidden(&id, true));
            None
        }
        StripChoice::Pin(id) => {
            core.edit_sidebar_layout(|layout| {
                layout.insert(&id, None);
            });
            None
        }
        StripChoice::Island(id) => Some(id),
    }
}

/// The tab being dragged, while it drags.
pub fn dragging(ctx: &egui::Context) -> Option<String> {
    drag().dragging(ctx)
}

/// Advances the drag after the cells drew: the indicator and ghost while it
/// drags, the new order saved on a drop inside `strip` (a column when
/// `vertical`). `order` is every tab's id as listed, `cells` the ones drawn;
/// `icon` paints a tab's icon; off the strip, `away` paints the ghost
/// under the pointer instead, or answers false to keep the icon. A drop
/// elsewhere is returned, with where.
#[allow(clippy::too_many_arguments)]
pub fn finish(
    ctx: &egui::Context,
    core: &GuiCore,
    strip: Rect,
    vertical: bool,
    order: &[String],
    cells: &[(usize, Rect)],
    accent: Color32,
    icon: impl Fn(&egui::Painter, Rect, &str),
    away: impl Fn(egui::Pos2, &str) -> bool,
) -> Option<(String, egui::Pos2)> {
    let drag = drag();
    let reach = if vertical { egui::vec2(strip.width() / 2.0, 0.0) } else { egui::vec2(0.0, strip.height() / 2.0) };
    let over = |pointer: egui::Pos2| strip.expand2(reach).contains(pointer);
    let along = |pointer: egui::Pos2| if vertical { pointer.y } else { pointer.x };
    match drag.update(ctx) {
        Step::Idle => {}
        Step::Dragging { payload, pointer, ghost } => {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            if over(pointer) {
                let before = insertion(cells, along(pointer), vertical);
                let moves = reorder(order, &payload, before).is_some();
                if let (true, Some(at)) = (moves, indicator_x(cells, before, vertical)) {
                    let painter = ctx.layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::unique("boo.sidebar.drop"),
                    ));
                    let stroke = Stroke::new(2.0, accent);
                    if vertical {
                        painter.hline(strip.x_range().shrink(4.0), at, stroke);
                    } else {
                        painter.vline(at, strip.y_range().shrink(4.0), stroke);
                    }
                }
            }
            // Off the strip `away` may show it as a small window instead.
            if over(pointer) || !away(pointer, &payload) {
                paint_ghost(ctx, "sidebar-tab", ghost, Radius::CONTROL, |p| icon(p, ghost, &payload));
            }
            ctx.request_repaint();
        }
        Step::Returning { payload, ghost } => {
            paint_ghost(ctx, "sidebar-tab", ghost, Radius::CONTROL, |p| icon(p, ghost, &payload));
            ctx.request_repaint();
        }
        Step::Dropped { payload, pointer } => {
            if !over(pointer) {
                return Some((payload, pointer));
            }
            if let Some(next) = reorder(order, &payload, insertion(cells, along(pointer), vertical)) {
                core.write_settings(|s| s.set_sidebar_tab_order(&next));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn moving_forward_lands_before_the_target() {
        assert_eq!(reorder(&ids(&["a", "b", "c", "d"]), "a", 3), Some(ids(&["b", "c", "a", "d"])));
        assert_eq!(reorder(&ids(&["a", "b", "c"]), "a", 3), Some(ids(&["b", "c", "a"])));
    }

    #[test]
    fn moving_back_lands_before_the_target() {
        assert_eq!(reorder(&ids(&["a", "b", "c", "d"]), "d", 1), Some(ids(&["a", "d", "b", "c"])));
        assert_eq!(reorder(&ids(&["a", "b", "c"]), "c", 0), Some(ids(&["c", "a", "b"])));
    }

    #[test]
    fn dropping_in_place_or_unknown_changes_nothing() {
        let order = ids(&["a", "b", "c"]);
        assert_eq!(reorder(&order, "b", 1), None);
        assert_eq!(reorder(&order, "b", 2), None);
        assert_eq!(reorder(&order, "x", 0), None);
    }

    #[test]
    fn saved_order_leads_and_unlisted_follow_in_place() {
        let mut tabs = ids(&["a", "b", "c", "d"]);
        sort_by_saved(&mut tabs, |t| t.as_str(), &ids(&["c", "gone", "a"]));
        assert_eq!(tabs, ids(&["c", "a", "b", "d"]));
        sort_by_saved(&mut tabs, |t| t.as_str(), &[]);
        assert_eq!(tabs, ids(&["c", "a", "b", "d"]));
    }

    #[test]
    fn a_drop_lands_by_cell_centre() {
        let cell = |i: usize| (i, Rect::from_min_size(pos2(i as f32 * 30.0, 0.0), vec2(30.0, 30.0)));
        let cells = [cell(0), cell(1), cell(2)];
        assert_eq!(insertion(&cells, 5.0, false), 0);
        assert_eq!(insertion(&cells, 20.0, false), 1);
        assert_eq!(insertion(&cells, 200.0, false), 3);
        assert_eq!(indicator_x(&cells, 1, false), Some(30.0));
        assert_eq!(indicator_x(&cells, 3, false), Some(90.0));
        assert_eq!(insertion(&cells, 40.0, true), 3, "every centre is at y 15");
        assert_eq!(indicator_x(&cells, 0, true), Some(0.0));
    }
}
