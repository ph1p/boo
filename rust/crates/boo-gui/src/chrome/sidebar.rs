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
use eframe::egui::{self, emath::easing, emath::TSTransform, pos2, CursorIcon, Rect, Sense};

use super::dock;
use super::drag::{DragController, Step};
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

/// The built-in panel that lists the shown workspace's agents. Its id is not
/// the Agents plugin's (`"agents"`, the inbox and orchestrator tab): both sit in
/// the strip, which tells tabs apart by id. The plugin tab is the cross-window
/// inbox; this one is the quick per-workspace list. Always in the strip, so it
/// is reachable before any agent reports (an agent reports only through the
/// Claude hook or OSC 7501; see the empty state's hint).
pub const AGENTS_PANEL: &str = "agents.list";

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
    /// Docked between columns: how the width follows the pointer.
    edge: Option<dock::EdgeDrag>,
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
    /// How far the grip drag moved it, as of the last frame.
    moved: f32,
    /// A drop let go at this left edge, at this time: it glides into its slot.
    landing: Option<(f32, f64)>,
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
            moved: 0.0,
            landing: None,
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
                let raw = match drag.edge {
                    Some(edge) => edge.width(drag.from, x - drag.press_x),
                    None => dragged_width(drag.from, drag.press_x, x, cx.model.sidebar_left || self.between),
                };
                drag.to = drag_width(raw);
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
        let grip = self.grip(ui, rect, cx, &frames, &mut actions);
        // While it moves, the whole sidebar draws on a layer of its own,
        // shifted sideways over the panes; its slot stays an empty card.
        // The same id at rest and in motion keeps its scroll positions.
        let mut builder = egui::UiBuilder::new().id_salt("boo.sidebar.body").max_rect(rect);
        if let Some(dx) = grip.offset {
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.sidebar.moving"));
            ui.ctx().set_transform_layer(layer, TSTransform::from_translation(egui::vec2(dx, 0.0)));
            builder = builder.layer_id(layer);
        }
        let mut body_ui = ui.new_child(builder);
        let ui = &mut body_ui;
        if grip.offset.is_some() {
            super::panes::paint_float_shadow(ui.ctx(), ui.painter(), rect, Radius::ISLAND);
            let border = egui::Stroke::new(Metrics::default().border_width, cx.tokens.border);
            ui.painter().rect(rect, Radius::ISLAND, cx.tokens.surface, border, egui::StrokeKind::Inside);
        }
        // The workspace section, then the panels below it.
        let mut body = rect;
        if cx.model.workspaces_slot == WorkspacesSlot::Sidebar {
            let used = self.section.show(ui, body, cx, &mut actions);
            body.min.y = (body.top() + used).min(rect.bottom());
        }
        // The island card behind the sidebar (see `islands`) is its background.
        let builtin: Vec<_> = self.panels.iter().map(|p| (p.id(), p.title(), p.icon())).collect();
        let outcome = plugins.draw_sidebar(ui, body, cx.core, &builtin);
        if outcome.refresh {
            actions.push(ChromeAction::Refresh);
        }
        if let Some((id, body)) = outcome.builtin {
            if let Some(panel) = self.panels.iter_mut().find(|p| p.id() == id) {
                actions.extend(panel.show(ui, body, cx));
            }
        }
        grip.paint(ui, rect, cx);
        if grip.offset.is_none() {
            self.show_handle(ui, rect, cx);
        }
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
            let edge = if self.between {
                let frames: Vec<Rect> =
                    cx.model.panes.iter().filter(|a| !cx.model.ws.is_floating(a.pane)).map(pane_frame).collect();
                let min_pane = super::panes::SplitLayout::default().min_pane as f32;
                dock::EdgeDrag::new(rect, &frames, Metrics::default().gap, min_pane)
            } else {
                None
            };
            self.drag = Some(Drag { from, press_x, to: Width::Open(clamp_width(from)), edge });
        }
        if response.hovered() || self.drag.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            let line = Rect::from_center_size(handle.center(), egui::vec2(Size::RESIZE_LINE, handle.height()));
            ui.painter().rect_filled(line, Size::RESIZE_LINE / 2.0, cx.tokens.accent);
        }
    }
    /// The grip along the top: drag it to dock the sidebar elsewhere. The
    /// whole sidebar follows the pointer sideways (never up or down), a
    /// line marks each place it can dock, and dropping saves the one under
    /// the pointer. After the drop, or on Escape, it glides into its slot.
    fn grip(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        cx: &Cx,
        frames: &[Rect],
        actions: &mut Vec<ChromeAction>,
    ) -> Grip {
        let ctx = ui.ctx().clone();
        let strip = Rect::from_min_size(rect.min, egui::vec2(rect.width(), GRIP));
        let response = ui.interact(strip, egui::Id::unique("boo.sidebar.grip"), Sense::drag());
        let drag = DragController::<()>::new("sidebar");
        drag.arm(&response, ());
        let active = drag.dragged(&ctx).is_some();
        if response.hovered() && !active {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }
        let shown =
            ctx.animate_bool_with_time(response.id, response.hovered() || active, Motion::secs(&ctx, Motion::HOVER));

        // Where it sits now still catches the pointer (so it does not
        // snap to a neighbour at once), but shows no line and drops nothing.
        let column = cx.core.read_settings(|s| s.sidebar_dock_column());
        let current = match usize::try_from(column) {
            Ok(k) if k > 0 && self.between => dock::Dock::Between(k),
            _ if cx.model.sidebar_left => dock::Dock::Left,
            _ => dock::Dock::Right,
        };
        let all = dock::targets(frames);
        let targets: Vec<dock::Target> = all.iter().copied().filter(|t| t.dock != current).collect();
        let hot_at = |x: f32| dock::nearest(&all, x).filter(|t| t.dock != current);
        let span = frames.iter().fold(egui::Rangef::NOTHING, |span, f| span.union(f.y_range()));
        let slide = |left: f32| dock::slide_rect(left, rect.width(), rect.y_range(), frames).left() - rect.left();
        let offset = match drag.update(&ctx) {
            Step::Dragging { pointer, ghost, .. } => {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
                let hot = hot_at(pointer.x);
                let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.sidebar.dock"));
                dock::paint_targets(&ctx.layer_painter(layer), &targets, hot.map(|t| t.dock), span, cx.tokens.accent);
                self.moved = slide(ghost.min.x);
                Some(self.moved)
            }
            Step::Returning { ghost, .. } => Some(slide(ghost.min.x)),
            Step::Dropped { pointer, .. } => {
                if let Some(target) = hot_at(pointer.x) {
                    let side = if cx.model.sidebar_left { SidebarPosition::Left } else { SidebarPosition::Right };
                    let (side, column) = target.dock.settings(side);
                    cx.core.write_settings(|s| {
                        s.set_sidebar_position(side);
                        s.set_sidebar_dock_column(column);
                    });
                    actions.push(ChromeAction::Refresh);
                }
                self.landing = Some((rect.left() + self.moved, ctx.input(|i| i.time)));
                Some(self.moved)
            }
            Step::Idle => self.landing(&ctx, rect),
        };
        Grip { shown, active, offset }
    }

    /// The glide from where a drop let go into the slot: the sideways
    /// offset this frame, `None` once it is there.
    fn landing(&mut self, ctx: &egui::Context, rect: Rect) -> Option<f32> {
        let (from, since) = self.landing?;
        let secs = Motion::secs(ctx, Motion::SLIDE);
        let t = if secs > 0.0 { (ctx.input(|i| i.time) - since) as f32 / secs } else { 1.0 };
        if t >= 1.0 {
            self.landing = None;
            return None;
        }
        ctx.request_repaint();
        Some((from - rect.left()) * (1.0 - super::drag::ease_out(t)))
    }
}

/// The grip this frame: how far its bar is in, and how far the sidebar is
/// moved sideways (`None`: at rest in its slot).
struct Grip {
    shown: f32,
    active: bool,
    offset: Option<f32>,
}

impl Grip {
    /// The bar slides down out of the card's top edge on hover, above the
    /// panel header: it takes no room of its own.
    fn paint(&self, ui: &egui::Ui, rect: Rect, cx: &Cx) {
        if self.shown <= 0.0 {
            return;
        }
        let eased = easing::cubic_out(self.shown);
        let thick = if self.active { Space::XS } else { Space::XXS + 1.0 };
        let y = egui::lerp(rect.top() - thick..=rect.top() + Space::XS, eased);
        let bar = Rect::from_center_size(pos2(rect.center().x, y), egui::vec2(GRIP_BAR, thick));
        let color = if self.active { cx.tokens.accent } else { cx.tokens.text_muted };
        ui.painter().with_clip_rect(rect).rect_filled(bar, thick / 2.0, color.gamma_multiply(self.shown));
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
