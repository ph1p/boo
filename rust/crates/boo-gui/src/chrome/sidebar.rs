//! The sidebar: a strip of panel icons and the selected panel. Plugins add
//! their panels through the plugin host; the app's own panels are
//! [`SidebarPanel`]s listed in [`standard_panels`].
//!
//! Its inner edge (the one facing the panes) is a resize handle: drag it to
//! change the width, past [`Size::SIDEBAR_SNAP`] to collapse it, double-click
//! it for [`Size::SIDEBAR_DEFAULT`]. The width setting (`sidebarWidth`) is the
//! source of truth; a drag writes it once, when it ends.
//!
//! The grip along its top moves it: drag it to the other window edge or
//! between two pane columns ([`super::dock`]).

use boo_core::settings::{SidebarPosition, WorkspacesSlot};
use boo_plugin::style::{Motion, Radius, Size, Space};
use eframe::egui::{self, emath::easing, pos2, CursorIcon, Rect, Sense};

use super::dock;
use super::drag::{paint_ghost, DragController, Step};
use super::islands::Metrics;
use super::workspace_section::WorkspaceSection;
use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::keys::Action;
use crate::plugin_host::PluginHost;

/// A built-in sidebar panel, drawn when its icon is selected.
pub trait SidebarPanel {
    /// A stable id; the plugin host remembers the selected panel by it.
    fn id(&self) -> &'static str;
    fn title(&self) -> &'static str;
    /// An icon name or glyph, as plugin manifests give it.
    fn icon(&self) -> &'static str;
    fn show(&mut self, ui: &mut egui::Ui, rect: egui::Rect, cx: &Cx) -> Vec<ChromeAction>;
}

/// The app's own panels, in strip order.
#[allow(clippy::vec_init_then_push)]
pub fn standard_panels() -> Vec<Box<dyn SidebarPanel>> {
    #[allow(unused_mut)]
    let mut panels: Vec<Box<dyn SidebarPanel>> = Vec::new();
    #[cfg(feature = "sidebar-agents")]
    panels.push(Box::new(super::agents_panel::AgentsPanel::default()));
    panels
}

/// The built-in panel that lists agents.
pub const AGENTS_PANEL: &str = "agents";

/// Whether built-in panel `id` gets an icon in the strip: the agents panel
/// only while an agent runs in the workspace or once the user picked it, so
/// a first run or a fresh window shows no agent UI.
pub fn panel_listed(id: &str, agents_running: bool, selected: Option<&str>) -> bool {
    id != AGENTS_PANEL || agents_running || selected == Some(AGENTS_PANEL)
}

/// What a collapsed sidebar leaves on its edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Collapsed {
    /// Nothing: the panes take the whole width.
    #[default]
    Hidden,
    /// A [`Size::SIDEBAR_RAIL`] strip of workspace tiles (see
    /// [`super::workspace_rail`]), when the workspaces live in the sidebar.
    Rail,
}

impl Collapsed {
    /// The width a collapsed sidebar keeps.
    pub fn extent(self) -> f32 {
        match self {
            Collapsed::Hidden => 0.0,
            Collapsed::Rail => Size::SIDEBAR_RAIL,
        }
    }
}

/// Where a drag of the sidebar's edge leaves it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Width {
    /// Open, this wide (clamped).
    Open(f32),
    /// Dragged under [`Size::SIDEBAR_SNAP`]: collapsed.
    Collapsed,
}

/// An open sidebar's width: `width` clamped to
/// [`Size::SIDEBAR_MIN`]..=[`Size::SIDEBAR_MAX`]; not a number gives the default.
pub fn clamp_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(Size::SIDEBAR_MIN, Size::SIDEBAR_MAX)
    } else {
        Size::SIDEBAR_DEFAULT
    }
}

/// What the pointer asks for, `raw` points wide: collapsed under the snap
/// width, else the clamped width.
pub fn drag_width(raw: f32) -> Width {
    if raw.is_nan() || raw < Size::SIDEBAR_SNAP {
        Width::Collapsed
    } else {
        Width::Open(clamp_width(raw))
    }
}

/// The width a drag asks for: `from` plus how far the pointer moved from
/// `press_x` to `x` toward the panes. A left sidebar grows to the right.
pub fn dragged_width(from: f32, press_x: f32, x: f32, left: bool) -> f32 {
    if left {
        from + (x - press_x)
    } else {
        from + (press_x - x)
    }
}

/// The resize handle of a sidebar drawn in `sidebar`: a
/// [`Size::RESIZE_HANDLE`] strip centered in the `gap` between its inner
/// edge and the panes.
pub fn handle_rect(sidebar: Rect, left: bool, gap: f32) -> Rect {
    let x = if left { sidebar.right() + gap / 2.0 } else { sidebar.left() - gap / 2.0 };
    let half = Size::RESIZE_HANDLE / 2.0;
    Rect::from_min_max(pos2(x - half, sidebar.top()), pos2(x + half, sidebar.bottom()))
}

/// A drag of the resize handle, from its press to its release.
#[derive(Clone, Copy, Debug)]
struct Drag {
    /// The width when it began.
    from: f32,
    /// The pointer's x at the press.
    press_x: f32,
    /// Where it leaves the sidebar so far.
    to: Width,
}

/// The sidebar on the window's left or right edge, as the settings say.
pub struct Sidebar {
    pub panels: Vec<Box<dyn SidebarPanel>>,
    /// What it leaves when collapsed.
    pub collapsed: Collapsed,
    /// The open width: the setting, clamped, or where the last drag left it.
    width: f32,
    /// The width setting as last seen in the model.
    synced: f32,
    /// The width drawn this frame, between collapsed and open.
    shown: f32,
    drag: Option<Drag>,
    /// A drag collapsed it: closed until the model hides it too.
    hiding: bool,
    /// A drag out of the rail opened it: open until the model shows it too.
    showing: bool,
    /// The workspace section at the top (`workspacesSlot = sidebar`).
    section: WorkspaceSection,
    /// The collapsed rail's scroll offset.
    rail_scroll: f32,
    /// The open/close animation is running.
    animating: bool,
    /// Docked between pane columns: the resize handle is on the right.
    between: bool,
}

impl Sidebar {
    pub fn new(panels: Vec<Box<dyn SidebarPanel>>) -> Self {
        Sidebar {
            panels,
            collapsed: Collapsed::default(),
            width: Size::SIDEBAR_DEFAULT,
            synced: Size::SIDEBAR_DEFAULT,
            shown: Size::SIDEBAR_DEFAULT,
            drag: None,
            hiding: false,
            showing: false,
            section: WorkspaceSection::default(),
            rail_scroll: 0.0,
            animating: false,
            between: false,
        }
    }

    /// Writes the width setting (only when it changed).
    fn save(cx: &Cx, width: f32) {
        cx.core.write_settings(|settings| settings.remember_sidebar_defaults(None, Some(f64::from(width))));
    }
}

/// What hiding the sidebar leaves for `slot`: nothing, always. Hiding it
/// must not move the workspaces into a rail; they stay where the slot says
/// (the header switcher stands in while a sidebar slot is hidden).
pub(crate) fn collapsed_for(_slot: WorkspacesSlot) -> Collapsed {
    Collapsed::Hidden
}

/// The open/close animation's id.
fn anim_id() -> egui::Id {
    egui::Id::unique("boo.sidebar.open")
}

/// No motion: the host turned egui's animations off.
fn reduce_motion(ctx: &egui::Context) -> bool {
    ctx.global_style().animation_time <= 0.0
}

impl Part for Sidebar {
    fn id(&self) -> &'static str {
        "sidebar"
    }

    fn slot(&self, cx: &Cx) -> Slot {
        if cx.model.sidebar_left {
            Slot::Left
        } else {
            Slot::Right
        }
    }

    fn extent(&self, _cx: &Cx) -> f32 {
        self.shown
    }

    fn prepare(&mut self, ctx: &egui::Context, cx: &Cx) -> Vec<ChromeAction> {
        let mut actions = Vec::new();
        if cx.model.sidebar_width != self.synced {
            self.synced = cx.model.sidebar_width;
            if self.drag.is_none() {
                self.width = clamp_width(self.synced);
            }
        }
        if cx.model.sidebar_visible {
            self.showing = false;
        } else {
            self.hiding = false;
        }
        self.collapsed = collapsed_for(cx.model.workspaces_slot);
        // The drag follows the pointer here, not in `show`: a collapsed
        // sidebar is not drawn, and dragging back out must still reopen it.
        let dragging = self.drag.is_some();
        if let Some(drag) = self.drag.as_mut() {
            let (down, x) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos().map(|p| p.x)));
            if let Some(x) = x {
                drag.to = drag_width(dragged_width(drag.from, drag.press_x, x, cx.model.sidebar_left || self.between));
            }
            if down {
                ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
            } else {
                match drag.to {
                    Width::Open(width) => {
                        self.width = width;
                        Self::save(cx, width);
                        // Dragged out of the rail: open it.
                        if !cx.model.sidebar_visible {
                            self.showing = true;
                            actions.push(ChromeAction::Run(Action::ToggleSidebar));
                        }
                    }
                    Width::Collapsed => {
                        self.hiding = true;
                        if cx.model.sidebar_visible {
                            actions.push(ChromeAction::Run(Action::ToggleSidebar));
                        }
                    }
                }
                self.drag = None;
            }
        }
        let dragged_open = matches!(self.drag, Some(Drag { to: Width::Open(_), .. }));
        let open = ((cx.model.sidebar_visible && !self.hiding) || self.showing || dragged_open)
            && self.drag.is_none_or(|d| d.to != Width::Collapsed);
        let open_width = match self.drag {
            Some(Drag { to: Width::Open(width), .. }) => width,
            _ => self.width,
        };
        // A drag moves the edge at once; a toggle eases it.
        let secs = if dragging || reduce_motion(ctx) { 0.0 } else { Motion::SIDEBAR };
        let t = ctx.animate_bool_with_time_and_easing(anim_id(), open, secs, easing::cubic_out);
        self.animating = t > 0.0 && t < 1.0;
        let closed = self.collapsed.extent();
        self.shown = closed + (open_width - closed) * t;
        actions
    }

    fn resizing(&self) -> bool {
        self.drag.is_some() || self.animating
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.section.renaming() {
            Keyboard::Exclusive
        } else {
            Keyboard::None
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: egui::Rect, cx: &Cx, plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let mut actions = Vec::new();
        // Collapsed (or on its way) to the rail: the workspace tiles. A
        // double click on the rail, or a drag of its edge, opens it again.
        if self.collapsed == Collapsed::Rail && rect.width() < Size::SIDEBAR_SNAP {
            let reopen = super::workspace_rail::draw(ui, rect, cx, &mut self.rail_scroll, &mut actions);
            if reopen && !cx.model.sidebar_visible {
                actions.push(ChromeAction::Run(Action::ToggleSidebar));
            }
            self.show_handle(ui, rect, cx);
            return actions;
        }
        let frames: Vec<Rect> = cx.model.panes.iter().map(pane_frame).collect();
        self.between = dock::between(rect, &frames);
        // The grip, then the workspace section head the card; the panels
        // take the rest.
        actions.extend(self.show_grip(ui, rect, cx, &frames));
        let mut body = rect;
        body.min.y = (rect.top() + GRIP).min(rect.bottom());
        if cx.model.workspaces_slot == WorkspacesSlot::Sidebar {
            let used = self.section.show(ui, body, cx, &mut actions);
            body.min.y = (body.top() + used).min(rect.bottom());
        }
        // The island card behind the sidebar (see `islands`) is its background.
        let running = !cx.model.agents.is_empty();
        let selected = plugins.selected_panel().map(str::to_string);
        let builtin: Vec<_> = self
            .panels
            .iter()
            .filter(|p| panel_listed(p.id(), running, selected.as_deref()))
            .map(|p| (p.id(), p.title(), p.icon()))
            .collect();
        let outcome = plugins.draw_sidebar(ui, body, cx.core, &builtin);
        if outcome.refresh {
            actions.push(ChromeAction::Refresh);
        }
        if let Some((id, body)) = outcome.builtin {
            if let Some(panel) = self.panels.iter_mut().find(|p| p.id() == id) {
                actions.extend(panel.show(ui, body, cx));
            }
        }
        self.show_handle(ui, rect, cx);
        actions
    }
}

impl Sidebar {
    /// The resize handle on the inner edge: hover and drag show the accent
    /// line; a drag starts here and [`Part::prepare`] follows it.
    fn show_handle(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx) {
        if self.animating {
            return;
        }
        let left = cx.model.sidebar_left || self.between;
        let handle = handle_rect(rect, left, Metrics::default().gap);
        let response = ui.interact(handle, egui::Id::unique("boo.sidebar.resize"), Sense::click_and_drag());
        if response.double_clicked() {
            self.drag = None;
            self.width = Size::SIDEBAR_DEFAULT;
            Self::save(cx, self.width);
        } else if response.drag_started() && self.drag.is_none() {
            let press_x = ui.input(|i| i.pointer.press_origin()).map_or(handle.center().x, |p| p.x);
            let from = rect.width();
            self.drag = Some(Drag { from, press_x, to: Width::Open(clamp_width(from)) });
        }
        if response.hovered() || self.drag.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            let line = Rect::from_center_size(handle.center(), egui::vec2(Size::RESIZE_LINE, handle.height()));
            ui.painter().rect_filled(line, Size::RESIZE_LINE / 2.0, cx.tokens.accent);
        }
    }

    /// The grip along the top: drag it to dock the sidebar elsewhere. While
    /// it drags, a line marks each place it can dock and a ghost shows
    /// where it lands; dropping saves that place.
    fn show_grip(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx, frames: &[Rect]) -> Vec<ChromeAction> {
        let ctx = ui.ctx().clone();
        let strip = Rect::from_min_size(rect.min, egui::vec2(rect.width(), GRIP));
        let response = ui.interact(strip, egui::Id::unique("boo.sidebar.grip"), Sense::drag());
        let drag = DragController::<()>::new("sidebar");
        drag.arm(&response, ());
        let active = drag.dragged(&ctx).is_some();
        if response.hovered() && !active {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }
        let ink = if response.hovered() || active { cx.tokens.text_muted } else { cx.tokens.text_faint };
        let bar = Rect::from_center_size(strip.center(), egui::vec2(GRIP_BAR, Space::XXS + 1.0));
        ui.painter().rect_filled(bar, bar.height() / 2.0, ink);

        let targets = dock::targets(frames);
        let span = frames.iter().fold(egui::Rangef::NOTHING, |span, f| span.union(f.y_range()));
        match drag.update(&ctx) {
            Step::Dragging { pointer, .. } => {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
                let hot = dock::nearest(&targets, pointer.x);
                let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.sidebar.dock"));
                dock::paint_targets(&ctx.layer_painter(layer), &targets, hot.map(|t| t.dock), span, cx.tokens.accent);
                if let Some(hot) = hot {
                    let ghost = dock::ghost_rect(hot, rect.width().min(Size::SIDEBAR_MIN), span);
                    paint_ghost(&ctx, "sidebar", ghost, Radius::ISLAND, |painter| {
                        painter.rect_filled(ghost, Radius::ISLAND, cx.tokens.raised);
                        painter.rect_stroke(
                            ghost,
                            Radius::ISLAND,
                            egui::Stroke::new(Size::DROP_LINE, cx.tokens.accent),
                            egui::StrokeKind::Inside,
                        );
                    });
                }
                Vec::new()
            }
            Step::Dropped { pointer, .. } => {
                let Some(target) = dock::nearest(&targets, pointer.x) else { return Vec::new() };
                let side = if cx.model.sidebar_left { SidebarPosition::Left } else { SidebarPosition::Right };
                let (side, column) = target.dock.settings(side);
                cx.core.write_settings(|s| {
                    s.set_sidebar_position(side);
                    s.set_sidebar_dock_column(column);
                });
                vec![ChromeAction::Refresh]
            }
            _ => Vec::new(),
        }
    }
}

/// The grip strip along the sidebar's top, and its bar.
const GRIP: f32 = Space::MD;
const GRIP_BAR: f32 = Size::CONTROL_SM;

/// A pane's whole rect: its tab bar and body.
fn pane_frame(area: &super::panes::PaneArea) -> Rect {
    if area.bar.is_positive() {
        area.bar.union(area.body)
    } else {
        area.body
    }
}

#[cfg(test)]
mod tests;
