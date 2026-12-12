//! Moving the whole workspace list: a grip beside the list lifts it as a
//! panel that follows the pointer. While it floats, the places it can dock
//! light up: the title bar, the sidebar column and the panes. Dropping it on
//! the title bar or the column saves `workspacesSlot`; over a pane it opens
//! there as a panel card; anywhere else, or on Escape, it slides back. In the
//! column it lands in the slot under the pointer, so the same drag also
//! reorders it there.

use boo_core::settings::WorkspacesSlot;
use boo_core::sidebar_layout::WORKSPACES;
use boo_plugin::style::{Motion, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Align2, CursorIcon, Pos2, Rect, Sense, Stroke, StrokeKind};

use super::drag::{self, DragController, Step};
use super::islands::{part, Metrics};
use super::sidebar_column;
use super::text::drawable;
use super::workspace_menu::rgb;
use super::{ChromeAction, Cx};

/// The floating panel: as wide as a narrow sidebar, a row per workspace.
const PANEL_WIDTH: f32 = 200.0;
const PANEL_ROW: f32 = Size::ROW;
const PANEL_ROWS_MAX: usize = 8;
const DOT: f32 = 8.0;
/// Where the pointer holds the panel: on its top-left grip.
const PANEL_GRAB: egui::Vec2 = vec2(Space::LG, Space::MD);

fn controller() -> DragController<()> {
    DragController::new("workspaces.dock")
}

/// Whether the list is lifted now: its parts may dim their own copy.
pub fn lifted(ctx: &egui::Context) -> bool {
    controller().dragging(ctx).is_some()
}

/// A grip that moves the list. `handle` takes the press; the bar, if any,
/// is drawn at `bar`, running down when `vertical`, and fades in while the
/// pointer is near `near` or the list is lifted.
pub struct Grip {
    pub handle: Rect,
    pub bar: Option<Pos2>,
    pub vertical: bool,
    pub near: Rect,
    pub id: &'static str,
}

impl Grip {
    pub fn show(&self, ui: &egui::Ui, cx: &Cx, actions: &mut Vec<ChromeAction>) {
        let ctx = ui.ctx().clone();
        let response = ui.interact(self.handle, egui::Id::unique(("boo.workspaces.dock", self.id)), Sense::drag());
        let drag = controller();
        drag.arm(&response, ());
        let active = drag.dragged(&ctx).is_some();
        if response.hovered() && !active {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }
        let near = ctx.pointer_hover_pos().is_some_and(|p| self.near.contains(p) || self.handle.contains(p));
        let shown = ctx.animate_bool_with_time(response.id, near || active, Motion::secs(&ctx, Motion::HOVER));
        if let Some(bar) = self.bar.filter(|_| shown > 0.0) {
            let color = if active { cx.tokens.accent } else { cx.tokens.text_muted };
            let painter = ui.painter().with_clip_rect(self.handle.union(self.near));
            let length = if self.vertical { self.handle.height() * 0.5 } else { Size::CONTROL_SM };
            boo_plugin::ui::move_grip(&painter, bar, length, self.vertical, active, color.gamma_multiply(shown));
        }
        match drag.update(&ctx) {
            Step::Dragging { pointer, .. } => {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
                let zones = zones(&ctx, cx);
                let hot = target(&zones, pointer);
                paint_zones(&ctx, cx, &zones, hot);
                if hot == Some(WorkspacesSlot::Sidebar) {
                    paint_slot(&ctx, cx, pointer);
                }
                paint_panes(&ctx, cx, hot.is_none().then_some(pointer));
                paint_panel(&ctx, cx, Rect::from_min_size(pointer - PANEL_GRAB, panel_size(cx)));
            }
            Step::Returning { ghost, .. } => {
                let at = ghost.min + (self.handle.center() - ghost.center());
                paint_panel(&ctx, cx, Rect::from_min_size(at, panel_size(cx)));
            }
            Step::Dropped { pointer, .. } => {
                let zones = zones(&ctx, cx);
                let place = target(&zones, pointer);
                // Off every dock place, over a pane: a card of the panel
                // pane, or a pane of its own split off the one under it.
                if place.is_none() {
                    if let Some(landing) = super::panel_drop::published(&ctx).and_then(|p| p.landing(pointer)) {
                        let mut message =
                            serde_json::json!({ "panel": WORKSPACES, "pane_id": landing.pane.to_string() });
                        if let Some(edge) = landing.edge {
                            message["direction"] = serde_json::json!(edge.name());
                        }
                        cx.core.control("open_panel", message);
                        actions.push(ChromeAction::Refresh);
                    }
                }
                // Into the column first, at the slot the stack had as drawn:
                // the list joins it only once the slot says so.
                if place == Some(WorkspacesSlot::Sidebar) {
                    if let Some(slot) = sidebar_column::drop_slot(&ctx, pointer) {
                        cx.core.edit_sidebar_layout(|l| {
                            l.insert(WORKSPACES, Some(slot));
                        });
                        actions.push(ChromeAction::Refresh);
                    }
                }
                if let Some(slot) = place.filter(|slot| *slot != cx.model.workspaces_slot) {
                    cx.core.write_settings(|s| s.set_workspaces_slot(slot));
                    actions.push(ChromeAction::Refresh);
                }
            }
            Step::Idle => {}
        }
    }
}

fn panel_size(cx: &Cx) -> egui::Vec2 {
    let rows = cx.model.workspaces.len().clamp(1, PANEL_ROWS_MAX);
    vec2(PANEL_WIDTH, rows as f32 * PANEL_ROW + 2.0 * Space::XS)
}

/// Where the list can dock now, from the regions laid out last frame.
fn zones(ctx: &egui::Context, cx: &Cx) -> Vec<(WorkspacesSlot, Rect)> {
    let region = |id: &str| cx.model.regions.iter().find(|(part, _)| *part == id).map(|(_, rect)| *rect);
    let mut zones = Vec::new();
    if let Some(header) = region(part::HEADER) {
        zones.push((WorkspacesSlot::Titlebar, header));
    }
    if let Some(sidebar) = region(part::SIDEBAR).filter(|r| r.is_positive() && cx.model.sidebar_visible) {
        // The whole column: the list lands in any of its slots.
        let zone = sidebar_column::published(ctx).map_or(sidebar, |p| p.rect.intersect(sidebar));
        zones.push((WorkspacesSlot::Sidebar, zone));
    }
    zones
}

/// The place under `pointer`, if any.
fn target(zones: &[(WorkspacesSlot, Rect)], pointer: Pos2) -> Option<WorkspacesSlot> {
    zones.iter().find(|(_, rect)| rect.contains(pointer)).map(|(slot, _)| *slot)
}

/// Where in the column the list lands: a line between its panels.
fn paint_slot(ctx: &egui::Context, cx: &Cx, pointer: Pos2) {
    let Some(published) = sidebar_column::published(ctx) else { return };
    let Some(slot) = sidebar_column::drop_slot(ctx, pointer) else { return };
    let gap = Metrics::default().gap;
    let Some(y) = sidebar_column::slot_y(&published.placed, slot, gap) else { return };
    let Some(x) = published.placed.first().map(|p| p.rect.x_range()) else { return };
    let painter =
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.workspaces.slot")));
    let x = x.min + Space::SM..=x.max - Space::SM;
    painter.hline(x.clone(), y, Stroke::new(2.0, cx.tokens.accent));
    painter.circle_filled(pos2(*x.start(), y), 3.0, cx.tokens.accent);
}

/// Every place outlined faintly, the one under the pointer filled.
fn paint_zones(ctx: &egui::Context, cx: &Cx, zones: &[(WorkspacesSlot, Rect)], hot: Option<WorkspacesSlot>) {
    let painter =
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.workspaces.zones")));
    let accent = cx.tokens.accent;
    for (slot, rect) in zones {
        let on = Some(*slot) == hot;
        // Keyed to the drag: a new one starts every place unlit, not at
        // whatever the last drop left it.
        let target = if on { 1.0 } else { 0.0 };
        let t =
            controller().anim_id(ctx, ("zone", slot.raw())).map_or(target, |id| super::drag::animate(ctx, id, target));
        let rect = rect.shrink(1.0);
        painter.rect_filled(rect, Radius::ISLAND, accent.gamma_multiply(0.04 + 0.10 * t));
        let stroke = Stroke::new(1.0 + t, accent.gamma_multiply(0.35 + 0.65 * t));
        painter.rect_stroke(rect, Radius::ISLAND, stroke, StrokeKind::Inside);
        if t > 0.0 {
            let label = match slot {
                WorkspacesSlot::Titlebar => "Title Bar",
                WorkspacesSlot::Sidebar => "Sidebar",
            };
            painter.text(rect.center(), Align2::CENTER_CENTER, label, Type::Section.font(), accent.gamma_multiply(t));
        }
    }
}

/// The panes faintly outlined, and where a drop at `pointer` opens the
/// list among them filled.
fn paint_panes(ctx: &egui::Context, cx: &Cx, pointer: Option<Pos2>) {
    let Some(panes) = super::panel_drop::published(ctx) else { return };
    let painter =
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.workspaces.panes")));
    let accent = cx.tokens.accent;
    let faint = Stroke::new(1.0, accent.gamma_multiply(0.35));
    for (_, pane) in &panes.panes {
        painter.rect_stroke(*pane, Radius::ISLAND, faint, StrokeKind::Inside);
    }
    if let Some(landing) = pointer.and_then(|p| panes.landing(p)) {
        let preview = landing.preview.shrink(Space::XS);
        painter.rect_filled(preview, Radius::ISLAND, accent.gamma_multiply(0.12));
        painter.rect_stroke(preview, Radius::ISLAND, Stroke::new(2.0, accent), StrokeKind::Inside);
    }
}

/// The list as a floating panel: a card with a row per workspace.
fn paint_panel(ctx: &egui::Context, cx: &Cx, rect: Rect) {
    let tokens = cx.tokens;
    drag::paint_ghost(ctx, "workspaces.dock", rect, Radius::ISLAND, |painter| {
        painter.rect_filled(rect, Radius::ISLAND, tokens.floating);
        painter.rect_stroke(rect, Radius::ISLAND, Stroke::new(1.0, tokens.border), StrokeKind::Inside);
        let font = Type::Control.font();
        let clip = painter.with_clip_rect(rect.shrink(1.0));
        for (i, ws) in cx.model.workspaces.iter().take(PANEL_ROWS_MAX).enumerate() {
            let y = rect.top() + Space::XS + (i as f32 + 0.5) * PANEL_ROW;
            let row =
                Rect::from_center_size(pos2(rect.center().x, y), vec2(rect.width() - 2.0 * Space::XS, PANEL_ROW - 2.0));
            let active = cx.model.active == Some(i);
            if active {
                clip.rect_filled(row, Radius::CONTROL, tokens.hover);
            }
            let dot = ws.color.map_or(tokens.text_muted, rgb);
            clip.circle_filled(pos2(row.left() + Space::MD, y), DOT / 2.0, dot);
            let name = drawable(ctx, &font, &ws.name).into_owned();
            let ink = if active { tokens.text } else { tokens.text_muted };
            clip.text(pos2(row.left() + Space::MD + DOT + Space::SM, y), Align2::LEFT_CENTER, name, font.clone(), ink);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_under_the_pointer_wins_in_list_order() {
        let header = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 40.0));
        let sidebar = Rect::from_min_max(pos2(0.0, 40.0), pos2(60.0, 200.0));
        let zones = [(WorkspacesSlot::Titlebar, header), (WorkspacesSlot::Sidebar, sidebar)];
        assert_eq!(target(&zones, pos2(10.0, 10.0)), Some(WorkspacesSlot::Titlebar));
        assert_eq!(target(&zones, pos2(30.0, 100.0)), Some(WorkspacesSlot::Sidebar));
        assert_eq!(target(&zones, pos2(90.0, 100.0)), None);
    }
}
