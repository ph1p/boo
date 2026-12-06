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
use eframe::egui::{self, emath::easing, emath::TSTransform, pos2, CursorIcon, Pos2, Rect, Sense, Vec2};

use super::dock;
use super::drag::{DragController, Step};
use super::islands::{paint_island, IslandStyle, Metrics};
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

/// The app's own panels, in strip order. None today: the agents list is
/// the Agents plugin's panel ([`AGENTS_PANEL`]).
pub fn standard_panels() -> Vec<Box<dyn SidebarPanel>> {
    Vec::new()
}

/// The Agents plugin's sidebar panel (robot icon): every agent, its state
/// and project. The sidebar never opens on it by itself, so an agent starting
/// does not take the sidebar over.
pub const AGENTS_PANEL: &str = boo_core::settings::AGENTS_PLUGIN_ID;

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
#[derive(Clone, Debug)]
struct Drag {
    /// The width when it began.
    from: f32,
    /// The pointer's x at the press.
    press_x: f32,
    /// Where it leaves the sidebar so far.
    to: Width,
    /// Docked between columns: how the width follows the pointer, and
    /// the width its split tree was last sent for.
    edge: Option<(dock::EdgeDrag, f32)>,
    /// The handle on the sidebar's left edge (else its right edge) is
    /// dragged; both have one when docked between columns.
    left_edge: bool,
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
    /// The collapsed rail: its scroll and an open rename.
    rail: super::workspace_rail::Rail,
    /// The open/close animation is running.
    animating: bool,
    /// Docked between pane columns: the resize handle is on the right.
    between: bool,
    /// The grip drag under way.
    moving: Option<Moving>,
    /// A drop let go with its top left corner here, at this time: it glides
    /// from there into its slot.
    landing: Option<(Pos2, f64)>,
}

/// A grip drag: where it started and where the sidebar is now.
struct Moving {
    /// The pane frames and the dock at the start. The panes reflow around
    /// the preview while it drags, so the targets come from these.
    frames: Vec<Rect>,
    from: dock::Dock,
    /// The sidebar's top left corner as of the last frame.
    at: Pos2,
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
            rail: Default::default(),
            animating: false,
            between: false,
            moving: None,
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

/// The open width's animation id: it eases to and from the rail.
fn width_anim_id() -> egui::Id {
    egui::Id::unique("boo.sidebar.width")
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
                let raw = match &drag.edge {
                    Some((edge, _)) => edge.width(x - drag.press_x),
                    None => dragged_width(drag.from, drag.press_x, x, !drag.left_edge),
                };
                drag.to = drag_width(raw);
            }
            // Docked between columns, the left column stays put: the split
            // tree changes with the width, before this frame lays it out.
            if let Some((edge, sent)) = drag.edge.as_mut() {
                let width = match drag.to {
                    Width::Open(width) => width,
                    Width::Collapsed => drag.from,
                };
                if width != *sent {
                    *sent = width;
                    actions.push(ChromeAction::SetSplitTree(edge.tree(width)));
                }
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
        // Empty, it folds (away, or to the switcher's rail) without turning
        // the setting off: it comes back once it has something.
        let fold = cx.model.sidebar_fold.filter(|_| !dragged_open);
        let open = ((cx.model.sidebar_visible && !self.hiding) || self.showing || dragged_open)
            && self.drag.as_ref().is_none_or(|d| d.to != Width::Collapsed)
            && fold.is_none_or(|width| width > 0.0);
        // A drag moves the edge at once; a toggle eases it.
        let secs = if dragging || reduce_motion(ctx) { 0.0 } else { Motion::SIDEBAR };
        let open_width = match (self.drag.as_ref(), fold.filter(|width| *width > 0.0)) {
            (Some(Drag { to: Width::Open(width), .. }), _) => *width,
            (_, Some(width)) => width,
            _ => self.width,
        };
        let open_width = ctx.animate_value_with_time(width_anim_id(), open_width, secs);
        let t = ctx.animate_bool_with_time_and_easing(anim_id(), open, secs, easing::cubic_out);
        self.animating = t > 0.0 && t < 1.0;
        let closed = self.collapsed.extent();
        self.shown = closed + (open_width - closed) * t;
        actions
    }

    fn resizing(&self) -> bool {
        // A grip move reflows the panes as the preview changes: they keep
        // their grids until it has landed.
        self.drag.is_some() || self.animating || self.moving.is_some() || self.landing.is_some()
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.section.renaming() || self.rail.renaming() {
            Keyboard::Exclusive
        } else {
            Keyboard::None
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: egui::Rect, cx: &Cx, plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let mut actions = Vec::new();
        // The sidebar's card, taken out of the window's: each of its
        // islands (the workspace section, the switcher, the panels) is one.
        let style = cx.model.sidebar_card.map_or(
            IslandStyle { fill: egui::Color32::TRANSPARENT, border: egui::Stroke::NONE, radius: 0.0 },
            |card| IslandStyle::of(&card, cx.tokens, &Metrics::default(), false),
        );
        // Collapsed (or on its way) to the rail: the workspace tiles. A
        // double click on the rail, or a drag of its edge, opens it again.
        if self.collapsed == Collapsed::Rail && rect.width() < Size::SIDEBAR_SNAP {
            paint_island(ui.painter(), rect, &style);
            let reopen = super::workspace_rail::draw(ui, rect, cx, &mut self.rail, &mut actions);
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
        // shifted by `offset` over the window. The layout already put its
        // slot where it would dock, open (no card), so the panes make room
        // live; a faint outline marks it while the grip drags.
        // The same id at rest and in motion keeps its scroll positions.
        if grip.active {
            let accent = cx.tokens.accent;
            let stroke = egui::Stroke::new(Metrics::default().border_width, accent.gamma_multiply(0.5));
            ui.painter().rect(rect, Radius::ISLAND, accent.gamma_multiply(0.06), stroke, egui::StrokeKind::Inside);
        }
        let mut builder = egui::UiBuilder::new().id_salt("boo.sidebar.body").max_rect(rect);
        if let Some(offset) = grip.offset {
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.sidebar.moving"));
            ui.ctx().set_transform_layer(layer, TSTransform::from_translation(offset));
            builder = builder.layer_id(layer);
        }
        let mut body_ui = ui.new_child(builder);
        let ui = &mut body_ui;
        if grip.offset.is_some() {
            super::panes::paint_float_shadow(ui.ctx(), ui.painter(), rect, Radius::ISLAND);
        }
        // The workspace section, then the panels below it.
        let mut body = rect;
        if cx.model.workspaces_slot == WorkspacesSlot::Sidebar {
            let section = egui::Rect::from_min_max(body.min, egui::pos2(body.right(), body.top()));
            let fill = ui.painter().add(egui::Shape::Noop);
            let used = self.section.show(ui, body, cx, &mut actions);
            let section = egui::Rect::from_min_max(section.min, egui::pos2(section.right(), section.top() + used));
            ui.painter().set(fill, egui::Shape::rect_filled(section, style.radius, style.fill));
            paint_island(ui.painter(), section, &style.border_only());
            crate::digits::mark(ui, section, crate::digits::Level::Workspaces);
            body.min.y = (body.top() + used + Metrics::default().gap).min(rect.bottom());
        }
        let builtin: Vec<_> = self.panels.iter().map(|p| (p.id(), p.title(), p.icon())).collect();
        let outcome = plugins.draw_sidebar(ui, body, cx.core, &cx.model.ws, &builtin, style);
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
        // Folded to its rail, it has no width of its own to resize.
        if self.animating || cx.model.sidebar_fold.is_some() {
            return;
        }
        let gap = Metrics::default().gap;
        // The inner edge always resizes; docked between columns both do,
        // each in place: the other edge stays where it is.
        let inner_right = cx.model.sidebar_left || self.between;
        self.edge_handle(ui, rect, cx, handle_rect(rect, inner_right, gap), !inner_right);
        if self.between {
            self.edge_handle(ui, rect, cx, handle_rect(rect, false, gap), true);
        }
    }

    /// One resize handle, `handle` on the sidebar's left edge when `left_edge`.
    fn edge_handle(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx, handle: Rect, left_edge: bool) {
        let id = egui::Id::unique(if left_edge { "boo.sidebar.resize.left" } else { "boo.sidebar.resize" });
        let response = ui.interact(handle, id, Sense::click_and_drag());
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
                let tree = cx.model.ws.split_tree();
                dock::EdgeDrag::new(tree, rect, &frames, Metrics::default().gap, min_pane, left_edge)
                    .map(|edge| (edge, from))
            } else {
                None
            };
            self.drag = Some(Drag { from, press_x, to: Width::Open(clamp_width(from)), edge, left_edge });
        }
        let dragged = self.drag.as_ref().is_some_and(|d| d.left_edge == left_edge);
        if (response.hovered() && self.drag.is_none()) || dragged {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            boo_plugin::ui::resize_grip(ui.painter(), handle, true, dragged, cx.tokens.accent_emphasis);
        }
    }
    /// The grip along the top: drag it to dock the sidebar elsewhere. The
    /// whole sidebar follows the pointer freely, past the window edges too,
    /// and the layout docks its slot at the place nearest the pointer as it
    /// goes, so the panes make room live. Dropping saves that dock; after
    /// the drop, or on Escape, it glides into its slot.
    fn grip(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        cx: &Cx,
        frames: &[Rect],
        actions: &mut Vec<ChromeAction>,
    ) -> Grip {
        let ctx = ui.ctx().clone();
        let strip = grip_strip(rect, ctx.content_rect());
        let response = ui.interact(strip, egui::Id::unique("boo.sidebar.grip"), Sense::drag());
        let drag = DragController::<()>::new("sidebar");
        drag.arm(&response, ());
        let active = drag.dragged(&ctx).is_some();
        if response.hovered() && !active {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }
        // Shown while the pointer is near it, over the card or the gap, as
        // the switcher's grip is.
        let near = ctx.pointer_hover_pos().is_some_and(|p| {
            strip.expand(NEAR_GRIP).contains(p) && (strip.contains(p) || ui.rect_contains_pointer(rect))
        });
        let shown = ctx.animate_bool_with_time(response.id, near || active, Motion::secs(&ctx, Motion::HOVER));

        let column = cx.core.read_settings(|s| s.sidebar_dock_column());
        let current = match usize::try_from(column) {
            Ok(k) if k > 0 && self.between => dock::Dock::Between(k),
            _ if cx.model.sidebar_left => dock::Dock::Left,
            _ => dock::Dock::Right,
        };
        // The dock nearest the pointer, among those at the drag's start.
        let hot =
            |moving: &Moving, x: f32| dock::nearest(&dock::targets(&moving.frames), x).map_or(moving.from, |t| t.dock);
        let offset = match drag.update(&ctx) {
            Step::Dragging { pointer, ghost, .. } => {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
                let moving =
                    self.moving.get_or_insert_with(|| Moving { frames: frames.to_vec(), from: current, at: ghost.min });
                moving.at = ghost.min;
                dock::set_preview(&ctx, Some(hot(moving, pointer.x)));
                Some(ghost.min - rect.min)
            }
            Step::Returning { ghost, .. } => {
                if let Some(moving) = &self.moving {
                    dock::set_preview(&ctx, Some(moving.from));
                }
                Some(ghost.min - rect.min)
            }
            Step::Dropped { pointer, .. } => self.moving.take().map(|moving| {
                let target = hot(&moving, pointer.x);
                if target != moving.from {
                    let side = if cx.model.sidebar_left { SidebarPosition::Left } else { SidebarPosition::Right };
                    let (side, column) = target.settings(side);
                    cx.core.write_settings(|s| {
                        s.set_sidebar_position(side);
                        s.set_sidebar_dock_column(column);
                    });
                    actions.push(ChromeAction::Refresh);
                }
                // The slot stays at the preview until the glide is over.
                dock::set_preview(&ctx, Some(target));
                self.landing = Some((moving.at, ctx.input(|i| i.time)));
                moving.at - rect.min
            }),
            Step::Idle => {
                if self.moving.take().is_some() {
                    dock::set_preview(&ctx, None);
                }
                self.landing(&ctx, rect)
            }
        };
        Grip { shown, active, offset, strip }
    }

    /// The glide from where a drop let go into the slot: the offset this
    /// frame, `None` once it is there (and the layout back at rest).
    fn landing(&mut self, ctx: &egui::Context, rect: Rect) -> Option<Vec2> {
        let (from, since) = self.landing?;
        let secs = Motion::secs(ctx, Motion::SLIDE);
        let t = if secs > 0.0 { (ctx.input(|i| i.time) - since) as f32 / secs } else { 1.0 };
        if t >= 1.0 {
            self.landing = None;
            dock::set_preview(ctx, None);
            return None;
        }
        ctx.request_repaint();
        Some((from - rect.min) * (1.0 - super::drag::ease_out(t)))
    }
}

/// The grip this frame: how far its bar is in, and how far the sidebar is
/// moved (`None`: at rest in its slot).
struct Grip {
    shown: f32,
    active: bool,
    offset: Option<Vec2>,
    /// Where it sits: the gap above the card.
    strip: Rect,
}

impl Grip {
    /// A bare bar fades in, centred in the gap above the card, as the
    /// switcher's grip does: it takes no room of the card.
    fn paint(&self, ui: &egui::Ui, rect: Rect, cx: &Cx) {
        if self.shown <= 0.0 {
            return;
        }
        let color = if self.active { cx.tokens.accent } else { cx.tokens.text_muted };
        let painter = ui.painter().with_clip_rect(self.strip.union(rect));
        let center = pos2(rect.center().x, self.strip.center().y);
        boo_plugin::ui::move_grip(&painter, center, GRIP_BAR, false, self.active, color.gamma_multiply(self.shown));
    }
}

/// The grip's bar, and how near the pointer must come to show it.
const GRIP_BAR: f32 = Size::CONTROL_SM;
const NEAR_GRIP: f32 = Size::CONTROL_SM;

/// The grip's strip: the gap above the card, flush against it, so a press
/// there moves the sidebar and not the window. At the window's top edge,
/// where no gap is, it takes the card's top instead.
fn grip_strip(card: Rect, screen: Rect) -> Rect {
    let top = (card.top() - Space::GAP).max(screen.top());
    let bottom = if top < card.top() { card.top() } else { card.top() + Space::GAP };
    Rect::from_min_max(pos2(card.left(), top), pos2(card.right(), bottom))
}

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
