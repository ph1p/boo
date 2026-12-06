//! The sidebar's panel strip: drag a panel icon to reorder the strip, and
//! right-click one to open it as an island or hide its plugin.
//!
//! The order is the `sidebarPluginOrder` setting and hiding writes the same
//! `disabledPluginIDs` the Settings plugins page does; turning a plugin back
//! on stays in Settings. The plugin host draws the cells and calls in here.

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
    /// Turn the panel's plugin off.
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

/// The tab index a drop at `x` lands before, given the drawn `cells` (tab
/// index and rect, left to right): before the first cell whose centre is
/// right of `x`, else after the last one.
pub fn insertion(cells: &[(usize, Rect)], x: f32) -> usize {
    cells
        .iter()
        .find(|(_, rect)| x < rect.center().x)
        .map_or_else(|| cells.last().map_or(0, |&(index, _)| index + 1), |&(index, _)| index)
}

/// The x of the drop indicator for a drop before tab `before`.
fn indicator_x(cells: &[(usize, Rect)], before: usize) -> Option<f32> {
    cells
        .iter()
        .find(|(index, _)| *index == before)
        .map(|(_, rect)| rect.left())
        .or_else(|| cells.last().map(|(_, rect)| rect.right()))
}

/// Opens the hide menu when `response` (the tab `id`, named `name`) was
/// right-clicked.
pub fn context_menu(ctx: &egui::Context, response: &egui::Response, id: &str, name: &str) {
    if !response.secondary_clicked() {
        return;
    }
    let mut menu = ActionMenu::new();
    menu.add(MenuItem::new("", "Open as Island").icon(Icon::Columns2), StripChoice::Island(id.to_string()));
    menu.add(MenuItem::new("", format!("Hide {name}")).icon(Icon::EyeOff), StripChoice::Hide(id.to_string()));
    menu.show(ctx, menu_owner());
}

/// Hides the plugin chosen in the menu. Call every frame.
/// Applies a hide picked in the strip menu; an island pick is returned for
/// the host, which knows the panel's name and icon.
pub fn take_choice(ctx: &egui::Context, core: &GuiCore) -> Option<String> {
    match ActionMenu::<StripChoice>::take(ctx, menu_owner())? {
        StripChoice::Hide(id) => {
            core.write_settings(|s| s.set_plugin_enabled(&id, false));
            None
        }
        StripChoice::Island(id) => Some(id),
    }
}

/// Advances the drag after the cells drew: the indicator and ghost while it
/// drags, the new order saved on a drop inside `strip`. `order` is every
/// tab's id as listed, `cells` the ones drawn; `icon` paints a tab's icon.
pub fn finish(
    ctx: &egui::Context,
    core: &GuiCore,
    strip: Rect,
    order: &[String],
    cells: &[(usize, Rect)],
    accent: Color32,
    icon: impl Fn(&egui::Painter, Rect, &str),
) {
    let drag = drag();
    let over = |pointer: egui::Pos2| strip.expand2(egui::vec2(0.0, strip.height())).contains(pointer);
    match drag.update(ctx) {
        Step::Idle => {}
        Step::Dragging { payload, pointer, ghost } => {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            if over(pointer) {
                let before = insertion(cells, pointer.x);
                let moves = reorder(order, &payload, before).is_some();
                if let (true, Some(x)) = (moves, indicator_x(cells, before)) {
                    let painter = ctx.layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::unique("boo.sidebar.drop"),
                    ));
                    painter.vline(x, strip.y_range().shrink(4.0), Stroke::new(2.0, accent));
                }
            }
            paint_ghost(ctx, "sidebar-tab", ghost, Radius::CONTROL, |p| icon(p, ghost, &payload));
            ctx.request_repaint();
        }
        Step::Returning { payload, ghost } => {
            paint_ghost(ctx, "sidebar-tab", ghost, Radius::CONTROL, |p| icon(p, ghost, &payload));
            ctx.request_repaint();
        }
        Step::Dropped { payload, pointer } => {
            if over(pointer) {
                if let Some(next) = reorder(order, &payload, insertion(cells, pointer.x)) {
                    core.write_settings(|s| s.set_sidebar_tab_order(&next));
                }
            }
        }
    }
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
        assert_eq!(insertion(&cells, 5.0), 0);
        assert_eq!(insertion(&cells, 20.0), 1);
        assert_eq!(insertion(&cells, 200.0), 3);
        assert_eq!(indicator_x(&cells, 1), Some(30.0));
        assert_eq!(indicator_x(&cells, 3), Some(90.0));
    }
}
