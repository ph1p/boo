//! Tabs as a list down the left (or right) of each pane, the vertical tab mode
//! (`tabOverflowMode` = Vertical). It speaks the horizontal strip's
//! language: rows are pills on the pane's own fill (the active one filled
//! and outlined), a group gets a header pill, and a "New Tab" row follows
//! the last tab (pinned to the bottom once the list runs out of room).

use boo_core::pane::Pane;
use boo_plugin::style::{paint_icon, Icon, IconSize, Motion, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Sense};

use super::key_hints::{self, Place};
use super::tab_bar::{
    action_tooltip, draw_chip, draw_tab, icon_button, pill_rect, strip_items, StripItem, TabBar, TabCell, GROUPS,
};
use super::{ChromeAction, Cx};
use crate::keys::Action;

/// The vertical tab list's measures.
#[derive(Clone, Copy, Debug)]
pub struct VerticalTabBar {
    /// Widest the column gets.
    pub width: f32,
    /// Largest share of the pane's width the column takes.
    pub max_fraction: f32,
    /// A tab's row, and the "New Tab" row.
    pub row_height: f32,
    /// A tab group's header row.
    pub header_height: f32,
    /// The list sits on the pane's right (`verticalTabSide` Right).
    pub right: bool,
}

impl Default for VerticalTabBar {
    fn default() -> Self {
        VerticalTabBar {
            width: 168.0,
            max_fraction: 0.4,
            row_height: Size::TAB,
            header_height: Size::ROW,
            right: false,
        }
    }
}

impl VerticalTabBar {
    /// The column's width in a pane `pane_width` wide.
    pub fn column_width(&self, pane_width: f32) -> f32 {
        self.width.min(pane_width * self.max_fraction).max(0.0)
    }
}

impl TabBar for VerticalTabBar {
    fn split(&self, pane: egui::Rect) -> (egui::Rect, egui::Rect) {
        let width = self.column_width(pane.width());
        if self.right {
            let left = pane.right() - width;
            let bar = egui::Rect::from_min_max(pos2(left, pane.top()), pane.max);
            let body = egui::Rect::from_min_max(pane.min, pos2(left, pane.bottom()));
            return (bar, body);
        }
        let right = pane.left() + width;
        let bar = egui::Rect::from_min_max(pane.min, pos2(right, pane.bottom()));
        let body = egui::Rect::from_min_max(pos2(right, pane.top()), pane.max);
        (bar, body)
    }

    fn show(&mut self, ui: &mut egui::Ui, bar: egui::Rect, pane: &Pane, focused: bool, cx: &Cx) -> Vec<ChromeAction> {
        let tokens = cx.tokens;
        crate::digits::mark(ui, bar, crate::digits::Level::Tabs);
        // No fill of its own: the list is part of the pane island. A
        // hairline parts it from the content beside it.
        let edge = if self.right { bar.left() + 0.5 } else { bar.right() - 0.5 };
        ui.painter().vline(edge, bar.y_range().shrink(1.0), egui::Stroke::new(1.0, tokens.border));
        let items = strip_items(pane, GROUPS);
        let top = bar.top() + Space::XS;
        let length: f32 = items
            .iter()
            .map(|item| match item {
                StripItem::Group(_) => self.header_height,
                StripItem::Tab(_) => self.row_height,
            })
            .sum();
        // The "New Tab" row follows the list, or sits at the bottom once the
        // list fills the column (which then cuts the list off above it).
        let new_tab_top = (top + length).min(bar.bottom() - Space::XS - self.row_height).max(top);
        let list_rect = if self.right {
            egui::Rect::from_min_max(pos2(bar.left() + 1.0, bar.top()), pos2(bar.right(), new_tab_top))
        } else {
            egui::Rect::from_min_max(bar.min, pos2(bar.right() - 1.0, new_tab_top))
        };
        let mut actions = Vec::new();
        let mut slots = Vec::new();
        // A list longer than its column scrolls: by wheel, by a tab dragged
        // near its ends, and to the active tab whenever that changes.
        let content = Space::XS + length;
        let active = pane.active_tab_index();
        let mut start = Space::XS;
        let mut span = None;
        for item in &items {
            let height = match *item {
                StripItem::Group(_) => self.header_height,
                StripItem::Tab(_) => self.row_height,
            };
            if matches!(*item, StripItem::Tab(index) if Some(index) == active) {
                span = Some((start, start + height));
            }
            start += height;
        }
        let scroll = scroll_list(ui, pane, list_rect, content, span);
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
        list.set_clip_rect(list_rect.intersect(ui.clip_rect()));
        // While a tab drags, rows slide apart to open its landing slot.
        #[cfg(feature = "tab-drag")]
        let slide = {
            let shown: Vec<(usize, boo_core::Id)> = items
                .iter()
                .filter_map(|item| match *item {
                    StripItem::Tab(index) => Some((index, pane.tabs()[index].id)),
                    StripItem::Group(_) => None,
                })
                .collect();
            super::tab_drag::offsets(ui.ctx(), pane.id, &shown, self.row_height)
        };
        #[cfg(not(feature = "tab-drag"))]
        let slide: Vec<f32> = Vec::new();
        let mut y = top - scroll;
        let mut tab = 0;
        for item in items {
            if y >= new_tab_top {
                break;
            }
            // Rows scrolled above the list are only measured.
            let height = match item {
                StripItem::Group(_) => self.header_height,
                StripItem::Tab(_) => self.row_height,
            };
            if y + height <= list_rect.top() {
                if let StripItem::Tab(index) = item {
                    slots.push((index, egui::Rect::from_min_size(pos2(bar.left(), y), vec2(bar.width(), height))));
                    tab += 1;
                }
                y += height;
                continue;
            }
            match item {
                StripItem::Group(id) => {
                    let Some(group) = pane.group(Some(id)) else { continue };
                    let rect = egui::Rect::from_min_size(pos2(bar.left(), y), vec2(bar.width(), self.header_height));
                    draw_chip(&mut list, rect, pane, group, true, cx, &mut actions);
                    y = rect.bottom();
                }
                StripItem::Tab(index) => {
                    let rect = egui::Rect::from_min_size(pos2(bar.left(), y), vec2(bar.width(), self.row_height));
                    let slid = rect.translate(vec2(0.0, slide.get(tab).copied().unwrap_or(0.0)));
                    tab += 1;
                    draw_tab(&mut list, TabCell { pane, index, rect: slid, focused, vertical: true }, cx, &mut actions);
                    slots.push((index, rect));
                    // A released tab slides back to its row.
                    super::tab_drag::home(ui.ctx(), pane.tabs()[index].id, slid);
                    if let (true, Some(place)) = (focused, pane.root_position(index)) {
                        let ctx = ui.ctx();
                        let visible = rect.intersect(list_rect);
                        let mac = cx.model.mac;
                        if let Some(digit) = key_hints::tab_digit(place, pane.root_count()) {
                            key_hints::register_action(ctx, visible, Action::SelectTab(digit), mac, Place::End);
                        }
                    }
                    y = rect.bottom();
                }
            }
        }

        // The "New Tab" row, with the pane's split buttons at its end: split
        // right (a vertical divider) and split down (a horizontal one). None
        // for a pane of plugin panels, which takes no tabs.
        if !pane.is_panel_pane() {
            let row = egui::Rect::from_min_size(pos2(bar.left(), new_tab_top), vec2(bar.width(), self.row_height));
            let mut pill = pill_rect(row, true);
            if focused {
                key_hints::register_action(ui.ctx(), pill, Action::NewTab, cx.model.mac, Place::End);
            }
            let button = Size::CONTROL_SM;
            let room = 2.0 * button + Space::XXS;
            let mut run = |action: Action| {
                actions.push(ChromeAction::FocusPane(pane.id));
                actions.push(ChromeAction::Run(action));
            };
            // Only when the column leaves the pill room for its label.
            if pill.width() - room >= 72.0 {
                let down = egui::Rect::from_center_size(
                    pos2(pill.right() - button / 2.0, pill.center().y),
                    vec2(button, button),
                );
                let right = down.translate(vec2(-(button + Space::XXS), 0.0));
                if focused {
                    let mac = cx.model.mac;
                    key_hints::register_action(ui.ctx(), right, Action::SplitRight, mac, Place::Bottom);
                    key_hints::register_action(ui.ctx(), down, Action::SplitDown, mac, Place::Bottom);
                }
                pill.max.x = right.left() - Space::XXS;
                if ui
                    .put(right, icon_button(Icon::Columns2, &action_tooltip("Split Right", Action::SplitRight)))
                    .clicked()
                {
                    run(Action::SplitRight);
                }
                if ui.put(down, icon_button(Icon::Rows2, &action_tooltip("Split Down", Action::SplitDown))).clicked() {
                    run(Action::SplitDown);
                }
            }
            if new_tab_row(ui, pill, pane, cx) {
                run(Action::NewTab);
            }
        }

        #[cfg(feature = "tab-drag")]
        super::tab_drag::record(ui.ctx(), pane, list_rect, slots, true);
        #[cfg(not(feature = "tab-drag"))]
        let _ = slots;
        actions
    }
}

/// The vertical list's scroll offset this frame, kept per pane and window:
/// the wheel over `view`, a tab dragged near its ends, and a reveal of the
/// active tab (its `active` span, in list points) whenever that tab changes.
fn scroll_list(ui: &egui::Ui, pane: &Pane, view: egui::Rect, content: f32, active: Option<(f32, f32)>) -> f32 {
    let ctx = ui.ctx();
    let id = egui::Id::unique(("boo.vertical_tabs.scroll", pane.id)).with(ctx.viewport_id());
    let (mut scroll, shown) = ctx.data(|d| d.get_temp::<(f32, Option<(f32, f32)>)>(id)).unwrap_or((0.0, None));
    if ui.rect_contains_pointer(view) {
        scroll -= ui.input(|i| i.smooth_scroll_delta.y);
    }
    #[cfg(feature = "tab-drag")]
    {
        scroll += super::tab_drag::autoscroll(ctx, view, true);
    }
    if let Some((start, end)) = active.filter(|span| Some(*span) != shown) {
        scroll = reveal(scroll, start, end, view.height());
    }
    let scroll = super::workspace_list::clamp_scroll(scroll, content, view.height());
    ctx.data_mut(|d| d.insert_temp(id, (scroll, active)));
    scroll
}

/// The smallest scroll from `offset` that shows `start..end` in `view` points.
fn reveal(offset: f32, start: f32, end: f32, view: f32) -> f32 {
    if start < offset {
        start
    } else if end > offset + view {
        (end - view).min(start)
    } else {
        offset
    }
}

/// The "New Tab" row: a bare pill, muted, filled on hover like an idle tab.
/// Returns whether it was clicked.
fn new_tab_row(ui: &mut egui::Ui, pill: egui::Rect, pane: &Pane, cx: &Cx) -> bool {
    let tokens = cx.tokens;
    let response = ui.interact(pill, egui::Id::unique(("vertical-new-tab", pane.id)), Sense::CLICK);
    let hover = ui.ctx().animate_bool_with_time(response.id, response.hovered(), Motion::secs(ui.ctx(), Motion::HOVER));
    let painter = ui.painter();
    if hover > 0.0 {
        painter.rect_filled(pill, Radius::CONTROL, tokens.tab_hover.gamma_multiply(hover));
    }
    let color = if response.hovered() { tokens.text } else { tokens.text_muted };
    let mid = pill.center().y;
    let icon = pos2(pill.left() + Space::MD + IconSize::INLINE / 2.0, mid);
    paint_icon(painter, icon, Icon::Plus, IconSize::INLINE, color);
    let galley = painter.layout_no_wrap("New Tab".into(), Type::Body.font(), color);
    let at =
        pos2(icon.x + IconSize::INLINE / 2.0 + Space::ICON_GAP, super::text::cap_top(&galley, Type::Body.size(), mid));
    painter.with_clip_rect(pill).galley(at, galley, color);
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_column_takes_at_most_168_or_two_fifths() {
        let bar = VerticalTabBar::default();
        assert_eq!(bar.column_width(1000.0), 168.0);
        assert_eq!(bar.column_width(300.0), 120.0);
    }

    #[test]
    fn split_puts_the_list_left_of_the_body() {
        let pane = egui::Rect::from_min_size(pos2(10.0, 20.0), vec2(1000.0, 500.0));
        let (bar, body) = VerticalTabBar::default().split(pane);
        assert_eq!(bar, egui::Rect::from_min_size(pos2(10.0, 20.0), vec2(168.0, 500.0)));
        assert_eq!(body, egui::Rect::from_min_max(pos2(178.0, 20.0), pane.max));
    }

    #[test]
    fn reveal_scrolls_only_as_far_as_the_row_needs() {
        assert_eq!(reveal(0.0, 10.0, 40.0, 100.0), 0.0);
        assert_eq!(reveal(0.0, 120.0, 150.0, 100.0), 50.0);
        assert_eq!(reveal(80.0, 20.0, 50.0, 100.0), 20.0);
        // A row taller than the view shows its top.
        assert_eq!(reveal(0.0, 30.0, 200.0, 100.0), 30.0);
    }

    #[test]
    fn split_on_the_right_puts_the_list_right_of_the_body() {
        let pane = egui::Rect::from_min_size(pos2(10.0, 20.0), vec2(1000.0, 500.0));
        let (bar, body) = VerticalTabBar { right: true, ..Default::default() }.split(pane);
        assert_eq!(bar, egui::Rect::from_min_max(pos2(842.0, 20.0), pane.max));
        assert_eq!(body, egui::Rect::from_min_max(pane.min, pos2(842.0, 520.0)));
    }
}
