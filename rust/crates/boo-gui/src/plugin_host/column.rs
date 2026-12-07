//! The sidebar column as a stack of island cards ([`SidebarLayout`]): the
//! plugin switcher, the main panel it switches, and the islands kept open
//! beside them.
//!
//! Drags: a switcher icon dropped in the column pins its plugin as an
//! island there; over the panes it opens as a pane split off the one under
//! it, or as a card of the panel pane. While it drags, outlines show both
//! places. An island's header moves it in the column, tucks it back into the
//! switcher, or opens it among the panes the same way; the switcher's own background moves it to a rail, the toolbar or
//! another slot. The main card's header drags the selected panel out of
//! the switcher the same way. An island, the main panel or a panel tab
//! goes back into the switcher on the main card or a window edge
//! ([`sidebar_edges`]). The gaps between islands resize them.

use boo_core::sidebar_layout::{SidebarLayout, SwitcherPlace, MAIN, MIN_HEIGHT, SWITCHER, WORKSPACES};
use boo_core::workspace::Workspace;
use boo_ipc::MessageExt;
use boo_plugin::icons;
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{paint_icon, Icon, IconSize, Radius, Size, Space, Type};
use boo_plugin::ui::offer_row as header_offer_row;
use eframe::egui::{self, pos2, vec2, Align2, Pos2, Rect, Sense, Stroke, Vec2};
use serde_json::json;

use super::{switcher, PluginHost, SidebarOutcome, WorkspacesCard, STRIP_HEIGHT, TAB_CELL_MIN, TAB_CELL_WIDTH};
use crate::chrome::drag::{paint_ghost, DragController, Step};
use crate::chrome::islands::{paint_island, IslandStyle, Metrics};
use crate::chrome::panel_drop;
use crate::chrome::sidebar_column::{self as column, Placed};
use crate::chrome::sidebar_edges::{self, Tuck};
use crate::chrome::sidebar_strip;
use crate::core::GuiCore;

/// The switcher card's height in the column, and a rail's width.
pub const SWITCHER_CARD: f32 = STRIP_HEIGHT + 2.0 * Space::XS;
/// An island's header: title and close button. Drag it to move.
const HEADER: f32 = 28.0;
/// A dragged island's ghost: a small card, not its whole width.
const PREVIEW: Vec2 = Vec2::new(200.0, 104.0);

/// A switcher tab: plugin id, name and icon.
type Tab = (String, String, Icon);

/// An island card's header as drawn: its response (the drag handle),
/// whether its close button was clicked, the row left for the panel's
/// own header, and the body under it.
struct IslandHead {
    response: egui::Response,
    closed: bool,
    row: Rect,
    body: Rect,
}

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
    /// Keep the main panel open as an island of its own.
    Pin(String),
    /// Back among the switcher's tabs.
    Tuck(String),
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

/// Whether something that can land in the column is being dragged: a
/// plugin out of the switcher, an island, or the switcher itself.
pub fn column_drag(ctx: &egui::Context) -> bool {
    sidebar_strip::dragging(ctx).is_some()
        || switcher_drag().dragging(ctx).is_some()
        || island_drag().dragging(ctx).is_some()
}

fn island_menu() -> egui::Id {
    egui::Id::unique("boo.sidebar.island_menu")
}

fn switcher_menu() -> egui::Id {
    egui::Id::unique("boo.sidebar.switcher_menu")
}

/// Where the toolbar starts: past the traffic lights.
fn toolbar_lead(ctx: &egui::Context) -> f32 {
    ctx.content_rect().left() + crate::native::window::leading_inset(ctx)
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
        let mut placed = Vec::new();
        core.edit_sidebar_layout(|layout| {
            let before: Vec<String> = layout.islands().map(str::to_string).collect();
            f(layout);
            placed = (layout.islands()).filter(|id| !before.iter().any(|b| b == id)).map(str::to_string).collect();
        });
        self.requests.placed.extend(placed);
        self.requests.refresh = true;
    }

    /// Puts island `id` in the column at `slot` (see
    /// [`SidebarLayout::insert`]).
    pub fn place_island(&mut self, core: &GuiCore, id: &str, slot: Option<usize>) {
        self.edit_layout(core, |layout| {
            layout.insert(id, slot);
        });
    }

    /// The switcher's tabs (pinned plugins left out) in their saved order,
    /// and the one selected.
    fn switcher_tabs(&self, core: &GuiCore, ws: &Workspace, layout: &SidebarLayout) -> (Vec<Tab>, String) {
        // A panel shows in one place: one kept open as an island or in a
        // pane leaves the switcher.
        let in_pane = |id: &str| {
            (ws.panes().values().flat_map(|pane| pane.tabs()))
                .any(|tab| tab.state.content_state.panel().is_some_and(|panel| panel == id))
        };
        let in_column = |id: &str| layout.islands().any(|island| island == id);
        let mut seen = std::collections::HashSet::new();
        let mut tabs: Vec<Tab> = self
            .builtin
            .iter()
            .map(|(id, name, icon)| (id.to_string(), name.to_string(), icons::icon(icon)))
            .chain(self.panels.iter().map(|m| (m.id.to_string(), m.name.to_string(), icons::icon(m.icon))))
            .filter(|(id, _, _)| !in_column(id) && !in_pane(id) && seen.insert(id.clone()))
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

    /// The stack entries the column draws: the switcher when it is stacked,
    /// the main panel when it has something to show, islands of active
    /// plugins.
    fn entries<'a>(&self, layout: &'a SidebarLayout, has_selection: bool) -> Vec<(usize, &'a str)> {
        layout
            .stack
            .iter()
            .enumerate()
            .filter(|(_, id)| match id.as_str() {
                SWITCHER => layout.switcher == SwitcherPlace::Stack,
                MAIN => column::shows_main(id, has_selection),
                WORKSPACES => true,
                island => self.island_label(island).is_some(),
            })
            .map(|(index, id)| (index, id.as_str()))
            .collect()
    }

    /// The workspace's layout as drawn: a stacked switcher with at most one
    /// tab, or in a column with no panel or island, moves to the toolbar:
    /// a card holding only its "+" says nothing. A rail stays where it was
    /// put, empty or not.
    fn drawn_layout(&self, core: &GuiCore, ws: &Workspace) -> (SidebarLayout, bool) {
        let mut layout = core.sidebar_layout(ws);
        let (tabs, selected) = self.switcher_tabs(core, ws, &layout);
        let empty = self.entries(&layout, !selected.is_empty()).iter().all(|(_, id)| *id == SWITCHER);
        // Nothing to switch to (the one tab already shows): only its "+",
        // which the toolbar keeps.
        let idle = tabs.len() <= 1 && layout.switcher == SwitcherPlace::Stack;
        if idle || (empty && layout.switcher == SwitcherPlace::Stack) {
            layout.switcher = SwitcherPlace::Toolbar;
        }
        (layout, empty)
    }

    /// Where the switcher shows, and the width the sidebar folds to when
    /// the column has no panel or island: the rail's, or nothing.
    pub fn column_fold(&self, core: &GuiCore, ws: &Workspace) -> (SwitcherPlace, Option<f32>) {
        let (layout, empty) = self.drawn_layout(core, ws);
        let rail = matches!(layout.switcher, SwitcherPlace::Left | SwitcherPlace::Right);
        (layout.switcher, empty.then_some(if rail { SWITCHER_CARD } else { 0.0 }))
    }

    /// Whether `id` is one of the app's own panels, drawn by the app.
    fn is_builtin(&self, id: &str) -> bool {
        self.builtin.iter().any(|(builtin, _, _)| *builtin == id)
    }

    /// The panels and islands "+" can add to the column: those not in it.
    fn addable(&self, layout: &SidebarLayout) -> Vec<(String, String, Icon)> {
        let panels = self.panels.iter().map(|m| (m.id.to_string(), m.name.to_string(), icons::icon(m.icon)));
        let islands = self.islands.iter().map(|(id, name, icon)| (id.clone(), name.clone(), icons::icon(icon)));
        panels.chain(islands).filter(|(id, _, _)| !layout.contains(id)).collect()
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
        let (mut layout, _) = self.drawn_layout(core, ws);
        if let Some((id, height)) = &self.resize {
            layout.set_height(id, *height);
        }
        let gap = Metrics::default().gap;
        let (tabs, selected) = self.switcher_tabs(core, ws, &layout);
        let (rail, col) = column::split_rail(rect, layout.switcher, SWITCHER_CARD, gap);
        let entries = self.entries(&layout, !selected.is_empty());
        let placed = column::lay_out(&layout, &entries, col, SWITCHER_CARD, gap);
        column::publish(&ctx, rect, &placed, layout.stack.len());

        // Fills first, the content over them, the edges over that.
        let painter = ui.painter().clone();
        let cards: Vec<Rect> = placed.iter().map(|p| p.rect).chain(rail).collect();
        for card in &cards {
            paint_island(&painter, *card, &style.fill_only());
        }
        let mut outcome = SidebarOutcome { builtin: None, workspaces: None, refresh: false };
        for entry in &placed {
            match entry.id.as_str() {
                SWITCHER => {
                    self.draw_switcher(ui, entry.rect.shrink(Space::XS), core, &layout, &tabs, &selected, false, None)
                }
                MAIN => match builtin.iter().find(|(id, _, _)| *id == selected) {
                    Some((id, _, _)) => outcome.builtin = Some((id, entry.rect)),
                    None => outcome.refresh |= self.draw_main(ui, entry.rect, core, &selected),
                },
                WORKSPACES => outcome.workspaces = Some(self.workspaces_head(ui, entry.rect, "sidebar").1),
                id => outcome.refresh |= self.draw_island(ui, entry.rect, core, id),
            }
        }
        if let Some(rail) = rail {
            self.draw_switcher(ui, rail.shrink(Space::XS), core, &layout, &tabs, &selected, true, None);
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
            Some(IslandChoice::Pin(id)) => self.edit_layout(core, |l| {
                l.insert(&id, None);
            }),
            Some(IslandChoice::Tuck(id)) => self.tuck(core, &id, None),
            None => {}
        }
        outcome.refresh |= std::mem::take(&mut self.requests.refresh);
        outcome
    }

    /// The switcher in the window toolbar, right-aligned in `rect`, when
    /// the layout puts it there. Returns the rect it took, its grip
    /// included.
    pub fn draw_toolbar_switcher(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        core: &GuiCore,
        ws: &Workspace,
    ) -> Option<Rect> {
        let (layout, empty) = self.drawn_layout(core, ws);
        if layout.switcher != SwitcherPlace::Toolbar {
            return None;
        }
        let (mut tabs, selected) = self.switcher_tabs(core, ws, &layout);
        let add = !self.addable(&layout).is_empty();
        // A lone tab is always the one showing: nothing to switch to, so
        // only the "+" stays, and without it no switcher at all.
        if tabs.len() <= 1 {
            tabs.clear();
        }
        if tabs.is_empty() && !add {
            return None;
        }
        // The switcher keeps room for a "+" either way; the "+" takes a
        // full cell, so its margin matches the first tab's.
        let cells = tabs.len() as f32 * TAB_CELL_WIDTH + if add { TAB_CELL_WIDTH } else { TAB_CELL_MIN };
        let width = cells.min(rect.width() / 2.0);
        let height = STRIP_HEIGHT.min(rect.height());
        let pill = Rect::from_min_size(
            pos2(rect.right() - Space::SM - width, rect.center().y - height / 2.0),
            vec2(width, height),
        );
        // A pill of its own, apart from the toolbar's buttons.
        ui.painter().rect_filled(pill, Radius::CONTROL, self.theme.highlight.gamma_multiply(0.5));
        let stacks = !empty && !tabs.is_empty();
        self.draw_switcher(ui, pill, core, &layout, &tabs, &selected, false, Some(stacks));
        // The grip that pops out beside the pill is the switcher's too: a
        // press on it must move the switcher, not the window.
        let grip = grip_rect(pill, false, ui.ctx().content_rect(), 0.0);
        Some(pill.union(hit_area(grip, pill)))
    }

    /// The switcher in `strip` (a column of cells when `vertical`): a cell
    /// per tab, "…" for the ones that do not fit, "+" to keep a panel or
    /// island open. Its background moves it; a right click places it, with
    /// `stacks` saying whether its column holds more (`None`: as drawn last
    /// frame).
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
        stacks: Option<bool>,
    ) {
        let ctx = ui.ctx().clone();
        let painter = ui.painter().clone();
        // Registered first, so the cells over it take their clicks.
        let background = ui.interact(strip, egui::Id::unique("boo.sidebar.switcher"), Sense::click());
        // A grip pops out beside the switcher while the pointer is over it,
        // and stays while it drags: it takes none of the cells' room. The
        // background moves the switcher too; either drags the grip along.
        // A sidebar switcher sits in a card [`Space::XS`] around it; the
        // toolbar's pill (`stacks` given) is its own card.
        let pad = if stacks.is_some() { 0.0 } else { Space::XS };
        let grip = grip_rect(strip, vertical, ctx.content_rect(), pad);
        let source = strip.union(grip);
        ctx.data_mut(|d| d.insert_temp(switcher_ghost(), (source, strip, grip)));
        switcher_drag().arm(&with_rect(&background, source), ());
        crate::chrome::drag::grab_on_hover(&background);
        let moving = switcher_drag().dragged(&ctx).is_some() || switcher_drag().returning(&ctx);
        let reveal_id = switcher_reveal();
        // Shown last frame: the pointer may then move onto it.
        let shown = ctx.data(|d| d.get_temp::<bool>(reveal_id)).unwrap_or(false);
        let pointer = ctx.pointer_hover_pos();
        let over = moving
            || (!column_drag(&ctx)
                && pointer.is_some_and(|p| {
                    // Near the grip only, not anywhere over the strip; once
                    // shown, over its hit area too.
                    ui.rect_contains_pointer(strip) && grip.expand(NEAR_GRIP).contains(p)
                        || shown && hit_area(grip, strip).contains(p)
                }));
        let reveal = ctx.animate_bool_with_time(reveal_id, over, 0.12);
        ctx.data_mut(|d| d.insert_temp(reveal_id, reveal > 0.0));
        if reveal > 0.0 {
            self.grip(&ctx, grip, strip, reveal, moving, source);
        }
        if background.secondary_clicked() {
            // In the column or on its rail: whether it has more than the
            // switcher, as drawn last frame.
            let stacks = stacks
                .unwrap_or_else(|| column::published(&ctx).is_some_and(|c| c.placed.iter().any(|p| p.id != SWITCHER)));
            place_menu(layout, stacks).show(&ctx, switcher_menu());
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
            crate::chrome::drag::grab_on_hover(&response);
            sidebar_strip::context_menu(&ctx, &response, id, name);
            drawn.push((index, r));
            let active = id == selected;
            paint_icon(&painter, r.center(), *icon, IconSize::STANDARD, self.cell_ink(active, response.hovered()));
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
        // "+": keep a panel or island open in the column, while one is left.
        let add = egui::Id::unique("boo.sidebar.add");
        let addable = self.addable(layout);
        let r = cell_at(strip, vertical, lay.cell.max(TAB_CELL_MIN), next);
        if !addable.is_empty() && self.strip_button(ui, r, add, Icon::Plus, "Add Island").clicked() {
            let mut menu = ActionMenu::new();
            for (id, name, icon) in addable {
                menu.add(MenuItem::new("", name).icon(icon), id);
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
        // From the first move the column and the panes show where it can go.
        if sidebar_strip::dragging(&ctx).is_some_and(|id| !self.is_builtin(&id)) {
            let pointer = ctx.pointer_latest_pos().filter(|p| !strip.expand(Space::SM).contains(*p));
            self.paint_drop_hints(&ctx, column::published(&ctx).map(|c| c.rect), pointer);
        }
        if let Some(id) = sidebar_strip::take_choice(&ctx, core) {
            self.open_island(core, &id);
        }
        self.finish_switcher_drag(&ctx, core, tabs, vertical);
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
        paint_icon(ui.painter(), r.center(), icon, IconSize::STANDARD, self.cell_ink(false, response.hovered()));
        response
    }

    /// A switcher cell's icon colour; the cells draw no fill. The selected
    /// panel is in the accent, the rest dimmed until the pointer is on them.
    fn cell_ink(&self, active: bool, hovered: bool) -> egui::Color32 {
        if active {
            self.theme.accent
        } else if hovered {
            self.theme.foreground
        } else {
            self.theme.foreground.gamma_multiply(CELL_IDLE)
        }
    }

    /// The switcher's grip in `grip`, beside `strip`, `reveal` of the way
    /// out: it slides out of the strip's edge as it fades in. Pressing it
    /// drags the switcher, `source` with the grip, along.
    fn grip(&self, ctx: &egui::Context, grip: Rect, strip: Rect, reveal: f32, moving: bool, source: Rect) {
        let inward = (strip.center() - grip.center()).normalized() * grip.size().min_elem() * 0.5;
        let offset = inward * (1.0 - reveal);
        // A near miss lands on the window background and moves the window:
        // the grip takes presses a little past its edges, except on the
        // side of the strip, whose plugins keep theirs. The bar slides out
        // from under the strip's edge: it never draws over the strip.
        let hit = hit_area(grip, strip);
        egui::Area::new(egui::Id::unique("boo.sidebar.switcher.grip"))
            .order(egui::Order::Foreground)
            .fixed_pos(hit.min)
            .show(ctx, |ui| {
                ui.multiply_opacity(reveal);
                let (_, response) = ui.allocate_exact_size(hit.size(), Sense::click());
                switcher_drag().arm(&with_rect(&response, source), ());
                let hot = moving || response.hovered();
                if hot {
                    ctx.set_cursor_icon(if moving { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
                }
                // The sidebar head's bar, bare and muted. While the switcher
                // drags, its ghost carries the bar: none stays behind.
                if !moving {
                    let painter = ui.painter().with_clip_rect(hit);
                    grip_bar(&painter, grip, strip, offset, false, self.theme.muted);
                }
            });
    }

    /// A switcher icon let go off the switcher: in the column its plugin
    /// stays open there, elsewhere it opens as a pane tab.
    fn drop_tab(&mut self, ctx: &egui::Context, core: &GuiCore, id: &str, pointer: Pos2) {
        if self.is_builtin(id) {
            return;
        }
        match column::drop_slot(ctx, pointer) {
            Some(slot) => self.edit_layout(core, |l| {
                l.insert(id, Some(slot));
            }),
            None => {
                self.open_at(ctx, core, id, pointer);
            }
        }
    }

    /// Opens `id` where [`panel_drop`] lands a drop at `pointer` among the
    /// panes. False (nothing opens) when the pointer is not over them.
    fn open_at(&mut self, ctx: &egui::Context, core: &GuiCore, id: &str, pointer: Pos2) -> bool {
        let Some(landing) = panel_drop::published(ctx).and_then(|panes| panes.landing(pointer)) else {
            return false;
        };
        // A card of the panel pane takes no side; a split names its side.
        let mut message = json!({ "panel": id, "pane_id": landing.pane.to_string() });
        if let Some(edge) = landing.edge {
            message["direction"] = json!(edge.name());
        }
        core.control("open_panel", message);
        // A panel shows in one place: its island leaves the column.
        self.edit_layout(core, |layout| layout.retain_islands(|island| island != id));
        true
    }

    /// While a plugin drags: every place it can go, outlined, and the one
    /// under `pointer` marked (none while it is over the strip). `col` is
    /// the column.
    fn paint_drop_hints(&self, ctx: &egui::Context, col: Option<Rect>, pointer: Option<Pos2>) {
        let painter = drop_painter(ctx);
        let accent = self.theme.accent;
        let faint = Stroke::new(1.0, accent.gamma_multiply(0.45));
        let hot = Stroke::new(2.0, accent);
        let inside = egui::StrokeKind::Inside;
        if let Some(col) = col {
            painter.rect_stroke(col, Radius::ISLAND, faint, inside);
            let over = pointer.filter(|p| col.contains(*p));
            if let (Some(column), Some(pointer)) = (column::published(ctx).filter(|c| c.rect == col), over) {
                let slot = column::slot_at(&column.placed, pointer.y, column.stack_len);
                if let Some(y) = column::slot_y(&column.placed, slot, Metrics::default().gap) {
                    painter.hline(col.x_range().shrink(Space::SM), y, hot);
                }
            }
        }
        let Some(panes) = panel_drop::published(ctx) else { return };
        for (_, pane) in &panes.panes {
            painter.rect_stroke(*pane, Radius::ISLAND, faint, inside);
        }
        if let Some(landing) = pointer.and_then(|p| panes.landing(p)) {
            let preview = landing.preview.shrink(Space::XS);
            painter.rect_filled(preview, Radius::ISLAND, accent.gamma_multiply(0.12));
            painter.rect_stroke(preview, Radius::ISLAND, hot, inside);
        }
    }

    /// Where the switcher would go if let go at `pointer`.
    fn switcher_target(&self, ctx: &egui::Context, pointer: Pos2) -> Option<(SwitcherPlace, Option<usize>)> {
        let target = column::published(ctx)?;
        let zones = column::SwitcherZones::new(target.rect, &target.placed, SWITCHER_CARD, toolbar_lead(ctx));
        column::switcher_drop(&zones, &target.placed, target.stack_len, pointer)
    }

    /// Advances the drag of the switcher itself: the target marked while it
    /// drags, the layout changed on a drop.
    fn finish_switcher_drag(&mut self, ctx: &egui::Context, core: &GuiCore, tabs: &[Tab], vertical: bool) {
        // The ghost has the size of the strip and its grip together.
        let parts = ctx.data(|d| d.get_temp::<(Rect, Rect, Rect)>(switcher_ghost()));
        let ghost_of = |painter: &egui::Painter, ghost: Rect, theme: &boo_plugin::Theme| {
            painter.rect_filled(ghost, Radius::CONTROL, theme.raised);
            let (cells, grip) = match parts {
                Some((source, strip, grip)) => {
                    let to = ghost.min - source.min;
                    (strip.translate(to), grip.translate(to))
                }
                None => (ghost, Rect::NOTHING),
            };
            if grip.is_positive() {
                grip_bar(painter, grip, cells, Vec2::ZERO, true, theme.accent);
            }
            let cell = if vertical { cells.width() } else { cells.height() };
            for (slot, (_, _, icon)) in tabs.iter().enumerate() {
                let r = cell_at(cells, vertical, cell, slot);
                if !cells.contains(r.center()) {
                    break;
                }
                paint_icon(painter, r.center(), *icon, IconSize::STANDARD, theme.muted);
            }
        };
        match switcher_drag().update(ctx) {
            Step::Idle => {}
            Step::Dragging { pointer, ghost, .. } => {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                self.paint_switcher_target(ctx, self.switcher_target(ctx, pointer));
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

    /// Marks every place a dragged switcher can go as a faint band: the
    /// toolbar above the sidebar, both sides, the column's top and bottom.
    /// The one it would land in (`target`) shows strong, with its name.
    fn paint_switcher_target(&self, ctx: &egui::Context, target: Option<(SwitcherPlace, Option<usize>)>) {
        let Some(column) = column::published(ctx) else { return };
        let painter = drop_painter(ctx);
        let accent = self.theme.accent;
        let zones = column::SwitcherZones::new(column.rect, &column.placed, SWITCHER_CARD, toolbar_lead(ctx));
        let others: Vec<_> = column.placed.iter().filter(|p| p.id != SWITCHER).collect();
        let first = others.first().map_or(0, |p| p.index);
        // Each zone a faint band; the one it would land in strong, named.
        let zone = |r: Rect, hot: bool, name: &str| {
            let r = r.shrink(Space::XXS);
            let fill = accent.gamma_multiply(if hot { 0.22 } else { 0.06 });
            let stroke = Stroke::new(if hot { 1.5 } else { 1.0 }, accent.gamma_multiply(if hot { 0.9 } else { 0.3 }));
            painter.rect(r, Radius::CONTROL, fill, stroke, egui::StrokeKind::Inside);
            if !hot {
                return;
            }
            if r.width() > r.height() {
                painter.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    name,
                    Type::Caption.font(),
                    self.theme.foreground,
                );
                return;
            }
            // A rail band is too narrow for its name: a tag beside it, inside the column.
            let galley = painter.layout_no_wrap(name.to_owned(), Type::Caption.font(), self.theme.foreground);
            let size = galley.size() + vec2(Space::SM, Space::XS) * 2.0;
            let x = if r.center().x < column.rect.center().x {
                r.right() + Space::XS
            } else {
                r.left() - Space::XS - size.x
            };
            let tag = Rect::from_min_size(pos2(x, r.center().y - size.y / 2.0), size);
            painter.rect(tag, Radius::CONTROL, self.theme.surface, Stroke::new(1.0, accent), egui::StrokeKind::Inside);
            painter.galley(tag.center() - galley.size() / 2.0, galley, self.theme.foreground);
        };
        let (place, slot) = target.unwrap_or((SwitcherPlace::Stack, None));
        let hot = |p: SwitcherPlace| target.is_some() && place == p;
        zone(zones.toolbar, hot(SwitcherPlace::Toolbar), "Toolbar");
        zone(zones.left, hot(SwitcherPlace::Left), "Left");
        zone(zones.right, hot(SwitcherPlace::Right), "Right");
        let stacked = |s: usize| hot(SwitcherPlace::Stack) && slot == Some(s);
        if let Some(top) = zones.top {
            zone(top, stacked(first), "Top");
        }
        if let Some(bottom) = zones.bottom {
            zone(bottom, stacked(column.stack_len), "Bottom");
        }
        // Between two islands: a line in the gap.
        if let Some(s) = slot.filter(|s| hot(SwitcherPlace::Stack) && *s != first && *s != column.stack_len) {
            if let Some(y) = column::slot_y(&column.placed, s, Metrics::default().gap) {
                let x = zones.left.right()..=zones.right.left();
                painter.hline(egui::Rangef::from(x).shrink(Space::SM), y, Stroke::new(2.0, accent));
            }
        }
    }

    /// One island of the column: a header (title, close) that drags
    /// and has a menu, then the island's body. True when it asked for a
    /// refresh.
    fn draw_island(&mut self, ui: &mut egui::Ui, rect: Rect, core: &GuiCore, id: &str) -> bool {
        let ctx = ui.ctx().clone();
        let Some((name, _)) = self.island_label(id) else { return false };
        let head = self.island_head(ui, rect, ("sidebar-island", id), &name, Some("Close Island"));
        crate::chrome::drag::grab_on_hover(&head.response);
        island_drag().arm_preview(&head.response, id.to_string(), PREVIEW);
        if head.response.secondary_clicked() {
            let mut menu = ActionMenu::new();
            menu.add(MenuItem::new("", "Open as Tab").icon(Icon::Columns2), IslandChoice::Tab(id.to_string()));
            if !id.contains('/') {
                let back = IslandChoice::Tuck(id.to_string());
                menu.add(MenuItem::new("", "Back to Sidebar").icon(Icon::PanelLeft), back);
            }
            menu.add(MenuItem::new("", "Close Island").icon(Icon::X), IslandChoice::Close(id.to_string()));
            menu.show(&ctx, island_menu());
        }
        if head.closed {
            self.edit_layout(core, |l| {
                l.remove(id);
            });
        }
        self.island_body(ui, head, core, id, None)
    }

    /// A panel pane's card for the panel tab `tab`: an island like the
    /// sidebar's, its header the tab's drag handle. Closing it closes the
    /// tab. Returns the header's response and whether the panel asks for
    /// a refresh.
    pub fn draw_panel_card(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        core: &GuiCore,
        panel: &str,
        tab: boo_core::Id,
    ) -> (egui::Response, bool) {
        let name = self.island_label(panel).map_or_else(|| panel.to_string(), |(name, _)| name);
        let head = self.island_head(ui, rect, ("panel-card", tab), &name, Some("Close Panel"));
        let response = head.response.clone();
        if head.closed {
            core.close_tab(tab);
            return (response, true);
        }
        let refresh = self.island_body(ui, head, core, panel, Some(tab));
        (response, refresh)
    }

    /// The selected panel on the column's main card, under an island's
    /// header so it looks the same docked as undocked; no close, for the
    /// switcher picks it. The header drags it out of the switcher, as an
    /// island's does; a right click keeps it open or opens it as a tab.
    fn draw_main(&mut self, ui: &mut egui::Ui, rect: Rect, core: &GuiCore, id: &str) -> bool {
        let ctx = ui.ctx().clone();
        let name = self.island_label(id).map(|(name, _)| name).unwrap_or_else(|| id.to_string());
        let head = self.island_head(ui, rect, ("sidebar-main", id), &name, None);
        crate::chrome::drag::grab_on_hover(&head.response);
        island_drag().arm_preview(&head.response, id.to_string(), PREVIEW);
        if head.response.secondary_clicked() {
            let mut menu = ActionMenu::new();
            menu.add(MenuItem::new("", "Keep Open as Island").icon(Icon::Pin), IslandChoice::Pin(id.to_string()));
            menu.add(MenuItem::new("", "Open as Tab").icon(Icon::Columns2), IslandChoice::Tab(id.to_string()));
            menu.show(&ctx, island_menu());
        }
        self.island_body(ui, head, core, id, None)
    }

    /// The workspace list's header in `rect`, in the column or in a pane:
    /// an island's, without a close button, for the list never closes.
    pub fn workspaces_head(
        &self,
        ui: &mut egui::Ui,
        rect: Rect,
        salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    ) -> (egui::Response, WorkspacesCard) {
        let head = self.island_head(ui, rect, ("workspaces", salt), "Workspaces", None);
        let card = WorkspacesCard { head: head.response.rect, row: head.row, body: head.body };
        (head.response, card)
    }

    /// An island's header in `rect`: title and close button over a
    /// hairline. The space between title and close is the plugin's
    /// header row ([`header_offer_row`]).
    fn island_head(
        &self,
        ui: &mut egui::Ui,
        rect: Rect,
        salt: impl std::hash::Hash + std::fmt::Debug + Copy,
        name: &str,
        close_tip: Option<&str>,
    ) -> IslandHead {
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), HEADER.min(rect.height())));
        let painter = ui.painter_at(rect);
        let response = ui.interact(head, egui::Id::unique(("island-head", salt)), Sense::click());
        let size = 20.0;
        let close =
            Rect::from_center_size(pos2(head.right() - Space::SM - size / 2.0, head.center().y), vec2(size, size));
        // Without a tip, no close button: its room goes to the row.
        let close = if close_tip.is_some() {
            close
        } else {
            Rect::from_x_y_ranges(close.right()..=close.right(), close.y_range())
        };
        let closer = close_tip.map(|tip| {
            let closer = ui
                .interact(close, egui::Id::unique(("island-close", salt)), Sense::click())
                .on_hover_text(Type::Body.rich(tip));
            if closer.hovered() {
                painter.rect_filled(close, Radius::CONTROL, self.theme.hover_fill);
            }
            let close_color = if closer.hovered() { self.theme.text } else { self.theme.text_tertiary };
            paint_icon(&painter, close.center(), Icon::X, IconSize::INLINE, close_color);
            closer
        });
        let title_x = head.left() + Space::MD;
        let title_clip = Rect::from_x_y_ranges(title_x..=close.left() - Space::XS, head.y_range());
        let title = painter.with_clip_rect(title_clip).text(
            pos2(title_x, head.center().y),
            Align2::LEFT_CENTER,
            name,
            Type::Body.font(),
            self.theme.text,
        );
        painter.hline(rect.x_range(), head.bottom() - 0.5, Stroke::new(1.0, self.theme.separator));
        let row_left = (title.right() + Space::SM).min(close.left());
        let row = Rect::from_x_y_ranges(row_left..=close.left() - Space::XXS, head.y_range());
        let body = Rect::from_min_max(pos2(rect.left(), head.bottom()), rect.max);
        IslandHead { response, closed: closer.is_some_and(|c| c.clicked()), row, body }
    }

    /// The panel `id` under its island header; the panel's own header
    /// moves into the island's (no second title).
    fn island_body(
        &mut self,
        ui: &mut egui::Ui,
        head: IslandHead,
        core: &GuiCore,
        id: &str,
        tab: Option<boo_core::Id>,
    ) -> bool {
        if head.body.height() <= 0.0 {
            return false;
        }
        let ctx = ui.ctx().clone();
        header_offer_row(&ctx, Some(head.row));
        let refresh = self.draw_panel(ui, head.body, core, id, tab, super::PANEL_TOP);
        header_offer_row(&ctx, None);
        refresh
    }

    /// The gaps between the column's entries resize the island beside
    /// them; the height saves when the drag ends.
    fn resize_handles(&mut self, ui: &mut egui::Ui, core: &GuiCore, placed: &[Placed]) {
        for pair in placed.windows(2) {
            let (above, below) = (&pair[0], &pair[1]);
            let Some((target, grows_down)) = column::resized(&above.id, &below.id) else { continue };
            let band = Rect::from_x_y_ranges(above.rect.x_range(), above.rect.bottom() - 2.0..=below.rect.top() + 2.0);
            // Keyed by the gap: an island between two entries has a handle on
            // each side, both resizing it.
            let response = ui
                .interact(band, egui::Id::unique(("sidebar-resize", &above.id, &below.id)), Sense::drag())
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
    /// Advances the drag of an island header, or of the main card's (the
    /// selected panel, not in the stack): on the switcher, the main card or
    /// a window edge it goes back among the switcher's tabs (on the
    /// switcher at the slot it was dropped on); in the column it moves, or
    /// the main panel stays open there as an island; elsewhere it opens as
    /// a pane tab. The main panel let go over its own card stays put.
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
        let main_card = placed.iter().find(|p| p.id == MAIN).map(|p| p.rect);
        // The main panel is the one dragged that the column does not draw.
        let is_main = |payload: &str| !placed.iter().any(|p| p.id == payload);
        let home = |payload: &str, pointer: Pos2| is_main(payload) && main_card.is_some_and(|r| r.contains(pointer));
        // Only a plugin's main panel has a tab to go back to.
        let tucks = |payload: &str| !payload.contains('/');
        let tuck_at = |payload: &str, pointer: Pos2| {
            tucks(payload).then(|| sidebar_edges::target(ctx, !is_main(payload), pointer)).flatten()
        };
        match island_drag().update(ctx) {
            Step::Idle => {}
            Step::Dragging { payload, pointer, ghost } => {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                let painter = drop_painter(ctx);
                if let Some(s) = on_strip(pointer) {
                    painter.rect_stroke(s.rect, Radius::CONTROL, Stroke::new(2.0, accent), egui::StrokeKind::Outside);
                } else if home(&payload, pointer) || tuck_at(&payload, pointer).is_some() {
                    // Its own card, or a place back in the switcher (marked below).
                } else if col.contains(pointer) {
                    let slot = column::slot_at(placed, pointer.y, stack_len);
                    if let Some(y) = column::slot_y(placed, slot, gap) {
                        painter.hline(col.x_range().shrink(Space::SM), y, Stroke::new(2.0, accent));
                    }
                } else {
                    self.paint_drop_hints(ctx, None, Some(pointer));
                }
                if tucks(&payload) {
                    sidebar_edges::paint(ctx, &self.theme, !is_main(&payload), Some(pointer));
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
                    if tucks(&payload) {
                        let along = if s.vertical { pointer.y } else { pointer.x };
                        let before = sidebar_strip::insertion(&s.cells, along, s.vertical);
                        self.tuck(core, &payload, Some((&s.order, before)));
                    } else {
                        self.edit_layout(core, |l| {
                            l.remove(&payload);
                        });
                    }
                } else if home(&payload, pointer) {
                } else if let Some(tuck) = tuck_at(&payload, pointer) {
                    if let Tuck::Edge(drop) = tuck {
                        sidebar_edges::dock(core, drop);
                    }
                    self.tuck(core, &payload, None);
                } else if col.contains(pointer) {
                    let slot = column::slot_at(placed, pointer.y, stack_len);
                    self.edit_layout(core, |l| {
                        l.insert(&payload, Some(slot));
                    });
                } else if self.open_at(ctx, core, &payload, pointer) {
                    self.edit_layout(core, |l| {
                        l.remove(&payload);
                    });
                }
            }
        }
    }

    /// Puts panel `id` back among the switcher's tabs, selected: out of the
    /// column, and in the tab order before index `before` of `order` when it
    /// was dropped on the switcher.
    pub fn tuck(&mut self, core: &GuiCore, id: &str, at: Option<(&[String], usize)>) {
        self.edit_layout(core, |l| {
            l.remove(id);
        });
        if let Some((order, before)) = at {
            let order = reordered(order, id, before);
            core.write_settings(|s| s.set_sidebar_tab_order(&order));
        }
        self.selected = Some(id.to_string());
    }

    fn paint_island_ghost(&self, ctx: &egui::Context, ghost: Rect, id: &str) {
        let Some((name, _)) = self.island_label(id) else { return };
        // A small island: its header with the name over an empty body.
        paint_ghost(ctx, "sidebar-island", ghost, Radius::ISLAND, |p| {
            p.rect_filled(ghost, Radius::ISLAND, self.theme.raised);
            let head = Rect::from_min_size(ghost.min, vec2(ghost.width(), HEADER.min(ghost.height())));
            let clip = head.shrink2(vec2(Space::MD, 0.0));
            p.with_clip_rect(clip).text(
                pos2(clip.left(), head.center().y),
                Align2::LEFT_CENTER,
                name,
                Type::Body.font(),
                self.theme.text,
            );
            if ghost.height() > head.height() {
                p.hline(ghost.x_range(), head.bottom() - 0.5, Stroke::new(1.0, self.theme.separator));
            }
        });
    }
}

/// The switcher's right-click menu: where it sits, and the layout's save
/// and revert. A column with no panel or island (`stacks` false) offers
/// no place in it: the switcher cannot stack alone.
fn place_menu(layout: &SidebarLayout, stacks: bool) -> ActionMenu<SwitcherChoice> {
    let main = layout.index(MAIN).unwrap_or(0);
    let mut menu = ActionMenu::new();
    if stacks {
        menu.add(MenuItem::new("", "Above the Panel"), SwitcherChoice::Place(SwitcherPlace::Stack, Some(main)));
        menu.add(MenuItem::new("", "Below the Panel"), SwitcherChoice::Place(SwitcherPlace::Stack, Some(main + 1)));
    }
    menu.add(MenuItem::new("", "Left Rail"), SwitcherChoice::Place(SwitcherPlace::Left, None));
    menu.add(MenuItem::new("", "Right Rail"), SwitcherChoice::Place(SwitcherPlace::Right, None));
    menu.add(MenuItem::new("", "In the Toolbar"), SwitcherChoice::Place(SwitcherPlace::Toolbar, None));
    menu.separator();
    menu.add(MenuItem::new("", "Save Layout for Workspace"), SwitcherChoice::Save { global: false });
    menu.add(MenuItem::new("", "Save Layout as Global"), SwitcherChoice::Save { global: true });
    menu.add(MenuItem::new("", "Revert Layout"), SwitcherChoice::Revert);
    menu
}

/// Paints the switcher grip's bar in `grip`, the sidebar head's own: it
/// runs along the edge of `strip` it hangs from, thicker while `active`.
/// The bar of the grip in `grip` beside `strip`, moved by `offset` as it
/// slides out: its side comes from where the grip rests, so the slide never
/// flips it across.
fn grip_bar(painter: &egui::Painter, grip: Rect, strip: Rect, offset: Vec2, active: bool, color: egui::Color32) {
    let vertical = grip.right() <= strip.left() || grip.left() >= strip.right();
    let along = if vertical { grip.height() } else { grip.width() };
    let length = (along - 2.0 * Space::SM).min(Size::CONTROL_SM);
    // The middle of the gap: half of it in from the grip's outer edge.
    let half = Space::GAP / 2.0;
    let c = grip.center();
    let center = if grip.bottom() <= strip.top() {
        pos2(c.x, grip.top() + half)
    } else if grip.top() >= strip.bottom() {
        pos2(c.x, grip.bottom() - half)
    } else if grip.right() <= strip.left() {
        pos2(grip.left() + half, c.y)
    } else {
        pos2(grip.right() - half, c.y)
    };
    boo_plugin::ui::move_grip(painter, center + offset, length, vertical, active, color);
}

/// How near the grip the pointer must come, over the strip, to show it.
const NEAR_GRIP: f32 = Size::CONTROL_SM;
/// How much of the ink an idle switcher icon keeps.
const CELL_IDLE: f32 = 0.5;

/// Where the switcher's grip pops out of `strip`: before it (left, or above
/// when `vertical`) when `screen` has room there, else after it.
fn grip_rect(strip: Rect, vertical: bool, screen: Rect, pad: f32) -> Rect {
    // Flush against the strip: a gap there would be window background,
    // and a press in it would move the window instead of the switcher. It
    // spans the card's `pad` around the strip and the gap past the card,
    // whose middle the bar takes.
    let size = pad + Space::GAP;
    let gap = 0.0;
    if vertical {
        let above = strip.top() - gap - size >= screen.top();
        let top = if above { strip.top() - gap - size } else { strip.bottom() + gap };
        Rect::from_min_size(pos2(strip.left(), top), vec2(strip.width(), size))
    } else {
        let before = strip.left() - gap - size >= screen.left();
        let left = if before { strip.left() - gap - size } else { strip.right() + gap };
        Rect::from_min_size(pos2(left, strip.top()), vec2(size, strip.height()))
    }
}

/// The grip's hit area: `grip` grown by [`Space::XS`] on every side but the
/// one facing `strip`.
fn hit_area(grip: Rect, strip: Rect) -> Rect {
    let mut hit = grip.expand(Space::XS);
    if grip.bottom() <= strip.top() {
        hit.max.y = grip.bottom();
    } else if grip.top() >= strip.bottom() {
        hit.min.y = grip.top();
    } else if grip.right() <= strip.left() {
        hit.max.x = grip.right();
    } else if grip.left() >= strip.right() {
        hit.min.x = grip.left();
    }
    hit
}

/// `response` as if it covered `rect`: a drag armed on it moves `rect`.
fn with_rect(response: &egui::Response, rect: Rect) -> egui::Response {
    let mut response = response.clone();
    response.rect = rect;
    response
}

/// Where the switcher drawn last sat as it drags: the whole it drags, its
/// strip and its grip.
fn switcher_reveal() -> egui::Id {
    egui::Id::unique("boo.sidebar.switcher.reveal")
}

/// Whether the switcher's grip showed last frame: the sidebar's own grip
/// stays hidden meanwhile, so one bar answers the pointer at a time.
pub fn switcher_grip_shown(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(switcher_reveal())).unwrap_or(false)
}

fn switcher_ghost() -> egui::Id {
    egui::Id::unique("boo.sidebar.switcher.ghost")
}

/// `order` with `id` moved (or put) before the tab at index `before`,
/// counted with `id` where it was.
fn reordered(order: &[String], id: &str, before: usize) -> Vec<String> {
    let mut order = order.to_vec();
    let mut before = before;
    if let Some(at) = order.iter().position(|t| t == id) {
        order.remove(at);
        if at < before {
            before -= 1;
        }
    }
    order.insert(before.min(order.len()), id.to_string());
    order
}

#[cfg(test)]
mod tests {
    use super::reordered;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_tab_tucked_back_lands_once_where_it_was_dropped() {
        let order = ids(&["a", "b", "c"]);
        assert_eq!(reordered(&order, "x", 1), ids(&["a", "x", "b", "c"]));
        assert_eq!(reordered(&order, "a", 3), ids(&["b", "c", "a"]), "moved, not doubled");
        assert_eq!(reordered(&order, "c", 0), ids(&["c", "a", "b"]));
        assert_eq!(reordered(&order, "x", 9), ids(&["a", "b", "c", "x"]));
    }
}
