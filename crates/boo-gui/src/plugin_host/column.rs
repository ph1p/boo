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
//! goes back into the switcher on the main card or the sidebar's window
//! edge, and into the aside on the edge across from it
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

mod island;
mod sidebar;
mod strip;
#[cfg(test)]
mod tests;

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

    /// Puts panel `id` in the aside at `slot`, or last (see
    /// [`SidebarLayout::insert_aside`]). False for a panel no plugin draws
    /// as an island (the app's own): it stays where it was.
    pub fn place_aside(&mut self, core: &GuiCore, id: &str, slot: Option<usize>) -> bool {
        if self.island_label(id).is_none() {
            return false;
        }
        self.edit_layout(core, |layout| {
            layout.insert_aside(id, slot);
        });
        true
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
        // Hidden from the switcher only: the plugin stays on.
        let (hidden, saved) = core.read_settings(|s| (s.hidden_sidebar_panels(), s.sidebar_tab_order()));
        let mut tabs: Vec<Tab> = self
            .panel_tabs()
            .into_iter()
            .filter(|(id, _, _)| !in_column(id) && !in_pane(id) && !hidden.contains(id))
            .collect();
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

    /// An island's name and icon: a plugin's main panel, one of its
    /// other islands, or an island window (Review, Timeline). `None` for
    /// one no active plugin has.
    fn island_label(&self, id: &str) -> Option<(String, Icon)> {
        let panel = || self.panels.iter().find(|m| m.id == id).map(|m| (m.name.to_string(), icons::icon(m.icon)));
        let island = || {
            (self.islands.iter().find(|(island, _, _)| island == id))
                .map(|(_, name, icon)| (name.clone(), icons::icon(icon)))
        };
        let window = || {
            (self.registry.island_windows().into_iter().find(|(window, _, _)| *window == id))
                .map(|(_, title, icon)| (title.to_string(), icons::icon(icon)))
        };
        panel().or_else(island).or_else(window)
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
    /// a card holding only its "…" says nothing. A rail stays where it was
    /// put, empty or not.
    fn drawn_layout(&self, core: &GuiCore, ws: &Workspace) -> (SidebarLayout, bool) {
        let mut layout = core.sidebar_layout(ws);
        let (tabs, selected) = self.switcher_tabs(core, ws, &layout);
        let empty = self.entries(&layout, !selected.is_empty()).iter().all(|(_, id)| *id == SWITCHER);
        // Nothing to switch to (the one tab already shows): only its "…",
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

    /// Every panel a switcher cell can show, the app's own first, each once.
    fn panel_tabs(&self) -> Vec<Tab> {
        let mut seen = std::collections::HashSet::new();
        self.builtin
            .iter()
            .map(|(id, name, icon)| (id.to_string(), name.to_string(), icons::icon(icon)))
            .chain(self.panels.iter().map(|m| (m.id.to_string(), m.name.to_string(), icons::icon(m.icon))))
            .filter(|(id, _, _)| seen.insert(id.clone()))
            .collect()
    }

    /// The panels left out of the switcher, which the "…" menu shows again.
    fn hidden(&self, core: &GuiCore) -> Vec<Tab> {
        let hidden = core.read_settings(|s| s.hidden_sidebar_panels());
        if hidden.is_empty() {
            return Vec::new();
        }
        self.panel_tabs().into_iter().filter(|(id, _, _)| hidden.contains(id)).collect()
    }

    /// The panels and islands "…" can add to the column: those neither in
    /// it nor among the switcher's `tabs`.
    fn addable(&self, layout: &SidebarLayout, tabs: &[Tab]) -> Vec<(String, String, Icon)> {
        let panels = self.panels.iter().map(|m| (m.id.to_string(), m.name.to_string(), icons::icon(m.icon)));
        let islands = self.islands.iter().map(|(id, name, icon)| (id.clone(), name.clone(), icons::icon(icon)));
        panels
            .chain(islands)
            .filter(|(id, _, _)| !layout.contains(id) && !tabs.iter().any(|tab| &tab.0 == id))
            .collect()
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
fn switcher_reveal(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("boo.sidebar.switcher.reveal").with(ctx.viewport_id())
}

/// Whether the switcher's grip showed last frame: the sidebar's own grip
/// stays hidden meanwhile, so one bar answers the pointer at a time.
pub fn switcher_grip_shown(ctx: &egui::Context) -> bool {
    let id = switcher_reveal(ctx);
    ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false)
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
