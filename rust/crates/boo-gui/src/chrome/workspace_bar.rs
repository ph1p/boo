//! The workspaces as pills along the top, Swift's toolbar strip: group trays
//! with a header chip, drag to reorder, stack or group, a close button on the
//! shown pill and `+` for a new one (right-click: open a folder). A click
//! shows a workspace, a double click renames it; a header click collapses
//! its group. Where everything goes comes from [`StripLayout`].
//!
//! The bar paints no background of its own: the pills sit straight on the
//! window, as in Swift. A strip wider than its room scrolls sideways (wheel,
//! trackpad, a drag near an edge), fades out at a scrolled edge and lists the
//! pills out of view under "»"; `+` stays pinned right of it.

use std::collections::HashMap;
use std::sync::Arc;

use boo_app::themes::chrome::{material, pill, PillState};
use boo_core::workspace::{groups as group_list, WorkspaceGroup};
use boo_core::Id;
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{paint_icon, Icon, IconSize, Motion, Space, Type};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Galley, Pos2, Rect, Sense, Stroke};

use super::edge_fade::EdgeFade;
use super::inline_rename::{self, Look, Rename, Target as RenameTarget};
use super::text::drawable;
use super::workspace_menu::{group_menu, group_tint, rgb, workspace_menu};
use super::workspace_ops::WorkspaceOp;
use super::workspace_strip::{self as strip, metrics as m, Drop, StripLayout};
use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::keys::Action;
use crate::plugin_host::PluginHost;
use crate::workspaces::attention_counts;

/// The narrowest a pill gets while its name is edited.
const RENAME_MIN_WIDTH: f32 = 140.0;
/// A dragged group header's width.
const GROUP_GHOST_WIDTH: f32 = 120.0;

/// The workspace bar; it owns the rename field while one is open.
#[derive(Debug)]
pub struct WorkspaceBar {
    pub height: f32,
    /// The workspace being renamed and the text typed so far; `bool`: focus asked.
    renaming: Option<Rename>,
    /// How far the strip is scrolled, and where it is easing to.
    scroll: f32,
    target: f32,
    /// The shown workspace last frame: the strip reveals it when it changes.
    revealed: Option<Option<Id>>,
}

impl Default for WorkspaceBar {
    fn default() -> Self {
        // Room for a group tray (32) with a little air.
        WorkspaceBar { height: 36.0, renaming: None, scroll: 0.0, target: 0.0, revealed: None }
    }
}

/// What is being dragged along the strip.
#[derive(Clone, Debug, PartialEq)]
enum Dragging {
    Pill(usize),
    /// A group header, by group id.
    Group(String),
}

fn drag_id() -> egui::Id {
    egui::Id::unique("boo.workspace_drag")
}

fn dragging(ctx: &egui::Context) -> Option<Dragging> {
    ctx.data(|data| data.get_temp::<Dragging>(drag_id()))
}

fn set_dragging(ctx: &egui::Context, value: Option<Dragging>) {
    ctx.data_mut(|data| {
        if let Some(value) = value {
            data.insert_temp(drag_id(), value);
        } else {
            data.remove::<Dragging>(drag_id());
        }
    });
}

/// `color` at `alpha` of its own opacity.
fn alpha(color: Color32, alpha: f32) -> Color32 {
    color.gamma_multiply(alpha.clamp(0.0, 1.0))
}

/// Swift's `WorkspacePillStyle.labelColor`: a colored pill's label is its own
/// tint, lifted so it reads on the fill. Light themes (dark `text`) sink the
/// tint instead: lifted toward white it would vanish on a light bar.
fn label_color(color: Option<Color32>, active: bool, text: Color32, muted: Color32) -> Color32 {
    let Some(c) = color else { return if active { text } else { muted } };
    let light_theme = egui::Rgba::from(text).intensity() < 0.5;
    let (scale, lift) = match (light_theme, active) {
        (false, true) => (0.6, 0.4),
        (false, false) => (0.5, 0.2),
        (true, true) => (0.55, 0.0),
        (true, false) => (0.6, 0.1),
    };
    let channel = |v: u8| ((v as f32 / 255.0 * scale + lift).min(1.0) * 255.0).round() as u8;
    Color32::from_rgb(channel(c.r()), channel(c.g()), channel(c.b()))
}

/// Everything one frame of the bar reads.
struct Frame<'a> {
    cx: &'a Cx<'a>,
    painter: egui::Painter,
    layout: StripLayout,
    items: Vec<strip::Item>,
    groups: Vec<WorkspaceGroup>,
    /// Each workspace's name, laid out in [`Color32::PLACEHOLDER`] so the
    /// painter's color applies.
    names: Vec<Arc<Galley>>,
    /// Bar position of the strip's 0.
    origin: f32,
    /// Strip position of the drop line pills slide apart at, while a drag
    /// shows one.
    line: Option<f32>,
    center_y: f32,
    translucent: bool,
}

impl Frame<'_> {
    fn pill_rect(&self, index: usize) -> Rect {
        let (left, right) = self.layout.pill(index);
        Rect::from_min_max(
            pos2(self.origin + left, self.center_y - m::PILL_HEIGHT / 2.0),
            pos2(self.origin + right, self.center_y + m::PILL_HEIGHT / 2.0),
        )
    }

    fn tray_rect(&self, tray: usize) -> Rect {
        let t = &self.layout.trays[tray];
        Rect::from_min_max(
            pos2(self.origin + t.min_x, self.center_y - m::TRAY_HEIGHT / 2.0),
            pos2(self.origin + t.max_x, self.center_y + m::TRAY_HEIGHT / 2.0),
        )
    }

    fn chip_rect(&self, tray: usize) -> Rect {
        let t = &self.layout.trays[tray];
        Rect::from_min_size(
            pos2(self.origin + t.chip_x, self.center_y - m::PILL_HEIGHT / 2.0),
            vec2(t.chip_width, m::PILL_HEIGHT),
        )
    }

    fn group_of_tray(&self, tray: usize) -> &WorkspaceGroup {
        &self.groups[self.layout.trays[tray].group]
    }

    /// How far right something starting at strip position `x` slides: it
    /// eases [`m::DROP_NUDGE`] aside while it sits after the drop line.
    fn nudge(&self, ctx: &egui::Context, key: impl std::hash::Hash + std::fmt::Debug, x: f32) -> f32 {
        let after = self.line.is_some_and(|line| x >= line - 0.5);
        let id = egui::Id::unique(("boo.workspace_nudge", key));
        ctx.animate_bool_with_time_and_easing(
            id,
            after,
            Motion::secs(ctx, m::SLIDE_SECS),
            egui::emath::easing::cubic_out,
        ) * m::DROP_NUDGE
    }
}

impl Part for WorkspaceBar {
    fn id(&self) -> &'static str {
        "workspace-bar"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Top
    }

    fn extent(&self, cx: &Cx) -> f32 {
        // The bar is the `top` slot only; the sidebar section and the rail
        // take over otherwise.
        if cx.model.workspaces_slot == boo_core::settings::WorkspacesSlot::Top {
            self.height
        } else {
            0.0
        }
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.renaming.is_some() {
            Keyboard::Exclusive
        } else {
            Keyboard::None
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, bar: Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let ctx = ui.ctx().clone();
        // On macOS the bar sits under the traffic lights and moves the window.
        let drag_area = crate::native::window::DragArea::new(ui, bar, egui::Id::unique("workspace-bar-drag"));
        let inset = crate::native::window::leading_inset(&ctx);
        let painter = ui.painter().clone();
        let mut occupied = Vec::new();
        let mut actions = Vec::new();

        // The strip runs from right of the traffic lights to the buttons,
        // which stay pinned at its right end.
        let frame = self.measure(ui, bar, cx);
        let strip_left = bar.left() + inset + m::GAP;
        let (room, more) = strip::fit(bar.right() - m::GAP - strip_left, frame.layout.width);
        let view = Rect::from_min_max(pos2(strip_left, bar.top()), pos2(strip_left + room, bar.bottom()));
        let drag = dragging(&ctx);
        let pointer = ctx.pointer_interact_pos();
        self.slide(ui, &frame, bar, view, drag.is_some(), pointer);
        // Half a gap of air either side, for strokes and the drop ring.
        let clip = view.expand2(vec2(m::GAP / 2.0, 0.0));
        let frame = Frame { painter: painter.with_clip_rect(clip), origin: strip_left - self.scroll, ..frame };

        let drop = self.drop_target(&frame, drag.as_ref(), pointer, bar);
        let line = match drop.as_ref().map(|d| &d.show) {
            Some(Shown::Line(index)) => Some(frame.layout.indicator_x(*index)),
            _ => None,
        };
        let frame = Frame { line, ..frame };

        let (fade_left, fade_right) = frame.layout.faded_edges(self.scroll, room);
        let fade = EdgeFade { left: view.left(), right: view.right(), width: m::FADE, fade_left, fade_right };
        let first_shape = EdgeFade::mark(&ctx, painter.layer_id());
        self.draw_trays(ui, &frame, clip, drag.as_ref(), drop.as_ref(), &mut occupied, &mut actions);
        self.draw_pills(ui, &frame, clip, drag.as_ref(), &mut occupied, &mut actions);
        draw_drop(&frame, drag.as_ref(), drop.as_ref());
        fade.apply(&ctx, painter.layer_id(), first_shape);

        // A drag ends on release anywhere.
        if let Some(drag) = &drag {
            ctx.set_cursor_icon(CursorIcon::Grabbing);
            if let Some(pointer) = pointer {
                paint_ghost(&ctx, &frame, drag, pointer);
            }
            if ctx.input(|i| i.pointer.any_released()) {
                actions.extend(drop.map(|op| ChromeAction::Workspace(op.op)));
                // Out of every window: the workspace gets one of its own there.
                if let (Dragging::Pill(index), Some(pointer)) = (drag, pointer) {
                    if let Some(frame) = super::drag::detach_frame(&ctx, pointer) {
                        actions.push(ChromeAction::DetachWorkspace { index: *index, frame });
                    }
                }
                set_dragging(&ctx, None);
            }
        }

        let button = |x: f32| {
            Rect::from_min_size(pos2(x, bar.center().y - m::PLUS_SIZE / 2.0), vec2(m::PLUS_SIZE, m::PLUS_SIZE))
        };
        let mut x = strip_left + frame.layout.width.min(room) + m::GAP;
        if more {
            let rect = button(x);
            x += m::PLUS_SIZE + m::BUTTON_GAP;
            occupied.push(rect);
            let overflow = frame.layout.overflow(self.scroll, room);
            self.overflow_menu(ui, &frame, rect, &overflow, &mut actions);
        }
        let add = button(x);
        occupied.push(add);
        plus_button(ui, &painter, add, cx, &mut actions);
        drag_area.finish(ui, &occupied);
        actions
    }
}

/// A resolved drop and where it shows.
struct Target {
    op: WorkspaceOp,
    show: Shown,
}

enum Shown {
    /// The insertion line before this index.
    Line(usize),
    /// A ring around this pill.
    Ring(usize),
    /// This tray lights up.
    Tray(usize),
}

impl WorkspaceBar {
    /// Moves the strip for this frame: reveals a newly shown workspace,
    /// follows the wheel or trackpad over the bar, scrolls while a drag
    /// nears an edge, and eases toward where it is headed.
    fn slide(&mut self, ui: &egui::Ui, frame: &Frame, bar: Rect, view: Rect, dragging: bool, pointer: Option<Pos2>) {
        let ctx = ui.ctx();
        let layout = &frame.layout;
        let room = view.width();
        let model = frame.cx.model;
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        self.target = layout.clamp_scroll(self.target, room);
        self.scroll = layout.clamp_scroll(self.scroll, room);

        let shown = model.active.and_then(|i| model.workspaces.get(i)).map(|ws| ws.id);
        if self.revealed != Some(shown) {
            self.target = layout.reveal(model.active, self.target, room);
            if self.revealed.is_none() {
                // The first frame lands in place rather than sliding in.
                self.scroll = self.target;
            }
            self.revealed = Some(shown);
        }

        let mut moved = 0.0;
        if layout.max_scroll(room) > 0.0 && ui.rect_contains_pointer(bar) {
            let delta = ctx.input(|i| i.smooth_scroll_delta);
            moved += strip::wheel_scroll(delta.x, delta.y);
            if moved != 0.0 {
                ctx.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
            }
        }
        let near = |p: &Pos2| p.y > bar.top() - m::DROP_SLOP && p.y < bar.bottom() + m::DROP_SLOP;
        if let Some(pointer) = pointer.filter(|p| dragging && near(p)) {
            let speed = strip::edge_scroll_speed(pointer.x - view.left(), room);
            if speed != 0.0 && layout.max_scroll(room) > 0.0 {
                moved += speed * dt;
                ctx.request_repaint();
            }
        }
        if moved != 0.0 {
            // Direct input moves the strip at once and drops any reveal.
            self.scroll = layout.clamp_scroll(self.scroll + moved, room);
            self.target = self.scroll;
        } else if self.scroll != self.target {
            self.scroll = strip::ease_toward(self.scroll, self.target, dt);
            ctx.request_repaint();
        }
    }

    /// Measures names and runs the layout.
    fn measure<'a>(&self, ui: &egui::Ui, bar: Rect, cx: &'a Cx<'a>) -> Frame<'a> {
        let model = cx.model;
        let tokens = cx.tokens;
        let ctx = ui.ctx();
        let painter = ui.painter().clone();
        let badges = attention_counts(&model.workspaces, &model.agents);
        let groups = cx.core.read_settings(|settings| settings.workspace_groups());
        let by_member = group_list::group_id_by_member(&groups);
        let index_of: HashMap<&str, usize> = groups.iter().enumerate().map(|(i, g)| (g.id.as_str(), i)).collect();
        let chip_font = Type::Control.font();
        let badge_font = Type::CaptionStrong.font();
        let mut names = Vec::new();
        let items: Vec<strip::Item> = model
            .workspaces
            .iter()
            .enumerate()
            .map(|(index, ws)| {
                // The shown pill is semibold: measure it so.
                let pill_font = pill_font(model.active == Some(index));
                let galley = painter.layout_no_wrap(
                    drawable(ctx, &pill_font, &ws.name).into_owned(),
                    pill_font.clone(),
                    Color32::PLACEHOLDER,
                );
                // A pill being renamed grows with the text typed into it.
                let text = match self.renaming.as_ref().filter(|r| r.is(&RenameTarget::Workspace(ws.id))) {
                    Some(rename) => {
                        let typed =
                            painter.layout_no_wrap(rename.text.clone(), pill_font.clone(), Color32::PLACEHOLDER);
                        (typed.size().x + Space::LG).max(RENAME_MIN_WIDTH)
                    }
                    None => galley.size().x,
                };
                names.push(galley);
                let group = (!ws.pinned)
                    .then(|| by_member.get(&ws.id.to_string()))
                    .flatten()
                    .and_then(|gid| index_of.get(gid.as_str()).copied());
                strip::Item {
                    width: strip::pill_width(text, ws.pinned).min(m::PILL_MAX),
                    group,
                    active: model.active == Some(index),
                    activity: badges.get(index).copied().unwrap_or(0) > 0,
                    pinned: ws.pinned,
                }
            })
            .collect();
        let strip_groups: Vec<strip::Group> = groups
            .iter()
            .enumerate()
            .map(|(g, group)| {
                let name = painter.layout_no_wrap(group.name.clone(), chip_font.clone(), tokens.text).size().x;
                let hidden = items.iter().filter(|item| item.group == Some(g) && !item.active).count();
                let badge = group.is_collapsed.then(|| {
                    painter.layout_no_wrap(hidden.to_string(), badge_font.clone(), tokens.text).size().x.ceil()
                });
                strip::Group { collapsed: group.is_collapsed, chip_width: strip::chip_width(name, badge) }
            })
            .collect();
        let layout = StripLayout::new(&items, &strip_groups);
        Frame {
            cx,
            painter,
            layout,
            items,
            groups,
            names,
            origin: bar.left(),
            line: None,
            center_y: bar.center().y,
            translucent: tokens.material.island_alpha() < 1.0,
        }
    }

    /// What releasing the drag here would do.
    fn drop_target(&self, frame: &Frame, drag: Option<&Dragging>, pointer: Option<Pos2>, bar: Rect) -> Option<Target> {
        let (drag, pointer) = (drag?, pointer?);
        if pointer.y < bar.top() - m::DROP_SLOP || pointer.y > bar.bottom() + m::DROP_SLOP {
            return None;
        }
        let x = pointer.x - frame.origin;
        match drag {
            Dragging::Pill(source) => match frame.layout.drop_at(x, *source, &frame.items)? {
                Drop::JoinGroup(tray) => Some(Target {
                    op: WorkspaceOp::JoinGroup { from: *source, group: frame.group_of_tray(tray).id.clone() },
                    show: Shown::Tray(tray),
                }),
                Drop::Stack(onto) => {
                    Some(Target { op: WorkspaceOp::Stack { from: *source, onto }, show: Shown::Ring(onto) })
                }
                Drop::Reorder(to) => {
                    Some(Target { op: WorkspaceOp::Reorder { from: *source, to }, show: Shown::Line(to) })
                }
            },
            Dragging::Group(id) => {
                let tray = frame.layout.trays.iter().position(|t| frame.groups[t.group].id == *id)?;
                let to = frame.layout.group_drop_at(x, tray, &frame.items)?;
                Some(Target { op: WorkspaceOp::MoveGroup { group: id.clone(), to }, show: Shown::Line(to) })
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_trays(
        &mut self,
        ui: &mut egui::Ui,
        frame: &Frame,
        clip: Rect,
        drag: Option<&Dragging>,
        drop: Option<&Target>,
        occupied: &mut Vec<Rect>,
        actions: &mut Vec<ChromeAction>,
    ) {
        let tokens = frame.cx.tokens;
        for (index, tray) in frame.layout.trays.iter().enumerate() {
            let group = frame.group_of_tray(index);
            let tint = group_tint(group);
            let base = tint.unwrap_or(tokens.text_muted);
            let lifted = drag == Some(&Dragging::Group(group.id.clone()));
            let fade = if lifted { 0.3 } else { 1.0 };
            let highlighted = matches!(drop.map(|d| &d.show), Some(Shown::Tray(t)) if *t == index);
            let shift = vec2(frame.nudge(ui.ctx(), ("tray", &group.id), tray.min_x), 0.0);
            let rest = frame.tray_rect(index);
            let rect = rest.translate(shift);
            // The tray's own air between its pills is not the window's.
            let tray_visible = rest.intersect(clip);
            if tray_visible.width() > 0.0 {
                occupied.push(tray_visible);
            }
            let boost = if frame.translucent { material::PILL_FILL_BOOST as f32 } else { 1.0 };
            let mut fill = if tint.is_some() { 0.08 } else { 0.06 } * boost;
            if highlighted {
                fill += 0.09;
            }
            let radius = m::TRAY_RADIUS;
            frame.painter.rect_filled(rect, radius, alpha(base, fill * fade));
            let hairline = alpha(base, if tint.is_some() { 0.28 } else { 0.18 } * fade);
            frame.painter.rect_stroke(rect, radius, Stroke::new(1.0, hairline), egui::StrokeKind::Inside);
            if highlighted {
                frame.painter.rect_stroke(rect, radius, Stroke::new(1.5, tokens.accent), egui::StrokeKind::Inside);
            }

            // The header chip: click collapses, drag moves the group.
            let visible = frame.chip_rect(index).intersect(clip);
            let chip = frame.chip_rect(index).translate(shift);
            if visible.width() <= 0.0 {
                continue;
            }
            occupied.push(visible);
            let response =
                ui.interact(visible, egui::Id::unique(("workspace-group", &group.id)), Sense::click_and_drag());
            let hovered = response.hovered() && drag.is_none();
            let chip_alpha = match (tint.is_some(), hovered) {
                (false, false) => 0.12,
                (false, true) => 0.2,
                (true, false) => 0.2,
                (true, true) => 0.3,
            };
            frame.painter.rect_filled(chip, m::CORNER_RADIUS, alpha(base, chip_alpha * fade));
            let ink = alpha(base, if hovered { 1.0 } else { 0.85 } * fade);
            let chevron = pos2(chip.left() + m::CHIP_PAD_X + m::CHEVRON / 2.0, chip.center().y);
            let icon = if group.is_collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
            paint_icon(&frame.painter, chevron, icon, m::CHEVRON_ICON, ink);
            let text_left = chip.left() + m::CHIP_PAD_X + m::CHEVRON + m::CHIP_GAP;
            let mut text_right = chip.right() - m::CHIP_PAD_X;
            if group.is_collapsed {
                let font = Type::CaptionStrong.font();
                let count = tray.hidden.to_string();
                let width =
                    frame.painter.layout_no_wrap(count.clone(), font.clone(), ink).size().x.ceil() + m::BADGE_PAD;
                let badge = Rect::from_min_size(
                    pos2(chip.right() - m::BADGE_INSET - width, chip.center().y - m::BADGE_HEIGHT / 2.0),
                    vec2(width, m::BADGE_HEIGHT),
                );
                let fill = if tray.hidden_activity { 0.38 } else { 0.22 };
                frame.painter.rect_filled(badge, m::BADGE_HEIGHT / 2.0, alpha(base, fill * fade));
                frame.painter.text(badge.center(), Align2::CENTER_CENTER, &count, font, ink);
                if tray.hidden_activity {
                    frame.painter.circle_filled(pos2(badge.right() - 1.0, badge.top() + 1.0), 2.5, tokens.warning);
                }
                text_right = badge.left() - m::CHIP_GAP;
            }
            let font = Type::Control.font();
            let name = drawable(ui.ctx(), &font, &group.name).into_owned();
            frame
                .painter
                .with_clip_rect(Rect::from_x_y_ranges(text_left..=text_right, chip.y_range()).intersect(clip))
                .text(pos2(text_left, chip.center().y), Align2::LEFT_CENTER, name, font, ink);

            if response.drag_started() {
                set_dragging(ui.ctx(), Some(Dragging::Group(group.id.clone())));
            } else if response.clicked() {
                actions.push(ChromeAction::Workspace(WorkspaceOp::ToggleGroup(group.id.clone())));
            }
            group_menu(&response, group);
        }
    }

    /// Draws every pill in view.
    #[allow(clippy::too_many_arguments)]
    fn draw_pills(
        &mut self,
        ui: &mut egui::Ui,
        frame: &Frame,
        clip: Rect,
        drag: Option<&Dragging>,
        occupied: &mut Vec<Rect>,
        actions: &mut Vec<ChromeAction>,
    ) {
        let cx = frame.cx;
        let tokens = cx.tokens;
        let model = cx.model;
        let closable = model.workspaces.len() > 1;
        let boost = if frame.translucent { material::PILL_FILL_BOOST as f32 } else { 1.0 };
        for (index, ws) in model.workspaces.iter().enumerate() {
            if frame.layout.hidden[index] {
                continue;
            }
            // Hit-testing stays on the resting layout; only the paint slides
            // aside for a drop line.
            let rest = frame.pill_rect(index);
            let item = rest.translate(vec2(frame.nudge(ui.ctx(), ws.id, frame.layout.pill_x[index]), 0.0));
            let visible = rest.intersect(clip);
            if visible.width() <= 0.0 {
                continue;
            }
            occupied.push(visible);
            #[cfg(feature = "tab-drag")]
            super::tab_drag::publish_pill(ui.ctx(), index, visible);
            let active = model.active == Some(index);
            let font = pill_font(active);
            let grouped = frame.layout.grouped[index];
            let response = ui.interact(visible, egui::Id::unique(("workspace", ws.id)), Sense::click_and_drag());
            let hovered = response.hovered() && drag.is_none();
            let lifted = drag == Some(&Dragging::Pill(index));
            let fade = if lifted { 0.3 } else { 1.0 };
            let color = ws.color.map(rgb);
            let group_color = frame.items[index].group.and_then(|g| group_tint(&frame.groups[g]));

            // Fill: Swift's `WorkspacePillStyle.fill`. A grouped pill fills
            // only when shown or hovered, tinted by itself or its group.
            let state = if active {
                PillState::Active
            } else if hovered {
                PillState::Hovered
            } else {
                PillState::Rest
            };
            let tint = if grouped { (active || hovered).then(|| color.or(group_color)) } else { Some(color) };
            if let Some(tint) = tint {
                let base = pill::fill_alpha(tint.is_some(), state) as f32;
                let fill = alpha(tint.unwrap_or(tokens.text_muted), base * boost * fade);
                frame.painter.rect_filled(item, m::CORNER_RADIUS, fill);
                if frame.translucent && !active {
                    let hairline = alpha(tokens.text_muted, material::PILL_HAIRLINE_ALPHA as f32 * fade);
                    frame.painter.rect_stroke(
                        item,
                        m::CORNER_RADIUS,
                        Stroke::new(1.0, hairline),
                        egui::StrokeKind::Inside,
                    );
                }
            }
            if active {
                let border = alpha(color.unwrap_or(tokens.accent_emphasis), 0.85 * fade);
                frame.painter.rect_stroke(
                    item.shrink(0.75),
                    m::CORNER_RADIUS - 0.75,
                    Stroke::new(1.5, border),
                    egui::StrokeKind::Middle,
                );
            }

            // Close button, while hovered. It fades in over the slot the
            // centred name leaves free, and the name slides left to make room.
            let can_close = closable && !ws.pinned;
            let renaming = self.renaming.as_ref().is_some_and(|r| r.is(&RenameTarget::Workspace(ws.id)));
            let close_rect = Rect::from_center_size(
                pos2(item.right() - m::CLOSE_INSET - m::CLOSE_SIZE / 2.0, item.center().y),
                vec2(m::CLOSE_SIZE, m::CLOSE_SIZE),
            );
            let mut close_hovered = false;
            let close_shown = can_close && response.contains_pointer() && self.renaming.is_none() && drag.is_none();
            let reveal = ui.ctx().animate_bool_with_time(
                egui::Id::unique(("workspace-close-reveal", ws.id)),
                close_shown,
                Motion::secs(ui.ctx(), Motion::HOVER),
            );
            if close_shown {
                let close =
                    ui.interact(close_rect.intersect(clip), egui::Id::unique(("workspace-close", ws.id)), Sense::CLICK);
                close_hovered = close.hovered();
                let ink = label_color(color, active, tokens.text, tokens.text_muted);
                if close_hovered {
                    frame.painter.circle_filled(close_rect.center(), m::CLOSE_SIZE / 2.0, alpha(ink, 0.16));
                }
                let ink = alpha(ink, if close_hovered { 1.0 } else { 0.75 } * reveal);
                paint_icon(&frame.painter, close_rect.center(), Icon::X, IconSize::INLINE, ink);
                if close.clicked() {
                    actions.push(ChromeAction::AskClose(ws.id));
                }
            } else if frame.items[index].activity && !renaming {
                // Activity sits in the close slot, so the two never overlap.
                frame.painter.circle_filled(close_rect.center(), 3.0, alpha(tokens.warning, fade));
            }
            if close_shown && frame.items[index].activity {
                let corner = pos2(item.right() - Space::XS, item.top() + Space::XS);
                frame.painter.circle_filled(corner, 2.5, tokens.warning);
            }

            // Label: left at the lead-in on the shown pill, centred otherwise.
            let text_color = alpha(label_color(color, active, tokens.text, tokens.text_muted), fade);
            let text_rect = if ws.pinned {
                let pin = pos2(item.left() + m::LEAD_IN, item.center().y);
                paint_icon(&frame.painter, pin, Icon::Pin, IconSize::INLINE, text_color);
                let text_left = pin.x + IconSize::INLINE / 2.0 + Space::XS;
                Rect::from_min_max(pos2(text_left, item.top()), pos2(item.right() - Space::SM, item.bottom()))
            } else {
                Rect::from_min_max(
                    pos2(item.left() + m::LEAD_IN, item.top()),
                    pos2(item.right() - m::CLOSE_SLOT, item.bottom()),
                )
            };
            if renaming {
                // The name turns into a field in place: centred, in the
                // pill's own ink, across the whole pill with the close slot.
                // Full height: a shorter field grows downwards off centre.
                let field = item.shrink2(vec2(Space::SM, 0.0)).intersect(clip);
                let ink = label_color(color, active, tokens.text, tokens.text_muted);
                inline_rename::show(
                    &mut self.renaming,
                    ui,
                    field,
                    Look::inline(font.clone(), ink, egui::Align::Center),
                    actions,
                );
                continue;
            }
            // The name centres over the whole pill, the close slot included,
            // and slides left onto the lead-in while the close button shows.
            // A pinned pill keeps its name beside the pin.
            let whole = item.shrink2(vec2(Space::SM, 0.0));
            let label_rect = if ws.pinned {
                text_rect
            } else {
                Rect::from_min_max(
                    whole.min,
                    pos2(egui::lerp(whole.right()..=text_rect.right(), reveal), whole.bottom()),
                )
            };
            let centred = !ws.pinned;
            // A name too long for its pill ends in an ellipsis; the whole name
            // shows on hover.
            let mut galley = frame.names[index].clone();
            let truncated = galley.size().x > label_rect.width() + 0.5;
            if truncated {
                let text = drawable(ui.ctx(), &font, &ws.name).into_owned();
                let mut job = egui::text::LayoutJob::simple_singleline(text, font.clone(), Color32::PLACEHOLDER);
                job.wrap = egui::text::TextWrapping::truncate_at_width(label_rect.width());
                galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
            }
            let width = galley.size().x;
            let left = if centred && width < label_rect.width() {
                let middle = item.center().x - width / 2.0;
                egui::lerp(middle..=text_rect.left(), reveal).max(label_rect.left())
            } else {
                label_rect.left()
            };
            // Swift draws the shown name semibold: `pill_font` gives it a real
            // semibold face.
            let at = pos2(left, super::text::cap_top(&galley, Type::Control.size(), item.center().y));
            frame.painter.with_clip_rect(label_rect.intersect(clip)).galley(at, galley, text_color);

            if close_hovered {
                continue;
            }
            if response.drag_started() && !ws.pinned {
                set_dragging(ui.ctx(), Some(Dragging::Pill(index)));
            } else if response.double_clicked() {
                self.renaming = Some(Rename::workspace(ws.id, &ws.name));
            } else if response.clicked() && !active {
                actions.push(ChromeAction::Switch(index));
            } else if response.middle_clicked() && can_close && drag.is_none() {
                actions.push(ChromeAction::AskClose(ws.id));
            }
            let group = frame.items.get(index).and_then(|item| item.group);
            workspace_menu(&response, &frame.cx.model.workspaces, index, group, &frame.groups);
        }
    }

    /// The "»" button listing workspaces scrolled out of view.
    fn overflow_menu(
        &self,
        ui: &mut egui::Ui,
        frame: &Frame,
        more: Rect,
        overflow: &[usize],
        actions: &mut Vec<ChromeAction>,
    ) {
        let tokens = frame.cx.tokens;
        let model = frame.cx.model;
        let response = ui
            .interact(more, egui::Id::unique("workspace-more"), Sense::CLICK)
            .on_hover_text(Type::Body.rich(format!("{} more workspaces", overflow.len())));
        if response.hovered() {
            ui.painter().rect_filled(more, m::CORNER_RADIUS, tokens.hover_strong);
        }
        let waiting = overflow.iter().any(|i| frame.items[*i].activity);
        let color = if waiting { tokens.warning } else { tokens.text_dim };
        paint_icon(ui.painter(), more.center(), Icon::ChevronsRight, IconSize::STANDARD, color);
        let owner = egui::Id::unique("boo.workspace_overflow");
        if response.clicked() {
            let mut menu = ActionMenu::new();
            for &index in overflow {
                let ws = &model.workspaces[index];
                let label = if frame.items[index].activity { format!("{}  •", ws.name) } else { ws.name.clone() };
                menu.add(MenuItem::new("", label), ChromeAction::Switch(index));
            }
            menu.show_for(ui.ctx(), owner, &response);
        }
        if let Some(action) = ActionMenu::<ChromeAction>::take(ui.ctx(), owner) {
            actions.push(action);
        }
    }
}

/// The insertion line, or the stack ring around the target pill.
fn draw_drop(frame: &Frame, drag: Option<&Dragging>, drop: Option<&Target>) {
    let (Some(_), Some(drop)) = (drag, drop) else { return };
    let accent = frame.cx.tokens.accent;
    match drop.show {
        Shown::Line(index) => {
            let x = frame.origin + frame.layout.indicator_x(index);
            let half = m::PILL_HEIGHT / 2.0;
            frame.painter.line_segment(
                [pos2(x, frame.center_y - half), pos2(x, frame.center_y + half)],
                Stroke::new(2.0, accent),
            );
        }
        Shown::Ring(index) => {
            let rect = frame.pill_rect(index).expand(2.5);
            frame.painter.rect_stroke(rect, m::CORNER_RADIUS + 2.5, Stroke::new(2.0, accent), egui::StrokeKind::Middle);
        }
        Shown::Tray(_) => {}
    }
}

/// The dragged pill or header following the pointer.
fn paint_ghost(ctx: &egui::Context, frame: &Frame, drag: &Dragging, pointer: Pos2) {
    let tokens = frame.cx.tokens;
    let (label, width) = match drag {
        Dragging::Pill(index) => {
            let Some(ws) = frame.cx.model.workspaces.get(*index) else { return };
            (ws.name.clone(), frame.layout.widths[*index])
        }
        Dragging::Group(id) => {
            let Some(group) = frame.groups.iter().find(|g| g.id == *id) else { return };
            (group.name.clone(), GROUP_GHOST_WIDTH)
        }
    };
    let rect = Rect::from_center_size(pointer, vec2(width.max(m::MIN_PILL), m::PILL_HEIGHT));
    let font = Type::Control.font();
    let label = drawable(ctx, &font, &label).into_owned();
    super::drag::paint_ghost(ctx, "workspace_bar", rect, m::CORNER_RADIUS, |painter| {
        painter.rect_filled(rect, m::CORNER_RADIUS, alpha(tokens.floating, 0.92));
        painter.rect_stroke(rect, m::CORNER_RADIUS, Stroke::new(1.0, tokens.border), egui::StrokeKind::Inside);
        painter.with_clip_rect(rect.shrink(Space::XS)).text(
            pos2(rect.left() + m::LEAD_IN, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font,
            tokens.text,
        );
    });
}

/// `+`: transparent at rest, a soft fill on hover.
fn plus_button(ui: &mut egui::Ui, painter: &egui::Painter, add: Rect, cx: &Cx, actions: &mut Vec<ChromeAction>) {
    let tokens = cx.tokens;
    let response = ui
        .interact(add, egui::Id::unique("workspace-add"), Sense::CLICK)
        .on_hover_text(Type::Body.rich("New workspace (right-click: open a folder)"));
    let hovered = response.hovered();
    if hovered {
        painter.rect_filled(add, m::CORNER_RADIUS, tokens.hover_strong);
    }
    let ink = alpha(tokens.text, if hovered { 0.9 } else { 0.6 });
    paint_icon(painter, add.center(), Icon::Plus, IconSize::STANDARD, ink);
    if response.secondary_clicked() {
        actions.push(ChromeAction::Run(Action::OpenFolder));
    }
    if response.clicked() {
        actions.push(ChromeAction::NewWorkspace);
    }
}

/// A pill's font: control, a real semibold on the shown pill.
fn pill_font(active: bool) -> FontId {
    if active { Type::ControlStrong } else { Type::Control }.font()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::tokens::Tokens;

    /// WCAG contrast of two opaque colors.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let l = |c: Color32| {
            let rgba = egui::Rgba::from(c);
            0.2126 * rgba.r() + 0.7152 * rgba.g() + 0.0722 * rgba.b()
        };
        let (hi, lo) = (l(a).max(l(b)), l(a).min(l(b)));
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn colored_labels_read_in_light_and_dark_themes() {
        let tints = [Color32::from_rgb(255, 69, 58), Color32::from_rgb(255, 214, 10), Color32::from_rgb(10, 132, 255)];
        for name in ["Boo Dark", "Boo Light"] {
            let theme = boo_app::themes::find(name).clone();
            let plugin = crate::visuals::plugin_theme(&theme, &theme.chrome(), false);
            let tokens = Tokens::from_theme(&plugin);
            for tint in tints {
                let ink = label_color(Some(tint), true, tokens.text, tokens.text_muted);
                assert!(contrast(ink, tokens.tab_active) >= 3.0, "{name}: {tint:?} on the active pill");
                let ink = label_color(Some(tint), false, tokens.text, tokens.text_muted);
                assert!(contrast(ink, tokens.bar) >= 2.0, "{name}: {tint:?} on the bar");
            }
        }
    }
}
