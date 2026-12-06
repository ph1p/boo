//! The sidebar column as a stack of island cards ([`SidebarLayout`]): the
//! plugin switcher, the main panel it switches, and the islands kept open
//! beside them.
//!
//! Drags: a switcher icon dropped in the column pins its plugin as an
//! island there (elsewhere it opens as a pane tab); an island's header moves
//! it in the column, tucks it back into the switcher, or opens it as a pane
//! tab; the switcher's own background moves it to a rail, the toolbar or
//! another slot. The gaps between islands resize them.

use boo_core::sidebar_layout::{SidebarLayout, SwitcherPlace, MAIN, MIN_HEIGHT, SWITCHER};
use boo_core::workspace::Workspace;
use boo_ipc::MessageExt;
use boo_plugin::icons;
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{paint_icon, Icon, IconSize, Radius, Space, Type};
use eframe::egui::{self, pos2, vec2, Align2, Pos2, Rect, Sense, Stroke};
use serde_json::json;

use super::{switcher, PluginHost, SidebarOutcome, STRIP_HEIGHT, TAB_CELL_MIN, TAB_CELL_WIDTH};
use crate::chrome::drag::{paint_ghost, DragController, Step};
use crate::chrome::islands::{paint_island, IslandStyle, Metrics};
use crate::chrome::sidebar_column::{self as column, Placed};
use crate::chrome::sidebar_strip;
use crate::core::GuiCore;

/// The switcher card's height in the column, and a rail's width.
pub const SWITCHER_CARD: f32 = STRIP_HEIGHT + 2.0 * Space::XS;
/// An island's header: icon, title and close button. Drag it to move.
const HEADER: f32 = 28.0;

/// A switcher tab: plugin id, name and icon.
type Tab = (String, String, Icon);

/// Where the switcher drew last: the drop target of an island's drag
/// (the column publishes its own, see [`column::published`]).
#[derive(Default)]
pub(super) struct Targets {
    strip: Option<StripTarget>,
}

#[derive(Clone)]
struct StripTarget {
    pass: u64,
    rect: Rect,
    vertical: bool,
    cells: Vec<(usize, Rect)>,
    order: Vec<String>,
}

/// Drawn this frame or the last: a target the other side of the frame
/// may not have drawn yet.
fn fresh(ctx: &egui::Context, pass: u64) -> bool {
    pass + 2 > ctx.cumulative_pass_nr()
}

#[derive(Clone, Debug, PartialEq)]
enum IslandChoice {
    Tab(String),
    Close(String),
}

#[derive(Clone, Debug, PartialEq)]
enum SwitcherChoice {
    Place(SwitcherPlace, Option<usize>),
    Save { global: bool },
    Revert,
}

/// The drag of an island by its header, by island id.
fn island_drag() -> DragController<String> {
    DragController::new("sidebar-island")
}

/// The drag of the switcher itself.
fn switcher_drag() -> DragController<()> {
    DragController::new("sidebar-switcher")
}

fn island_menu() -> egui::Id {
    egui::Id::unique("boo.sidebar.island_menu")
}

fn switcher_menu() -> egui::Id {
    egui::Id::unique("boo.sidebar.switcher_menu")
}

fn drop_painter(ctx: &egui::Context) -> egui::Painter {
    ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.sidebar.drop")))
}

/// The cell of slot `slot` along a strip of `cell`-sized cells.
fn cell_at(strip: Rect, vertical: bool, cell: f32, slot: usize) -> Rect {
    let offset = slot as f32 * cell;
    if vertical {
        Rect::from_min_size(pos2(strip.left(), strip.top() + offset), vec2(strip.width(), cell))
    } else {
        Rect::from_min_size(pos2(strip.left() + offset, strip.top()), vec2(cell, strip.height()))
    }
}

impl PluginHost {
    /// Applies `f` to the sidebar layout the column reads, then reads the
    /// model again (a workspace's own layout lives in it).
    fn edit_layout(&mut self, core: &GuiCore, f: impl FnOnce(&mut SidebarLayout)) {
        core.edit_sidebar_layout(f);
        self.requests.refresh = true;
    }

    /// The switcher's tabs (pinned plugins left out) in their saved order,
    /// and the one selected.
    fn switcher_tabs(&self, core: &GuiCore, layout: &SidebarLayout) -> (Vec<Tab>, String) {
        let mut tabs: Vec<Tab> = self
            .builtin
            .iter()
            .map(|(id, name, icon)| (id.to_string(), name.to_string(), icons::icon(icon)))
            .chain(self.panels.iter().map(|m| (m.id.to_string(), m.name.to_string(), icons::icon(m.icon))))
            .filter(|(id, _, _)| !layout.is_pinned(id))
            .collect();
        let saved = core.read_settings(|s| s.sidebar_tab_order());
        sidebar_strip::sort_by_saved(&mut tabs, |t| t.0.as_str(), &saved);
        // Nothing picked yet: the first panel that is not the agents list
        // (an agent starting must not take the sidebar over).
        let selected = match &self.selected {
            Some(id) if tabs.iter().any(|t| &t.0 == id) => id.clone(),
            _ => tabs
                .iter()
                .find(|t| t.0 != crate::chrome::sidebar::AGENTS_PANEL)
                .or(tabs.first())
                .map(|t| t.0.clone())
                .unwrap_or_default(),
        };
        (tabs, selected)
    }

    /// An island's name and icon: a plugin's main panel or one of its
    /// other islands. `None` for one no active plugin has.
    fn island_label(&self, id: &str) -> Option<(String, Icon)> {
        self.panels.iter().find(|m| m.id == id).map(|m| (m.name.to_string(), icons::icon(m.icon))).or_else(|| {
            self.islands
                .iter()
                .find(|(island, _, _)| island == id)
                .map(|(_, name, icon)| (name.clone(), icons::icon(icon)))
        })
    }

    /// Draws the sidebar column in `rect`: each entry of the workspace's
    /// [`SidebarLayout`] on a card in `style`, the switcher on a rail when
    /// it sits on a side. `builtin` are the app's own panels (id, name,
    /// icon); one selected is left to the app to draw.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_sidebar(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        core: &GuiCore,
        ws: &Workspace,
        builtin: &[(&'static str, &'static str, &'static str)],
        style: IslandStyle,
    ) -> SidebarOutcome {
        let ctx = ui.ctx().clone();
        self.builtin = builtin.to_vec();
        let mut layout = core.sidebar_layout(ws);
        if let Some((id, height)) = &self.resize {
            layout.set_height(id, *height);
        }
        let gap = Metrics::default().gap;
        let (tabs, selected) = self.switcher_tabs(core, &layout);
        let (rail, col) = column::split_rail(rect, layout.switcher, SWITCHER_CARD, gap);
        let entries: Vec<(usize, &str)> = layout
            .stack
            .iter()
            .enumerate()
            .filter(|(_, id)| match id.as_str() {
                SWITCHER => layout.switcher == SwitcherPlace::Stack,
                MAIN => column::shows_main(id, !selected.is_empty()),
                island => self.island_label(island).is_some(),
            })
            .map(|(index, id)| (index, id.as_str()))
            .collect();
        let placed = column::lay_out(&layout, &entries, col, SWITCHER_CARD, gap);
        column::publish(&ctx, rect, &placed, layout.stack.len());

        // Fills first, the content over them, the edges over that.
        let painter = ui.painter().clone();
        let cards: Vec<Rect> = placed.iter().map(|p| p.rect).chain(rail).collect();
        for card in &cards {
            paint_island(&painter, *card, &style.fill_only());
        }
        let mut outcome = SidebarOutcome { builtin: None, refresh: false };
        for entry in &placed {
            match entry.id.as_str() {
                SWITCHER => {
                    self.draw_switcher(ui, entry.rect.shrink(Space::XS), core, &layout, &tabs, &selected, false)
                }
                MAIN => match builtin.iter().find(|(id, _, _)| *id == selected) {
                    Some((id, _, _)) => outcome.builtin = Some((id, entry.rect)),
                    None => outcome.refresh |= self.draw_panel(ui, entry.rect, core, &selected, None),
                },
                id => outcome.refresh |= self.draw_island(ui, entry.rect, core, id),
            }
        }
        if let Some(rail) = rail {
            self.draw_switcher(ui, rail.shrink(Space::XS), core, &layout, &tabs, &selected, true);
        }
        for card in &cards {
            paint_island(&painter, *card, &style.border_only());
        }
        self.resize_handles(ui, core, &placed);
        self.finish_island_drag(&ctx, core, col, &placed, layout.stack.len(), gap);
        match ActionMenu::<IslandChoice>::take(&ctx, island_menu()) {
            Some(IslandChoice::Tab(id)) => {
                self.open_island(core, &id);
                self.edit_layout(core, |l| {
                    l.remove(&id);
                });
            }
            Some(IslandChoice::Close(id)) => self.edit_layout(core, |l| {
                l.remove(&id);
            }),
            None => {}
        }
        outcome.refresh |= std::mem::take(&mut self.requests.refresh);
        outcome
    }

    /// The switcher in the window toolbar, right-aligned in `rect`, when
    /// the layout puts it there. Returns the rect it took.
    pub fn draw_toolbar_switcher(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        core: &GuiCore,
        ws: &Workspace,
    ) -> Option<Rect> {
        let layout = core.sidebar_layout(ws);
        if layout.switcher != SwitcherPlace::Toolbar {
            return None;
        }
        let (tabs, selected) = self.switcher_tabs(core, &layout);
        let width = (tabs.len() as f32 * TAB_CELL_WIDTH + TAB_CELL_MIN).min(rect.width() / 2.0);
        let height = STRIP_HEIGHT.min(rect.height());
        let strip = Rect::from_min_size(
            pos2(rect.right() - Space::SM - width, rect.center().y - height / 2.0),
            vec2(width, height),
        );
        self.draw_switcher(ui, strip, core, &layout, &tabs, &selected, false);
        Some(strip)
    }

    /// The switcher in `strip` (a column of cells when `vertical`): a cell
    /// per tab, "…" for the ones that do not fit, "+" to keep a panel or
    /// island open. Its background moves it; a right click places it.
    #[allow(clippy::too_many_arguments)]
    fn draw_switcher(
        &mut self,
        ui: &mut egui::Ui,
        strip: Rect,
        core: &GuiCore,
        layout: &SidebarLayout,
        tabs: &[Tab],
        selected: &str,
        vertical: bool,
    ) {
        let ctx = ui.ctx().clone();
        let painter = ui.painter().clone();
        // Registered first, so the cells over it take their clicks.
        let background = ui.interact(strip, egui::Id::unique("boo.sidebar.switcher"), Sense::click());
        switcher_drag().arm(&background, ());
        if background.secondary_clicked() {
            place_menu(layout).show(&ctx, switcher_menu());
        }

        let room = if vertical { strip.height() } else { strip.width() } - TAB_CELL_MIN;
        let lay = switcher(room, tabs.len(), tabs.iter().position(|t| t.0 == selected));
        let mut drawn: Vec<(usize, Rect)> = Vec::new();
        for (slot, &index) in lay.shown.iter().enumerate() {
            let (id, name, icon) = &tabs[index];
            let r = cell_at(strip, vertical, lay.cell, slot);
            let response = ui
                .interact(r, egui::Id::unique(("sidebar-tab", id)), Sense::click())
                .on_hover_text(Type::Body.rich(name));
            sidebar_strip::drag().arm(&response, id.clone());
            sidebar_strip::context_menu(&ctx, &response, id, name);
            drawn.push((index, r));
            let active = id == selected;
            if active || response.hovered() {
                painter.rect_filled(r.shrink(Space::XS), Radius::CONTROL, self.theme.highlight);
            }
            let color = if active { self.theme.foreground } else { self.theme.muted };
            paint_icon(&painter, r.center(), *icon, IconSize::STANDARD, color);
            if response.clicked() && sidebar_strip::drag().dragged(&ctx).is_none() {
                self.selected = Some(id.clone());
            }
        }
        let mut next = lay.shown.len();
        // The tabs without a cell, in a native menu behind "…".
        let more = egui::Id::unique("boo.sidebar.more");
        if lay.overflow {
            let r = cell_at(strip, vertical, lay.cell, next);
            next += 1;
            if self.strip_button(ui, r, more, Icon::Ellipsis, "More Panels").clicked() {
                let mut menu = ActionMenu::new();
                for (index, (id, name, icon)) in tabs.iter().enumerate() {
                    if !lay.shown.contains(&index) {
                        menu.add(MenuItem::new("", name.clone()).icon(*icon), id.clone());
                    }
                }
                menu.show(&ctx, more);
            }
        }
        if let Some(id) = ActionMenu::<String>::take(&ctx, more) {
            self.selected = Some(id);
        }
        // "+": keep a panel or island open in the column.
        let add = egui::Id::unique("boo.sidebar.add");
        let r = cell_at(strip, vertical, lay.cell.max(TAB_CELL_MIN), next);
        if self.strip_button(ui, r, add, Icon::Plus, "Add Island").clicked() {
            let mut menu = ActionMenu::new();
            for m in self.panels.iter().filter(|m| !layout.contains(m.id)) {
                menu.add(MenuItem::new("", m.name.to_string()).icon(icons::icon(m.icon)), m.id.to_string());
            }
            for (id, name, icon) in self.islands.iter().filter(|(id, _, _)| !layout.contains(id)) {
                menu.add(MenuItem::new("", name.clone()).icon(icons::icon(icon)), id.clone());
            }
            menu.show(&ctx, add);
        }
        if let Some(id) = ActionMenu::<String>::take(&ctx, add) {
            self.edit_layout(core, |l| {
                l.insert(&id, None);
            });
        }

        let order: Vec<String> = tabs.iter().map(|t| t.0.clone()).collect();
        self.targets.strip = Some(StripTarget {
            pass: ctx.cumulative_pass_nr(),
            rect: strip,
            vertical,
            cells: drawn.clone(),
            order: order.clone(),
        });
        let foreground = self.theme.foreground;
        let dropped =
            sidebar_strip::finish(&ctx, core, strip, vertical, &order, &drawn, self.theme.accent, |p, r, id| {
                if let Some((_, _, icon)) = tabs.iter().find(|t| t.0 == id) {
                    paint_icon(p, r.center(), *icon, IconSize::STANDARD, foreground);
                }
            });
        if let Some((id, pointer)) = dropped {
            self.drop_tab(&ctx, core, &id, pointer);
        }
        if let Some(id) = sidebar_strip::take_choice(&ctx, core) {
            self.open_island(core, &id);
        }
        self.finish_switcher_drag(&ctx, core, strip, tabs, vertical);
        match ActionMenu::<SwitcherChoice>::take(&ctx, switcher_menu()) {
            Some(SwitcherChoice::Place(place, slot)) => self.edit_layout(core, |l| l.place_switcher(place, slot)),
            Some(SwitcherChoice::Save { global }) => {
                let reply = core.control("save_layout", json!({ "global": global }));
                match reply.str("error") {
                    Some(error) => self.toast(&format!("Could not save the layout: {error}")),
                    None if global => self.toast("New workspaces open with this layout"),
                    None => self.toast("New workspaces in this folder open with this layout"),
                }
                self.requests.refresh = true;
            }
            Some(SwitcherChoice::Revert) => {
                core.control("revert_layout", json!({}));
                self.toast("Reverted the sidebar layout");
                self.requests.refresh = true;
            }
            None => {}
        }
    }

    /// An icon button cell of the switcher.
    fn strip_button(&self, ui: &mut egui::Ui, r: Rect, id: egui::Id, icon: Icon, tip: &str) -> egui::Response {
        let response = ui.interact(r, id, Sense::click()).on_hover_text(Type::Body.rich(tip));
        if response.hovered() {
            ui.painter().rect_filled(r.shrink(Space::XS), Radius::CONTROL, self.theme.highlight);
        }
        let color = if response.hovered() { self.theme.foreground } else { self.theme.muted };
        paint_icon(ui.painter(), r.center(), icon, IconSize::STANDARD, color);
        response
    }

    /// A switcher icon let go off the switcher: in the column its plugin
    /// stays open there, elsewhere it opens as a pane tab.
    fn drop_tab(&mut self, ctx: &egui::Context, core: &GuiCore, id: &str, pointer: Pos2) {
        if self.builtin.iter().any(|(builtin, _, _)| *builtin == id) {
            return;
        }
        match column::drop_slot(ctx, pointer) {
            Some(slot) => self.edit_layout(core, |l| {
                l.insert(id, Some(slot));
            }),
            None => self.open_island(core, id),
        }
    }

    /// Where the switcher would go if let go at `pointer`.
    fn switcher_target(&self, ctx: &egui::Context, pointer: Pos2) -> Option<(SwitcherPlace, Option<usize>)> {
        let target = column::published(ctx)?;
        column::switcher_drop(target.rect, &target.placed, target.stack_len, pointer)
    }

    /// Advances the drag of the switcher itself: the target marked while it
    /// drags, the layout changed on a drop.
    fn finish_switcher_drag(&mut self, ctx: &egui::Context, core: &GuiCore, strip: Rect, tabs: &[Tab], vertical: bool) {
        let ghost_of = |painter: &egui::Painter, ghost: Rect, theme: &boo_plugin::Theme| {
            painter.rect_filled(ghost, Radius::CONTROL, theme.raised);
            let cell = if vertical { ghost.width() } else { ghost.height() };
            for (slot, (_, _, icon)) in tabs.iter().enumerate() {
                let r = cell_at(ghost, vertical, cell, slot);
                if !ghost.contains(r.center()) {
                    break;
                }
                paint_icon(painter, r.center(), *icon, IconSize::STANDARD, theme.muted);
            }
        };
        match switcher_drag().update(ctx) {
            Step::Idle => {}
            Step::Dragging { pointer, ghost, .. } => {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                if let Some(target) = self.switcher_target(ctx, pointer) {
                    self.paint_switcher_target(ctx, target, strip);
                }
                paint_ghost(ctx, "sidebar-switcher", ghost, Radius::CONTROL, |p| ghost_of(p, ghost, &self.theme));
                ctx.request_repaint();
            }
            Step::Returning { ghost, .. } => {
                paint_ghost(ctx, "sidebar-switcher", ghost, Radius::CONTROL, |p| ghost_of(p, ghost, &self.theme));
                ctx.request_repaint();
            }
            Step::Dropped { pointer, .. } => {
                if let Some((place, slot)) = self.switcher_target(ctx, pointer) {
                    self.edit_layout(core, |l| l.place_switcher(place, slot));
                }
            }
        }
    }

    /// Marks where a dragged switcher would land: a side band, a stack
    /// slot, or the toolbar above the sidebar.
    fn paint_switcher_target(&self, ctx: &egui::Context, (place, slot): (SwitcherPlace, Option<usize>), strip: Rect) {
        let Some(target) = column::published(ctx) else { return };
        let painter = drop_painter(ctx);
        let accent = self.theme.accent;
        let rect = target.rect;
        let band = |x: f32| Rect::from_x_y_ranges(x..=x + SWITCHER_CARD, rect.y_range());
        match place {
            SwitcherPlace::Left => {
                painter.rect_filled(band(rect.left()), Radius::CONTROL, accent.gamma_multiply(0.15));
            }
            SwitcherPlace::Right => {
                painter.rect_filled(band(rect.right() - SWITCHER_CARD), Radius::CONTROL, accent.gamma_multiply(0.15));
            }
            SwitcherPlace::Stack => {
                let gap = Metrics::default().gap;
                if let Some(y) = slot.and_then(|slot| column::slot_y(&target.placed, slot, gap)) {
                    painter.hline(rect.x_range().shrink(Space::SM), y, Stroke::new(2.0, accent));
                }
            }
            SwitcherPlace::Toolbar => {
                let y = rect.top() - strip.height().min(Space::LG) / 2.0;
                painter.hline(rect.x_range().shrink(Space::SM), y, Stroke::new(2.0, accent));
            }
        }
    }

    /// One island of the column: a header (icon, title, close) that drags
    /// and has a menu, then the island's body. True when it asked for a
    /// refresh.
    fn draw_island(&mut self, ui: &mut egui::Ui, rect: Rect, core: &GuiCore, id: &str) -> bool {
        let ctx = ui.ctx().clone();
        let Some((name, icon)) = self.island_label(id) else { return false };
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), HEADER.min(rect.height())));
        let painter = ui.painter_at(rect);
        let response = ui
            .interact(head, egui::Id::unique(("sidebar-island", id)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::Grab);
        island_drag().arm(&response, id.to_string());
        if response.secondary_clicked() {
            let mut menu = ActionMenu::new();
            menu.add(MenuItem::new("", "Open as Tab").icon(Icon::Columns2), IslandChoice::Tab(id.to_string()));
            menu.add(MenuItem::new("", "Close Island").icon(Icon::X), IslandChoice::Close(id.to_string()));
            menu.show(&ctx, island_menu());
        }
        let size = 20.0;
        let close =
            Rect::from_center_size(pos2(head.right() - Space::SM - size / 2.0, head.center().y), vec2(size, size));
        let closer = ui
            .interact(close, egui::Id::unique(("sidebar-island-close", id)), Sense::click())
            .on_hover_text(Type::Body.rich("Close Island"));
        if closer.hovered() {
            painter.rect_filled(close, Radius::CONTROL, self.theme.hover_fill);
        }
        let close_color = if closer.hovered() { self.theme.text } else { self.theme.text_tertiary };
        paint_icon(&painter, close.center(), Icon::X, IconSize::INLINE, close_color);
        let icon_x = head.left() + Space::MD + IconSize::INLINE / 2.0;
        paint_icon(&painter, pos2(icon_x, head.center().y), icon, IconSize::INLINE, self.theme.text_secondary);
        let title_x = icon_x + IconSize::INLINE / 2.0 + Space::SM;
        let title_clip = Rect::from_x_y_ranges(title_x..=close.left() - Space::XS, head.y_range());
        painter.with_clip_rect(title_clip).text(
            pos2(title_x, head.center().y),
            Align2::LEFT_CENTER,
            name,
            Type::Body.font(),
            self.theme.text,
        );
        painter.hline(rect.x_range(), head.bottom() - 0.5, Stroke::new(1.0, self.theme.separator));
        if closer.clicked() {
            self.edit_layout(core, |l| {
                l.remove(id);
            });
        }
        let body = Rect::from_min_max(pos2(rect.left(), head.bottom()), rect.max);
        body.height() > 0.0 && self.draw_panel(ui, body, core, id, None)
    }

    /// The gaps between the column's entries resize the island beside
    /// them; the height saves when the drag ends.
    fn resize_handles(&mut self, ui: &mut egui::Ui, core: &GuiCore, placed: &[Placed]) {
        for pair in placed.windows(2) {
            let (above, below) = (&pair[0], &pair[1]);
            let Some((target, grows_down)) = column::resized(&above.id, &below.id) else { continue };
            let band = Rect::from_x_y_ranges(above.rect.x_range(), above.rect.bottom() - 2.0..=below.rect.top() + 2.0);
            let response = ui
                .interact(band, egui::Id::unique(("sidebar-resize", target)), Sense::drag())
                .on_hover_cursor(egui::CursorIcon::ResizeVertical);
            if response.drag_started() {
                let drawn = if grows_down { above.rect.height() } else { below.rect.height() };
                self.resize = Some((target.to_string(), f64::from(drawn)));
            }
            if response.dragged() {
                let dy = response.drag_delta().y;
                if let Some((_, height)) = self.resize.as_mut().filter(|(id, _)| id == target) {
                    *height = (*height + f64::from(if grows_down { dy } else { -dy })).max(MIN_HEIGHT);
                }
            }
            if response.drag_stopped() {
                if let Some((id, height)) = self.resize.take() {
                    self.edit_layout(core, |l| l.set_height(&id, height));
                }
            }
            if response.hovered() || response.dragged() {
                ui.painter().hline(
                    band.x_range().shrink(Space::LG),
                    band.center().y,
                    Stroke::new(2.0, self.theme.accent),
                );
            }
        }
    }

    /// Advances the drag of an island header: on the switcher it tucks the
    /// island back in (a plugin's main panel takes the slot it was dropped
    /// on), in the column it moves, elsewhere it opens as a pane tab.
    fn finish_island_drag(
        &mut self,
        ctx: &egui::Context,
        core: &GuiCore,
        col: Rect,
        placed: &[Placed],
        stack_len: usize,
        gap: f32,
    ) {
        let strip = self.targets.strip.clone().filter(|s| fresh(ctx, s.pass));
        let on_strip = |pointer: Pos2| strip.as_ref().filter(|s| s.rect.expand(Space::SM).contains(pointer));
        let accent = self.theme.accent;
        match island_drag().update(ctx) {
            Step::Idle => {}
            Step::Dragging { payload, pointer, ghost } => {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                let painter = drop_painter(ctx);
                if let Some(s) = on_strip(pointer) {
                    painter.rect_stroke(s.rect, Radius::CONTROL, Stroke::new(2.0, accent), egui::StrokeKind::Outside);
                } else if col.contains(pointer) {
                    let slot = column::slot_at(placed, pointer.y, stack_len);
                    if let Some(y) = column::slot_y(placed, slot, gap) {
                        painter.hline(col.x_range().shrink(Space::SM), y, Stroke::new(2.0, accent));
                    }
                }
                self.paint_island_ghost(ctx, ghost, &payload);
                ctx.request_repaint();
            }
            Step::Returning { payload, ghost } => {
                self.paint_island_ghost(ctx, ghost, &payload);
                ctx.request_repaint();
            }
            Step::Dropped { payload, pointer } => {
                if let Some(s) = on_strip(pointer) {
                    self.edit_layout(core, |l| {
                        l.remove(&payload);
                    });
                    if !payload.contains('/') {
                        let along = if s.vertical { pointer.y } else { pointer.x };
                        let before = sidebar_strip::insertion(&s.cells, along, s.vertical);
                        let mut order = s.order.clone();
                        order.insert(before.min(order.len()), payload.clone());
                        core.write_settings(|settings| settings.set_sidebar_tab_order(&order));
                        self.selected = Some(payload);
                    }
                } else if col.contains(pointer) {
                    let slot = column::slot_at(placed, pointer.y, stack_len);
                    self.edit_layout(core, |l| {
                        l.insert(&payload, Some(slot));
                    });
                } else {
                    self.open_island(core, &payload);
                    self.edit_layout(core, |l| {
                        l.remove(&payload);
                    });
                }
            }
        }
    }

    fn paint_island_ghost(&self, ctx: &egui::Context, ghost: Rect, id: &str) {
        let Some((name, icon)) = self.island_label(id) else { return };
        paint_ghost(ctx, "sidebar-island", ghost, Radius::CONTROL, |p| {
            p.rect_filled(ghost, Radius::CONTROL, self.theme.raised);
            let icon_x = ghost.left() + Space::MD + IconSize::INLINE / 2.0;
            paint_icon(p, pos2(icon_x, ghost.center().y), icon, IconSize::INLINE, self.theme.text_secondary);
            p.text(
                pos2(icon_x + IconSize::INLINE / 2.0 + Space::SM, ghost.center().y),
                Align2::LEFT_CENTER,
                name,
                Type::Body.font(),
                self.theme.text,
            );
        });
    }
}

/// The switcher's right-click menu: where it sits, and the layout's save
/// and revert.
fn place_menu(layout: &SidebarLayout) -> ActionMenu<SwitcherChoice> {
    let main = layout.index(MAIN).unwrap_or(0);
    let mut menu = ActionMenu::new();
    menu.add(MenuItem::new("", "Above the Panel"), SwitcherChoice::Place(SwitcherPlace::Stack, Some(main)));
    menu.add(MenuItem::new("", "Below the Panel"), SwitcherChoice::Place(SwitcherPlace::Stack, Some(main + 1)));
    menu.add(MenuItem::new("", "Left Rail"), SwitcherChoice::Place(SwitcherPlace::Left, None));
    menu.add(MenuItem::new("", "Right Rail"), SwitcherChoice::Place(SwitcherPlace::Right, None));
    menu.add(MenuItem::new("", "In the Toolbar"), SwitcherChoice::Place(SwitcherPlace::Toolbar, None));
    menu.separator();
    menu.add(MenuItem::new("", "Save Layout for Workspace"), SwitcherChoice::Save { global: false });
    menu.add(MenuItem::new("", "Save Layout as Global"), SwitcherChoice::Save { global: true });
    menu.add(MenuItem::new("", "Revert Layout"), SwitcherChoice::Revert);
    menu
}
