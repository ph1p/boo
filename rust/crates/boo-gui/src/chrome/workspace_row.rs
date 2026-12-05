//! The title bar's workspace row: a pill per workspace after the traffic
//! lights, a "+" that makes a new one, and, when the pills do not fit, a
//! stack of cards on the left that holds the ones left out.
//!
//! [`fit`] decides which pills show (a pure function of their widths); the
//! shown workspace always gets a pill, never only a place in the stack.
//! [`Row`] keeps the measured widths and names between frames, so a frame
//! measures and lays out once without allocating.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use boo_core::workspace::WorkspaceGroup;
use boo_core::Id;
use boo_plugin::style::{paint_icon, Button, Icon, IconSize, Motion, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Galley, Rect, Sense, Stroke, StrokeKind};

use super::drag::{tween_value, Tween};
use super::key_hints;
use super::tab_bar::{paint_pill, Look};
use super::text::{cap_top, drawable};
use super::workspace_menu::{self, group_menu, group_tint, rgb, Choice, Menu};
use super::workspace_ops::WorkspaceOp;
use super::workspace_strip::metrics as strip_metrics;
use super::{ChromeAction, Cx};
use crate::keys::Action;

/// Height of a pill, the stack and the "+".
const HEIGHT: f32 = Size::CONTROL;
/// Between two pills, the stack and the "+".
const GAP: f32 = Space::XS;
/// Inside a pill, before the dot and after the name.
const PAD: f32 = Space::MD;
/// The widest a pill's name gets before it ends in an ellipsis.
const NAME_MAX: f32 = 140.0;
/// The narrowest a lone pill gets in a very narrow window.
const PILL_MIN: f32 = 48.0;
/// How far each card behind the stack's front card peeks out.
const STACK_STEP: f32 = 4.0;
/// Cards behind the front one.
const STACK_DEPTH: usize = 2;
/// The widest the branch chip after the row gets.
const BRANCH_MAX: f32 = 160.0;

/// The narrowest the stack's popup list gets.
const LIST_MIN: f32 = 180.0;

/// Inside a group tray, around its chip and members, on every side.
const TRAY_PAD: f32 = strip_metrics::GROUP_PAD;
/// A tray around this row's pills (shorter than the strip's), so its
/// padding is even all round.
const TRAY_HEIGHT: f32 = HEIGHT + 2.0 * TRAY_PAD;
/// The widest a group chip's name gets before it ends in an ellipsis.
const CHIP_NAME_MAX: f32 = 96.0;
/// A collapsed group chip's member count badge.
const BADGE_HEIGHT: f32 = Space::XL;

/// One slot of the row for [`fit`] and placement: a lone pill, a pill that
/// carries its group's chip, or (a collapsed group) the chip alone or with
/// the shown workspace's pill. The units cover every workspace, in order.
#[derive(Clone, Debug, PartialEq)]
struct Unit {
    /// The workspaces this unit stands for (a collapsed group's hidden
    /// members included).
    members: Range<usize>,
    group: Option<usize>,
    /// The group whose chip leads this unit, and the chip's width.
    chip: Option<(usize, f32)>,
    /// The workspace whose pill this unit draws, if any.
    pill: Option<usize>,
    pill_w: f32,
    /// Everything the unit needs when it is laid out first of its run:
    /// chip, tray padding and pill.
    fit_w: f32,
    /// Whether this is the last unit of its group's run.
    last: bool,
}

/// Fills `out` with the row's units. `group_of` is each workspace's group,
/// `widths` its pill's width, `chips` each group's chip width, `collapsed`
/// each group's state; the shown workspace `active` keeps its pill even in a
/// collapsed group.
#[allow(clippy::too_many_arguments)]
fn build_units(
    out: &mut Vec<Unit>,
    group_of: &[Option<usize>],
    widths: &[f32],
    chips: &[f32],
    collapsed: &[bool],
    active: Option<usize>,
    gap: f32,
    pad: f32,
) {
    out.clear();
    let count = group_of.len();
    let mut i = 0;
    while i < count {
        let Some(g) = group_of[i] else {
            out.push(Unit {
                members: i..i + 1,
                group: None,
                chip: None,
                pill: Some(i),
                pill_w: widths[i],
                fit_w: widths[i],
                last: true,
            });
            i += 1;
            continue;
        };
        let mut j = i + 1;
        while j < count && group_of[j] == Some(g) {
            j += 1;
        }
        let chip = chips[g];
        if collapsed[g] {
            let pill = active.filter(|a| (i..j).contains(a));
            let pill_w = pill.map_or(0.0, |p| widths[p]);
            let between = if pill.is_some() { gap } else { 0.0 };
            out.push(Unit {
                members: i..j,
                group: Some(g),
                chip: Some((g, chip)),
                pill,
                pill_w,
                fit_w: pad + chip + between + pill_w + pad,
                last: true,
            });
        } else {
            for (k, &width) in widths.iter().enumerate().take(j).skip(i) {
                let first = k == i;
                let last = k + 1 == j;
                let lead = if first { pad + chip + gap } else { 0.0 };
                let tail = if last { pad } else { 0.0 };
                out.push(Unit {
                    members: k..k + 1,
                    group: Some(g),
                    chip: first.then_some((g, chip)),
                    pill: Some(k),
                    pill_w: width,
                    fit_w: lead + width + tail,
                    last,
                });
            }
        }
        i = j;
    }
}

/// The workspaces the units in `range` stand for, as one range.
fn members_of(units: &[Unit], range: &Range<usize>) -> Range<usize> {
    match (units.get(range.start), range.end.checked_sub(1).and_then(|e| units.get(e))) {
        (Some(first), Some(last)) if range.start < range.end => first.members.start..last.members.end,
        _ => 0..0,
    }
}

/// Where one unit's chip and pill start.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placed {
    unit: usize,
    chip_x: Option<f32>,
    pill_x: Option<f32>,
}

/// One tray behind a run of units: its group and horizontal extent.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TraySpan {
    group: usize,
    min: f32,
    max: f32,
}

/// The result of [`place`].
#[derive(Debug, Default)]
struct Placement {
    items: Vec<Placed>,
    trays: Vec<TraySpan>,
    /// Where the next item would start: after the last one and a gap.
    next: f32,
}

/// Lays the units in `range` out from `x0`: `gap` between neighbours, and a
/// tray of `pad` around every run of a group's units.
fn place(units: &[Unit], range: Range<usize>, x0: f32, gap: f32, pad: f32, out: &mut Placement) {
    out.items.clear();
    out.trays.clear();
    let mut x = x0;
    let mut prev: Option<(usize, bool)> = None;
    for u in range {
        let unit = &units[u];
        let continues = unit.group.is_some_and(|g| prev == Some((g, false)));
        let mut cursor = x;
        if let (Some(group), false) = (unit.group, continues) {
            out.trays.push(TraySpan { group, min: cursor, max: cursor });
            cursor += pad;
        }
        let chip_x = unit.chip.map(|(_, width)| {
            let at = cursor;
            cursor += width;
            at
        });
        if chip_x.is_some() && unit.pill.is_some() {
            cursor += gap;
        }
        let pill_x = unit.pill.map(|_| {
            let at = cursor;
            cursor += unit.pill_w;
            at
        });
        if let (Some(_), Some(tray)) = (unit.group, out.trays.last_mut()) {
            tray.max = cursor + pad;
        }
        out.items.push(Placed { unit: u, chip_x, pill_x });
        let end = if unit.last && unit.group.is_some() { cursor + pad } else { cursor };
        x = end + gap;
        prev = unit.group.map(|g| (g, unit.last));
    }
    out.next = x;
}

/// The pills that show, as a range of workspace indices; the rest go to the
/// stack. `widths` are the pills' widths, `available` the room for pills,
/// gaps and (on overflow) the stack of width `stack`, each followed by `gap`.
///
/// Everything shows when it fits. Otherwise the stack takes the first
/// workspaces: the row keeps the last ones that fit, or, when the shown
/// workspace `active` would fall in the stack, starts at it. At least one
/// pill always shows.
pub fn fit(widths: &[f32], gap: f32, available: f32, stack: f32, active: Option<usize>) -> Range<usize> {
    let count = widths.len();
    let total: f32 = widths.iter().sum::<f32>() + gap * count.saturating_sub(1) as f32;
    if total <= available {
        return 0..count;
    }
    let room = available - stack - gap;
    let mut start = count;
    let mut used = 0.0;
    while start > 0 {
        let next = used + widths[start - 1] + if start == count { 0.0 } else { gap };
        if next > room && start < count {
            break;
        }
        used = next;
        start -= 1;
    }
    let Some(active) = active.filter(|&a| a < count && a < start) else { return start..count };
    let mut end = active + 1;
    let mut used = widths[active];
    while end < count && used + gap + widths[end] <= room {
        used += gap + widths[end];
        end += 1;
    }
    active..end
}

/// Where one workspace's pill is on its way between its place in the row
/// and the stack's front card, and how opaque it is.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Slot {
    from: Rect,
    to: Rect,
    from_alpha: f32,
    to_alpha: f32,
    start: f64,
    /// It has a pill in the row (`to` is that pill) rather than a place
    /// in the stack.
    shown: bool,
}

impl Slot {
    fn progress(&self, now: f64, duration: f32) -> f32 {
        tween_value(Tween { from: 0.0, to: 1.0, start: self.start }, now, duration)
    }

    fn moving(&self, now: f64, duration: f32) -> bool {
        self.from != self.to && self.progress(now, duration) < 1.0
    }

    /// The rect and opacity at `now`.
    fn at(&self, now: f64, duration: f32) -> (Rect, f32) {
        let t = self.progress(now, duration);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let rect = Rect::from_min_max(
            pos2(mix(self.from.min.x, self.to.min.x), mix(self.from.min.y, self.to.min.y)),
            pos2(mix(self.from.max.x, self.to.max.x), mix(self.from.max.y, self.to.max.y)),
        );
        (rect, mix(self.from_alpha, self.to_alpha))
    }
}

/// The slot after a frame that wants the workspace at `target`, `shown` in
/// the row or in the stack. Moving into or out of the stack glides; a pill
/// that only shifts (the stack grew, the window resized) follows at once.
fn settle(prev: Option<Slot>, target: Rect, shown: bool, now: f64, duration: f32) -> Slot {
    let alpha = if shown { 1.0 } else { 0.0 };
    let rest = Slot { from: target, to: target, from_alpha: alpha, to_alpha: alpha, start: now, shown };
    let Some(prev) = prev else { return rest };
    if prev.to == target && prev.shown == shown {
        return prev;
    }
    if prev.shown == shown && !prev.moving(now, duration) {
        return rest;
    }
    let (from, from_alpha) = prev.at(now, duration);
    Slot { from, to: target, from_alpha, to_alpha: alpha, start: now, shown }
}

/// The stack's front card within its `body`.
fn front_card(body: Rect) -> Rect {
    Rect::from_min_max(pos2(body.left() + STACK_STEP * STACK_DEPTH as f32, body.top()), body.max)
}

/// What the row keeps between frames: per workspace, its pill width and its
/// laid-out name.
#[derive(Debug, Default)]
pub struct Row {
    widths: Vec<f32>,
    names: Vec<Arc<Galley>>,
    pills: Vec<(usize, Rect)>,
    units: Vec<Unit>,
    placement: Placement,
    slots: HashMap<Id, Slot>,
}

/// The insertion index a dragged pill drops at, from the pills' rects.
fn drop_index(pills: &[(usize, Rect)], x: f32, end: usize) -> usize {
    pills.iter().find(|(_, rect)| x < rect.center().x).map_or(end, |&(index, _)| index)
}

/// Where a dragged workspace lands: in the stack of left-out ones, or at an
/// insertion index in the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropTarget {
    Stack,
    Index(usize),
}

/// What the pointer targets: the stack when over it, else the row position.
fn drop_target(pills: &[(usize, Rect)], stack: Option<Rect>, pointer: egui::Pos2, end: usize) -> DropTarget {
    if stack.is_some_and(|rect| rect.contains(pointer)) {
        return DropTarget::Stack;
    }
    DropTarget::Index(drop_index(pills, pointer.x, end))
}

/// The insertion index `to` of the reorder that drops workspace `from` on
/// `target`, or `None` when nothing moves. The stack holds the workspaces
/// before `shown_start`, so a drop on it goes to the front; one already in it
/// stays. `to` counts in the list before the move, so `from` and `from + 1`
/// are the same place.
fn reorder_to(from: usize, target: DropTarget, shown_start: usize) -> Option<usize> {
    let to = match target {
        DropTarget::Stack if from < shown_start => return None,
        DropTarget::Stack => 0,
        DropTarget::Index(to) => to,
    };
    (to != from && to != from + 1).then_some(to)
}

/// The insertion index a dragged list row drops at: before the first row
/// whose middle is below `y`, else after the last. Never above `floor`
/// (the pinned ones stay on top).
fn list_drop(rows: &[(usize, Rect)], y: f32, floor: usize) -> usize {
    let to = rows
        .iter()
        .find(|(_, rect)| y < rect.center().y)
        .map_or_else(|| rows.last().map_or(0, |&(index, _)| index + 1), |&(index, _)| index);
    to.max(floor)
}

/// The lowest insertion index a move may drop at: just past the last pinned
/// workspace.
fn list_floor(pinned: &[bool]) -> usize {
    pinned.iter().rposition(|&p| p).map_or(0, |i| i + 1)
}

/// Where the drop line for insertion index `to` sits: the top of the first
/// row at or past it, else the bottom of the last.
fn list_line_y(rows: &[(usize, Rect)], to: usize) -> f32 {
    rows.iter()
        .find(|&&(index, _)| index >= to)
        .map(|(_, rect)| rect.top())
        .or_else(|| rows.last().map(|(_, rect)| rect.bottom()))
        .unwrap_or_default()
}

/// The insertion index `to` of the reorder that moves stack workspace `index`
/// one place up (`down` false) or down, or `None` at the stack's edge. The
/// stack holds the workspaces before `hidden_end`; pinned ones stay put, so
/// nothing moves onto or off one.
fn stack_move(pinned: &[bool], hidden_end: usize, index: usize, down: bool) -> Option<usize> {
    let free = |i: usize| i < hidden_end && pinned.get(i) == Some(&false);
    if !free(index) {
        return None;
    }
    if down {
        free(index + 1).then_some(index + 2)
    } else {
        index.checked_sub(1).filter(|&up| free(up))
    }
}

/// Draws a group's chip in `rect`: chevron, name and, when collapsed, the
/// count of hidden members. A click collapses or expands the group, a right
/// click opens its menu.
#[allow(clippy::too_many_arguments)]
fn group_chip(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    rect: Rect,
    group: &WorkspaceGroup,
    name: &Arc<Galley>,
    badge: Option<&Arc<Galley>>,
    cx: &Cx,
    occupied: &mut Vec<Rect>,
    actions: &mut Vec<ChromeAction>,
) {
    let tokens = cx.tokens;
    let ctx = ui.ctx().clone();
    let tint = group_tint(group);
    let base = tint.unwrap_or(tokens.text_muted);
    let id = egui::Id::unique(("boo.header.workspace_group", &group.id));
    let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover = ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(&ctx, Motion::HOVER));
    let fill = if tint.is_some() { 0.16 } else { 0.10 } + 0.10 * hover;
    painter.rect_filled(rect, Radius::CONTROL, base.gamma_multiply(fill));

    let mid = rect.center().y;
    let chevron = pos2(rect.left() + Space::SM + IconSize::INLINE / 2.0, mid);
    let icon = if group.is_collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
    paint_icon(painter, chevron, icon, IconSize::INLINE, base);
    let left = chevron.x + IconSize::INLINE / 2.0 + Space::ICON_GAP;
    let ink = if response.hovered() { tokens.text } else { tokens.text_muted };
    painter.galley(pos2(left, cap_top(name, Type::CaptionStrong.size(), mid)), name.clone(), ink);
    if let Some(count) = badge {
        let width = count.size().x.ceil() + Space::MD;
        let pill = Rect::from_min_size(
            pos2(rect.right() - Space::XS - width, mid - BADGE_HEIGHT / 2.0),
            vec2(width, BADGE_HEIGHT),
        );
        painter.rect_filled(pill, BADGE_HEIGHT / 2.0, base.gamma_multiply(0.28));
        let at = pos2(pill.center().x - count.size().x / 2.0, cap_top(count, Type::CaptionStrong.size(), mid));
        painter.galley(at, count.clone(), tokens.text);
    }

    if response.clicked() {
        actions.push(ChromeAction::Workspace(WorkspaceOp::ToggleGroup(group.id.clone())));
    }
    group_menu(&response, group);
    occupied.push(rect);
}

/// A chip's width for a name `name` wide, with the count badge's text width
/// `badge` when the group is collapsed.
fn chip_width(name: f32, badge: Option<f32>) -> f32 {
    let right = if badge.is_some() { Space::XS } else { Space::SM };
    let badge = badge.map_or(0.0, |text| Space::ICON_GAP + text.ceil() + Space::MD);
    (Space::SM + IconSize::INLINE + Space::ICON_GAP + name.ceil() + badge + right).ceil()
}

/// Paints a group's tray behind its chip and members.
fn paint_tray(painter: &egui::Painter, rect: Rect, group: &WorkspaceGroup, cx: &Cx) {
    let tint = group_tint(group);
    let base = tint.unwrap_or(cx.tokens.text_muted);
    let (fill, hairline) = if tint.is_some() { (0.07, 0.26) } else { (0.05, 0.16) };
    painter.rect_filled(rect, strip_metrics::TRAY_RADIUS, base.gamma_multiply(fill));
    painter.rect_stroke(
        rect,
        strip_metrics::TRAY_RADIUS,
        Stroke::new(1.0, base.gamma_multiply(hairline)),
        StrokeKind::Inside,
    );
}

impl Row {
    /// Draws the row in `rect`, laid out within `span` (from clear of the
    /// traffic lights to the room kept after the row for the branch chip).
    /// Adds what it occupies (for the window drag) and the actions of its
    /// clicks; returns where the row ends.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        span: Range<f32>,
        cx: &Cx,
        occupied: &mut Vec<Rect>,
        actions: &mut Vec<ChromeAction>,
    ) -> f32 {
        let model = cx.model;
        let tokens = cx.tokens;
        let ctx = ui.ctx().clone();
        let painter = ui.painter().with_clip_rect(rect);
        let mid = rect.center().y;
        let active = model.active.filter(|&i| i < model.workspaces.len());

        // Measure: one galley per workspace (egui caches the layout).
        self.widths.clear();
        self.names.clear();
        for (index, ws) in model.workspaces.iter().enumerate() {
            let kind = if active == Some(index) { Type::BodyStrong } else { Type::Body };
            let font = kind.font();
            let name = painter.layout_no_wrap(drawable(&ctx, &font, &ws.name).into_owned(), font, tokens.text);
            self.widths.push(PAD + IconSize::INLINE + Space::ICON_GAP + name.size().x.min(NAME_MAX) + PAD);
            self.names.push(name);
        }

        // Groups: a chip per group, then the row's units (pills, with each
        // group's chip leading its first member).
        let groups = cx.core.read_settings(|settings| settings.workspace_groups());
        let group_of = workspace_menu::group_of_each(&model.workspaces, &groups);
        let chip_names: Vec<Arc<Galley>> = groups
            .iter()
            .map(|group| {
                let font = Type::CaptionStrong.font();
                let mut job = egui::text::LayoutJob::simple_singleline(
                    drawable(&ctx, &font, &group.name).into_owned(),
                    font.clone(),
                    tokens.text_muted,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(CHIP_NAME_MAX);
                painter.layout_job(job)
            })
            .collect();
        let badges: Vec<Option<Arc<Galley>>> = groups
            .iter()
            .enumerate()
            .map(|(g, group)| {
                group.is_collapsed.then(|| {
                    let hidden = (0..group_of.len()).filter(|&i| group_of[i] == Some(g) && active != Some(i)).count();
                    painter.layout_no_wrap(hidden.to_string(), Type::CaptionStrong.font(), tokens.text)
                })
            })
            .collect();
        let chip_widths: Vec<f32> = chip_names
            .iter()
            .zip(&badges)
            .map(|(name, badge)| chip_width(name.size().x, badge.as_ref().map(|b| b.size().x)))
            .collect();
        let collapsed: Vec<bool> = groups.iter().map(|group| group.is_collapsed).collect();
        let mut units = std::mem::take(&mut self.units);
        build_units(&mut units, &group_of, &self.widths, &chip_widths, &collapsed, active, GAP, TRAY_PAD);
        let unit_widths: Vec<f32> = units.iter().map(|unit| unit.fit_w).collect();
        let active_unit = active.and_then(|a| units.iter().position(|unit| unit.members.contains(&a)));

        let plus = HEIGHT + GAP;
        let start = span.start;
        let available = (span.end - start - plus).max(0.0);
        let stack_width = |hidden: usize| {
            let label = painter.layout_no_wrap(hidden.to_string(), Type::CaptionStrong.font(), tokens.text_muted);
            (label.size().x + 2.0 * Space::SM).max(HEIGHT) + STACK_STEP * STACK_DEPTH as f32
        };
        // The stack's width depends on its count; two digits are the most
        // that matter, so measure with the widest guess.
        let stack_room = stack_width(model.workspaces.len());
        let mut shown_units = fit(&unit_widths, GAP, available, stack_room, active_unit);
        // A group cut by the stack still names itself: its first shown pill
        // takes the chip, and pills give way on the left until it fits.
        let lead = |unit: &Unit| match (unit.group, unit.chip) {
            (Some(group), None) => Some((group, chip_widths[group], TRAY_PAD + chip_widths[group] + GAP)),
            _ => None,
        };
        let used = |range: &Range<usize>| {
            range.clone().map(|u| unit_widths[u]).sum::<f32>() + GAP * range.len().saturating_sub(1) as f32
        };
        while shown_units.len() > 1
            && Some(shown_units.start) != active_unit
            && lead(&units[shown_units.start])
                .is_some_and(|(_, _, extra)| used(&shown_units) + extra > available - stack_room - GAP)
        {
            shown_units.start += 1;
        }
        if let Some((group, chip, extra)) = units.get(shown_units.start).and_then(lead) {
            let unit = &mut units[shown_units.start];
            unit.chip = Some((group, chip));
            unit.fit_w += extra;
        }
        let shown = members_of(&units, &shown_units);
        let hidden = model.workspaces.len() - shown.len();

        let now = ctx.input(|i| i.time);
        let glide = Motion::secs(&ctx, Motion::SLIDE);
        let mut moving = false;
        let mut drag_from = None;
        let mut stack_rect = None;
        let mut x = start;
        if hidden > 0 {
            let width = stack_width(hidden);
            let body = Rect::from_min_size(pos2(x, mid - HEIGHT / 2.0), vec2(width, HEIGHT));
            // Its front card pulls out of the stack: the workspace just left of the first pill.
            let front = shown.start.checked_sub(1).filter(|&i| model.workspaces.get(i).is_some_and(|ws| !ws.pinned));
            let drag = self.stack(ui, &painter, body, hidden, shown.clone(), cx, front.is_some(), actions);
            if let (Some(from), Some(released)) = (front, drag) {
                drag_from = Some((from, released));
            }
            stack_rect = Some(body);
            occupied.push(body);
            x = body.right() + GAP;
        }

        // Pills; a lone pill shrinks to the room left.
        let room = (available - (x - start)).max(PILL_MIN);
        if let (1, Some(unit)) = (shown_units.len(), units.get_mut(shown_units.start)) {
            let extras = unit.fit_w - unit.pill_w;
            unit.pill_w = unit.pill_w.min((room - extras).max(PILL_MIN));
        }
        let mut placement = std::mem::take(&mut self.placement);
        place(&units, shown_units.clone(), x, GAP, TRAY_PAD, &mut placement);
        x = placement.next;
        self.pills.clear();
        let dragging = ui.ctx().dragged_id();

        // Group trays go behind their chips and pills.
        let tray_top = mid - TRAY_HEIGHT / 2.0;
        for tray in &placement.trays {
            let rect = Rect::from_min_max(pos2(tray.min, tray_top), pos2(tray.max, tray_top + TRAY_HEIGHT));
            paint_tray(&painter, rect, &groups[tray.group], cx);
            occupied.push(rect);
        }

        for placed in &placement.items {
            let unit = &units[placed.unit];
            if let (Some(chip_x), Some((g, width))) = (placed.chip_x, unit.chip) {
                let chip = Rect::from_min_size(pos2(chip_x, mid - HEIGHT / 2.0), vec2(width, HEIGHT));
                group_chip(ui, &painter, chip, &groups[g], &chip_names[g], badges[g].as_ref(), cx, occupied, actions);
            }
            let (Some(index), Some(pill_x)) = (unit.pill, placed.pill_x) else { continue };
            let ws = &model.workspaces[index];
            let pill = Rect::from_min_size(pos2(pill_x, mid - HEIGHT / 2.0), vec2(unit.pill_w, HEIGHT));
            let id = egui::Id::unique(("boo.header.workspace", ws.id));
            let response = ui
                .interact(pill, id, if ws.pinned { Sense::click() } else { Sense::click_and_drag() })
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let is_active = active == Some(index);
            let hover = ctx.animate_bool_with_time(
                id.with("hover"),
                response.hovered() && !is_active,
                Motion::secs(&ctx, Motion::HOVER),
            );
            let slot = settle(self.slots.get(&ws.id).copied(), pill, true, now, glide);
            self.slots.insert(ws.id, slot);
            moving |= slot.moving(now, glide);
            let (draw, alpha) = slot.at(now, glide);
            let mut faded = painter.clone();
            faded.set_opacity(alpha);
            let truncated = paint_workspace(&ctx, &faded, draw, rect, ws, &self.names[index], is_active, hover, cx);

            if super::drag::any_active(&ctx) {
                // A drag elsewhere owns the release.
            } else if response.clicked() && !is_active {
                actions.push(ChromeAction::Switch(index));
            }
            if response.secondary_clicked() {
                let group = group_of.get(index).copied().flatten();
                let mut menu = Menu::new();
                workspace_menu::workspace_items(&mut menu, &model.workspaces, index, group, &groups);
                workspace_menu::show(&ctx, menu);
            }
            if !ws.pinned && (dragging == Some(id) || response.drag_stopped()) {
                drag_from = Some((index, response.drag_stopped()));
            }
            if response.hovered() && !response.dragged() && truncated {
                response.on_hover_text(Type::Body.rich(ws.name.as_str()));
            }
            if let Some(digit) = key_hints::tab_digit(index, model.workspaces.len()) {
                let action = Action::SwitchWorkspace(digit);
                key_hints::register_action(&ctx, pill.intersect(rect), action, model.mac, key_hints::Place::Bottom);
            }
            self.pills.push((index, pill));
            occupied.push(pill);
        }
        self.units = units;
        self.placement = placement;

        // Workspaces on their way into the stack glide and fade into its
        // front card; the rest of the stack needs no pill.
        for (index, ws) in model.workspaces.iter().enumerate() {
            if self.pills.iter().any(|&(i, _)| i == index) {
                continue;
            }
            let Some(body) = stack_rect.filter(|_| !shown.contains(&index)) else {
                self.slots.remove(&ws.id);
                continue;
            };
            let slot = settle(self.slots.get(&ws.id).copied(), front_card(body), false, now, glide);
            self.slots.insert(ws.id, slot);
            moving |= slot.moving(now, glide);
            let (draw, alpha) = slot.at(now, glide);
            if alpha > 0.0 {
                let mut faded = painter.clone();
                faded.set_opacity(alpha);
                paint_workspace(&ctx, &faded, draw, rect, ws, &self.names[index], false, 0.0, cx);
            }
        }
        if self.slots.len() > model.workspaces.len() {
            self.slots.retain(|id, _| model.workspaces.iter().any(|ws| ws.id == *id));
        }
        if moving {
            ctx.request_repaint();
        }

        // Drag to reorder, across the stack too: a line where the pill would
        // land in the row, a highlight on the stack when it would go there.
        if let Some((from, released)) = drag_from {
            if let Some(pointer) = ctx.pointer_interact_pos() {
                if !released {
                    // The dragged workspace follows the pointer: its pill, or,
                    // pulled out of the stack, a pill of its own.
                    let at = match self.pills.iter().find(|&&(index, _)| index == from) {
                        Some(&(_, pill)) => follow(&ctx, pill),
                        None => {
                            let width = self.widths.get(from).copied().unwrap_or(LIST_MIN).max(PILL_MIN);
                            Rect::from_center_size(pointer, vec2(width, HEIGHT))
                        }
                    };
                    if let Some(ws) = model.workspaces.get(from) {
                        paint_ghost(&ctx, at, ws, cx);
                    }
                }
                let target = drop_target(&self.pills, stack_rect, pointer, shown.end);
                let to = reorder_to(from, target, shown.start);
                if released {
                    if let Some(to) = to {
                        actions.push(ChromeAction::Workspace(WorkspaceOp::Reorder { from, to }));
                    }
                } else if let Some(to) = to {
                    if let (DropTarget::Stack, Some(body)) = (target, stack_rect) {
                        painter.rect_filled(body, Radius::CONTROL, tokens.accent.gamma_multiply(0.2));
                        painter.rect_stroke(body, Radius::CONTROL, Stroke::new(1.5, tokens.accent), StrokeKind::Inside);
                    } else {
                        let line_x = self
                            .pills
                            .iter()
                            .find(|&&(index, _)| index == to)
                            .map_or(x - GAP / 2.0, |(_, rect)| rect.left() - GAP / 2.0);
                        let line = Rect::from_center_size(pos2(line_x, mid), vec2(Size::DROP_LINE, HEIGHT));
                        painter.rect_filled(line, Size::DROP_LINE / 2.0, tokens.accent);
                    }
                }
            }
        }

        // The "+": a new workspace, at the row's right end.
        let plus_x = (span.end - HEIGHT).max(x);
        let plus = Rect::from_min_size(pos2(plus_x, mid - HEIGHT / 2.0), vec2(HEIGHT, HEIGHT));
        let tooltip = super::tab_bar::action_tooltip("New Workspace", Action::NewWorkspace);
        let button = Button::icon_only(Icon::Plus).square(HEIGHT, IconSize::INLINE).tooltip(tooltip);
        if ui.put(plus, button).clicked() {
            actions.push(ChromeAction::NewWorkspace);
        }
        key_hints::register_action(&ctx, plus, Action::NewWorkspace, model.mac, key_hints::Place::Bottom);
        occupied.push(plus);

        if let Some(Choice::Do(action)) = take_stack(&ctx) {
            actions.push(action);
        }
        plus.right()
    }

    /// The stack of left-out workspaces: cards peeking out to the left of
    /// a front card with their count. A click lists them in a popup you can
    /// drag rows in to reorder (see `list`); a drag
    /// (when `draggable`) pulls its front card out: returns `Some(released)`
    /// while it is dragged.
    #[allow(clippy::too_many_arguments)]
    fn stack(
        &self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        body: Rect,
        hidden: usize,
        shown: Range<usize>,
        cx: &Cx,
        draggable: bool,
        actions: &mut Vec<ChromeAction>,
    ) -> Option<bool> {
        let tokens = cx.tokens;
        let ctx = ui.ctx().clone();
        let id = egui::Id::unique("boo.header.workspace_stack");
        let sense = if draggable { Sense::click_and_drag() } else { Sense::click() };
        let response = ui.interact(body, id, sense).on_hover_cursor(egui::CursorIcon::PointingHand);
        let hover = ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(&ctx, Motion::HOVER));
        let depth = hidden.min(STACK_DEPTH + 1) - 1;
        let front = front_card(body);
        let stroke = Stroke::new(1.0, tokens.border);
        for d in (1..=depth).rev() {
            let step = STACK_STEP * d as f32;
            let card = front.translate(vec2(-step, 0.0)).shrink2(vec2(0.0, 2.0 * d as f32));
            painter.rect_filled(card, Radius::CONTROL, tokens.raised);
            painter.rect_stroke(card, Radius::CONTROL, stroke, StrokeKind::Inside);
        }
        painter.rect_filled(front, Radius::CONTROL, tokens.raised);
        if hover > 0.0 {
            painter.rect_filled(front, Radius::CONTROL, tokens.tab_hover.gamma_multiply(hover));
        }
        painter.rect_stroke(front, Radius::CONTROL, stroke, StrokeKind::Inside);
        let ink = if response.hovered() { tokens.text } else { tokens.text_muted };
        let label = painter.layout_no_wrap(hidden.to_string(), Type::CaptionStrong.font(), ink);
        let at = pos2(
            front.center().x - label.size().x / 2.0,
            cap_top(&label, Type::CaptionStrong.size(), front.center().y),
        );
        painter.galley(at, label, ink);

        let open_id = id.with("open");
        let mut open = ctx.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        if response.clicked() {
            open = !open;
        }
        if open {
            open = self.list(&ctx, body, shown, cx, actions);
        }
        ctx.data_mut(|d| d.insert_temp(open_id, open));
        let drag =
            (draggable && (ctx.dragged_id() == Some(id) || response.drag_stopped())).then(|| response.drag_stopped());
        if response.hovered() && drag.is_none() {
            let text = if hidden == 1 { "1 more workspace".to_string() } else { format!("{hidden} more workspaces") };
            response.on_hover_text(Type::Body.rich(text));
        }
        drag
    }

    /// The popup under the stack: one row per left-out workspace. A click
    /// switches to it; dragging a row (not a pinned one) reorders, with a
    /// line where it would land. A right click offers Move Up and Down.
    /// Returns whether the popup stays open.
    fn list(
        &self,
        ctx: &egui::Context,
        body: Rect,
        shown: Range<usize>,
        cx: &Cx,
        actions: &mut Vec<ChromeAction>,
    ) -> bool {
        let tokens = cx.tokens;
        let workspaces = &cx.model.workspaces;
        let rows: Vec<usize> = (0..workspaces.len()).filter(|i| !shown.contains(i)).collect();
        let pinned: Vec<bool> = workspaces.iter().map(|ws| ws.pinned).collect();
        let width = rows.iter().filter_map(|&i| self.widths.get(i)).fold(LIST_MIN, |a, &w| a.max(w));
        let mut tops: Vec<(usize, Rect)> = Vec::new();
        let mut drag: Option<(usize, bool)> = None;
        let mut chosen = None;
        let mut menu_for = None;
        let area = egui::Area::new(egui::Id::unique("boo.header.workspace_stack.list"))
            .order(egui::Order::Foreground)
            .fixed_pos(body.left_bottom() + vec2(0.0, Space::XXS))
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(tokens.floating)
                    .stroke(Stroke::new(1.0, tokens.border))
                    .corner_radius(Radius::corners(Radius::ISLAND))
                    .shadow(ctx.global_style().visuals.popup_shadow)
                    .inner_margin(Space::margin(Space::XS))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        for &index in &rows {
                            let ws = &workspaces[index];
                            let (rect, _) = ui.allocate_exact_size(vec2(width, Size::ROW), Sense::hover());
                            let sense = if ws.pinned { Sense::click() } else { Sense::click_and_drag() };
                            let id = egui::Id::unique(("boo.header.workspace_stack.row", ws.id));
                            let response = ui.interact(rect, id, sense).on_hover_cursor(egui::CursorIcon::PointingHand);
                            let dragged = response.dragged();
                            if response.hovered() || dragged {
                                ui.painter().rect_filled(rect, Radius::CONTROL, tokens.hover);
                            }
                            let ink = if dragged { tokens.text_muted } else { tokens.text };
                            let dot = pos2(rect.left() + PAD + IconSize::INLINE / 2.0, rect.center().y);
                            let color = ws.color.map(rgb);
                            if ws.pinned {
                                paint_icon(
                                    ui.painter(),
                                    dot,
                                    Icon::Pin,
                                    IconSize::INLINE,
                                    color.unwrap_or(tokens.text_muted),
                                );
                            } else {
                                ui.painter().circle_filled(dot, Size::DOT / 2.0, color.unwrap_or(tokens.neutral));
                            }
                            let left = dot.x + IconSize::INLINE / 2.0 + Space::ICON_GAP;
                            let font = Type::Body.font();
                            let mut job = egui::text::LayoutJob::simple_singleline(
                                drawable(ctx, &font, &ws.name).into_owned(),
                                font,
                                ink,
                            );
                            job.wrap =
                                egui::text::TextWrapping::truncate_at_width((rect.right() - PAD - left).max(0.0));
                            let galley = ui.painter().layout_job(job);
                            let at = pos2(left, cap_top(&galley, Type::Body.size(), rect.center().y));
                            ui.painter().galley(at, galley, ink);
                            tops.push((index, rect));
                            if dragged || response.drag_stopped() {
                                drag = Some((index, response.drag_stopped()));
                            } else if response.clicked() && !super::drag::any_active(ctx) {
                                chosen = Some(index);
                            }
                            if response.secondary_clicked() {
                                menu_for = Some(index);
                            }
                        }
                    });
            });

        if let Some((from, released)) = drag {
            if let Some(pointer) = ctx.pointer_interact_pos() {
                if let (false, Some(&(_, row)), Some(ws)) =
                    (released, tops.iter().find(|&&(index, _)| index == from), workspaces.get(from))
                {
                    paint_ghost(ctx, follow(ctx, row), ws, cx);
                }
                let to =
                    Some(list_drop(&tops, pointer.y, list_floor(&pinned))).filter(|&to| to != from && to != from + 1);
                if released {
                    if let Some(to) = to {
                        actions.push(ChromeAction::Workspace(WorkspaceOp::Reorder { from, to }));
                    }
                } else if let Some(to) = to {
                    let y = list_line_y(&tops, to);
                    let line =
                        Rect::from_center_size(pos2(area.response.rect.center().x, y), vec2(width, Size::DROP_LINE));
                    ctx.layer_painter(area.response.layer_id).rect_filled(line, Size::DROP_LINE / 2.0, tokens.accent);
                }
            }
        }
        if let Some(index) = menu_for {
            let end = shown.start;
            let mut menu = Menu::new();
            for (label, to) in [
                ("Move Up", stack_move(&pinned, end, index, false)),
                ("Move Down", stack_move(&pinned, end, index, true)),
            ] {
                let op = WorkspaceOp::Reorder { from: index, to: to.unwrap_or(index) };
                menu.add(
                    boo_plugin::menu::MenuItem::new("", label).enabled(to.is_some()),
                    Choice::Do(ChromeAction::Workspace(op)),
                );
            }
            menu.show(ctx, stack_owner());
        }
        if let Some(index) = chosen {
            actions.push(ChromeAction::Switch(index));
            return false;
        }
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !body.contains(p))
        });
        !(outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)))
    }
}

/// Paints a workspace's pill, dot and name in `draw`, the name clipped to
/// `rect`. Returns whether the name is cut short.
#[allow(clippy::too_many_arguments)]
fn paint_workspace(
    ctx: &egui::Context,
    painter: &egui::Painter,
    draw: Rect,
    rect: Rect,
    ws: &crate::workspaces::WorkspaceInfo,
    name: &Arc<Galley>,
    is_active: bool,
    hover: f32,
    cx: &Cx,
) -> bool {
    let tokens = cx.tokens;
    paint_pill(painter, draw, Look { active: is_active, focused: true }, hover, None, cx);
    let (text, kind) =
        if is_active { (tokens.tab_active_text, Type::BodyStrong) } else { (tokens.tab_inactive_text, Type::Body) };
    let dot = pos2(draw.left() + PAD + IconSize::INLINE / 2.0, draw.center().y);
    let ink = ws.color.map(rgb);
    if ws.pinned {
        paint_icon(painter, dot, Icon::Pin, IconSize::INLINE, ink.unwrap_or(tokens.text_muted));
    } else {
        painter.circle_filled(dot, Size::DOT / 2.0, ink.unwrap_or(tokens.neutral));
    }
    let left = dot.x + IconSize::INLINE / 2.0 + Space::ICON_GAP;
    let right = draw.right() - PAD;
    let truncated = name.size().x > right - left;
    let galley = if truncated {
        let font = kind.font();
        let mut job = egui::text::LayoutJob::simple_singleline(drawable(ctx, &font, &ws.name).into_owned(), font, text);
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(0.0));
        painter.layout_job(job)
    } else {
        name.clone()
    };
    let clip = draw.intersect(Rect::everything_left_of(right + 1.0));
    painter.with_clip_rect(clip.intersect(rect)).galley(
        pos2(left, cap_top(&galley, kind.size(), draw.center().y)),
        galley,
        text,
    );
    truncated
}

/// Who owns the stack menu's choice: the row itself, so a switch lands in
/// the same frame's actions.
/// `rect` moved by how far the pointer has travelled since the press.
fn follow(ctx: &egui::Context, rect: Rect) -> Rect {
    let press = ctx.input(|i| i.pointer.press_origin());
    let pointer = ctx.pointer_interact_pos();
    match (press, pointer) {
        (Some(press), Some(pointer)) => rect.translate(pointer - press),
        _ => rect,
    }
}

/// A translucent copy of a workspace's pill at `rect`, above all other chrome.
fn paint_ghost(ctx: &egui::Context, rect: Rect, ws: &crate::workspaces::WorkspaceInfo, cx: &Cx) {
    let tokens = cx.tokens;
    super::drag::paint_ghost(ctx, "workspace_pill", rect, Radius::CONTROL, |painter| {
        painter.rect_filled(rect, Radius::CONTROL, tokens.floating);
        painter.rect_stroke(rect, Radius::CONTROL, Stroke::new(1.0, tokens.border), StrokeKind::Inside);
        let dot = pos2(rect.left() + PAD + IconSize::INLINE / 2.0, rect.center().y);
        let ink = ws.color.map(rgb);
        if ws.pinned {
            paint_icon(painter, dot, Icon::Pin, IconSize::INLINE, ink.unwrap_or(tokens.text_muted));
        } else {
            painter.circle_filled(dot, Size::DOT / 2.0, ink.unwrap_or(tokens.neutral));
        }
        let left = dot.x + IconSize::INLINE / 2.0 + Space::ICON_GAP;
        let font = Type::BodyStrong.font();
        let mut job =
            egui::text::LayoutJob::simple_singleline(drawable(ctx, &font, &ws.name).into_owned(), font, tokens.text);
        job.wrap = egui::text::TextWrapping::truncate_at_width((rect.right() - PAD - left).max(0.0));
        let galley = painter.layout_job(job);
        let at = pos2(left, cap_top(&galley, Type::BodyStrong.size(), rect.center().y));
        painter.galley(at, galley, tokens.text);
    });
}

fn stack_owner() -> egui::Id {
    egui::Id::unique("boo.header.workspace_stack.menu")
}

fn take_stack(ctx: &egui::Context) -> Option<Choice> {
    Menu::take(ctx, stack_owner())
}

/// The room the branch chip after the row keeps: its natural width, at
/// most [`BRANCH_MAX`], and the gap before it.
pub fn branch_room(label_width: f32) -> f32 {
    (IconSize::INLINE + Space::XS + label_width + 2.0 * Space::SM).min(BRANCH_MAX) + Space::MD
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: [f32; 5] = [60.0, 70.0, 80.0, 50.0, 90.0];

    #[test]
    fn everything_shows_when_it_fits() {
        // 350 of pills + 4 gaps of 4.
        assert_eq!(fit(&W, 4.0, 366.0, 30.0, Some(0)), 0..5);
        assert_eq!(fit(&[], 4.0, 0.0, 30.0, None), 0..0);
        assert_eq!(fit(&W[..1], 4.0, 60.0, 30.0, Some(0)), 0..1);
    }

    #[test]
    fn overflow_stacks_the_first_workspaces() {
        // Room for pills: 300 - 30 - 4 = 266: 90 + 50 + 80 + 2 gaps = 228,
        // with 70 + gap it is 302.
        assert_eq!(fit(&W, 4.0, 300.0, 30.0, Some(4)), 2..5);
        assert_eq!(fit(&W, 4.0, 300.0, 30.0, None), 2..5);
    }

    #[test]
    fn the_shown_workspace_never_hides_in_the_stack() {
        // Workspace 0 would be stacked: the row starts at it instead.
        // 60 + 70 + 80 + 2 gaps = 218 <= 266; + 50 + gap = 272 > 266.
        assert_eq!(fit(&W, 4.0, 300.0, 30.0, Some(0)), 0..3);
        assert_eq!(fit(&W, 4.0, 300.0, 30.0, Some(1)), 1..4);
        // Already in the row: unchanged.
        assert_eq!(fit(&W, 4.0, 300.0, 30.0, Some(3)), 2..5);
    }

    #[test]
    fn one_pill_always_shows() {
        assert_eq!(fit(&W, 4.0, 10.0, 30.0, None), 4..5);
        assert_eq!(fit(&W, 4.0, 10.0, 30.0, Some(1)), 1..2);
        assert_eq!(fit(&W, 4.0, 0.0, 30.0, Some(4)), 4..5);
    }

    #[test]
    fn the_shown_workspace_out_of_range_is_ignored() {
        assert_eq!(fit(&W, 4.0, 300.0, 30.0, Some(9)), 2..5);
    }

    #[test]
    fn a_drop_lands_before_the_first_pill_past_the_pointer() {
        let pills = [
            (2, Rect::from_min_size(pos2(0.0, 0.0), vec2(40.0, 10.0))),
            (3, Rect::from_min_size(pos2(44.0, 0.0), vec2(40.0, 10.0))),
        ];
        assert_eq!(drop_index(&pills, 5.0, 4), 2);
        assert_eq!(drop_index(&pills, 30.0, 4), 3);
        assert_eq!(drop_index(&pills, 80.0, 4), 4);
    }

    #[test]
    fn a_pointer_over_the_stack_targets_it() {
        let pills = [(3, Rect::from_min_size(pos2(44.0, 0.0), vec2(40.0, 10.0)))];
        let stack = Rect::from_min_size(pos2(0.0, 0.0), vec2(30.0, 10.0));
        assert_eq!(drop_target(&pills, Some(stack), pos2(10.0, 5.0), 4), DropTarget::Stack);
        assert_eq!(drop_target(&pills, Some(stack), pos2(80.0, 5.0), 4), DropTarget::Index(4));
        assert_eq!(drop_target(&pills, Some(stack), pos2(50.0, 5.0), 4), DropTarget::Index(3));
        assert_eq!(drop_target(&pills, None, pos2(10.0, 5.0), 4), DropTarget::Index(3));
    }

    #[test]
    fn a_pill_dropped_on_the_stack_goes_to_the_front() {
        assert_eq!(reorder_to(4, DropTarget::Stack, 2), Some(0));
        assert_eq!(reorder_to(2, DropTarget::Stack, 2), Some(0));
        // Already in the stack: stays.
        assert_eq!(reorder_to(1, DropTarget::Stack, 2), None);
        assert_eq!(reorder_to(0, DropTarget::Stack, 2), None);
    }

    #[test]
    fn the_front_card_dropped_in_the_row_moves_there() {
        // Front card of a stack of 2 is workspace 1; the row starts at 2.
        assert_eq!(reorder_to(1, DropTarget::Index(4), 2), Some(4));
        assert_eq!(reorder_to(1, DropTarget::Index(3), 2), Some(3));
        // Its own place: before the first pill, or on the stack.
        assert_eq!(reorder_to(1, DropTarget::Index(2), 2), None);
        assert_eq!(reorder_to(1, DropTarget::Stack, 2), None);
    }

    #[test]
    fn a_stack_workspace_moves_one_place_within_the_stack() {
        let pinned = [false, false, false, false];
        assert_eq!(stack_move(&pinned, 3, 1, false), Some(0));
        assert_eq!(stack_move(&pinned, 3, 1, true), Some(3));
        assert_eq!(stack_move(&pinned, 3, 0, false), None);
        assert_eq!(stack_move(&pinned, 3, 2, true), None);
        assert_eq!(stack_move(&pinned, 3, 3, false), None);
    }

    #[test]
    fn pinned_workspaces_stay_fixed_in_the_stack() {
        let pinned = [true, false, false, true];
        assert_eq!(stack_move(&pinned, 4, 0, true), None);
        assert_eq!(stack_move(&pinned, 4, 1, false), None);
        assert_eq!(stack_move(&pinned, 4, 1, true), Some(3));
        assert_eq!(stack_move(&pinned, 4, 2, true), None);
        assert_eq!(stack_move(&pinned, 4, 2, false), Some(1));
    }

    fn list_rows() -> Vec<(usize, Rect)> {
        // Rows 1, 2 and 4 hide; each 20 tall from y = 0.
        [1, 2, 4]
            .iter()
            .enumerate()
            .map(|(n, &i)| (i, Rect::from_min_size(pos2(0.0, n as f32 * 20.0), vec2(100.0, 20.0))))
            .collect()
    }

    #[test]
    fn a_list_drop_lands_before_the_row_below_the_pointer() {
        let rows = list_rows();
        assert_eq!(list_drop(&rows, 5.0, 0), 1);
        assert_eq!(list_drop(&rows, 15.0, 0), 2);
        assert_eq!(list_drop(&rows, 35.0, 0), 4);
        assert_eq!(list_drop(&rows, 100.0, 0), 5);
    }

    #[test]
    fn a_list_drop_never_goes_above_the_pinned() {
        assert_eq!(list_drop(&list_rows(), 0.0, 2), 2);
        assert_eq!(list_floor(&[true, true, false, false]), 2);
        assert_eq!(list_floor(&[false, false]), 0);
    }

    #[test]
    fn the_list_line_sits_at_the_insertion_row() {
        let rows = list_rows();
        assert_eq!(list_line_y(&rows, 2), 20.0);
        assert_eq!(list_line_y(&rows, 3), 40.0);
        assert_eq!(list_line_y(&rows, 5), 60.0);
    }

    /// Five workspaces: 0 alone, 1-2 in group 0, 3-4 in group 1.
    fn grouped(collapsed: [bool; 2], active: Option<usize>) -> Vec<Unit> {
        let group_of = [None, Some(0), Some(0), Some(1), Some(1)];
        let mut units = Vec::new();
        build_units(&mut units, &group_of, &[50.0; 5], &[30.0, 30.0], &collapsed, active, 4.0, 2.0);
        units
    }

    #[test]
    fn expanded_groups_give_each_member_a_unit_and_the_first_a_chip() {
        let units = grouped([false, false], None);
        assert_eq!(units.len(), 5);
        assert_eq!(units[1].chip, Some((0, 30.0)));
        assert_eq!(units[2].chip, None);
        // Chip, gap and pill, with the tray's padding on the left.
        assert_eq!(units[1].fit_w, 2.0 + 30.0 + 4.0 + 50.0);
        assert_eq!(units[2].fit_w, 50.0 + 2.0);
        assert_eq!(members_of(&units, &(1..3)), 1..3);
    }

    #[test]
    fn a_collapsed_group_is_a_chip_that_keeps_only_the_shown_pill() {
        let units = grouped([true, false], None);
        assert_eq!(units.len(), 4);
        assert_eq!((units[1].members.clone(), units[1].pill), (1..3, None));
        assert_eq!(units[1].fit_w, 2.0 + 30.0 + 2.0);
        let units = grouped([true, false], Some(2));
        assert_eq!(units[1].pill, Some(2));
        assert_eq!(units[1].fit_w, 2.0 + 30.0 + 4.0 + 50.0 + 2.0);
        assert_eq!(members_of(&units, &(0..2)), 0..3);
        assert_eq!(members_of(&units, &(0..0)), 0..0);
    }

    #[test]
    fn a_tray_wraps_its_run_and_neighbours_keep_the_gap() {
        let units = grouped([false, false], None);
        let mut out = Placement::default();
        place(&units, 0..5, 0.0, 4.0, 2.0, &mut out);
        // Pill 0 is 0..50; tray 0 starts at 54: pad, chip 30, gap, pill 50,
        // gap, pill 50, pad.
        assert_eq!(out.trays.len(), 2);
        assert_eq!(
            out.trays[0],
            TraySpan { group: 0, min: 54.0, max: 54.0 + 2.0 + 30.0 + 4.0 + 50.0 + 4.0 + 50.0 + 2.0 }
        );
        assert_eq!(out.items[1].chip_x, Some(56.0));
        assert_eq!(out.items[1].pill_x, Some(90.0));
        assert_eq!(out.items[2].pill_x, Some(144.0));
        assert_eq!(out.trays[1].min, out.trays[0].max + 4.0);
        assert_eq!(out.next, out.trays[1].max + 4.0);
    }

    #[test]
    fn a_collapsed_tray_holds_the_chip_alone() {
        let units = grouped([true, false], None);
        let mut out = Placement::default();
        place(&units, 1..2, 10.0, 4.0, 2.0, &mut out);
        assert_eq!(out.items[0], Placed { unit: 1, chip_x: Some(12.0), pill_x: None });
        assert_eq!(out.trays, vec![TraySpan { group: 0, min: 10.0, max: 10.0 + 2.0 + 30.0 + 2.0 }]);
    }

    #[test]
    fn the_branch_chip_keeps_at_most_its_cap() {
        assert_eq!(branch_room(1000.0), BRANCH_MAX + Space::MD);
        assert!(branch_room(20.0) < BRANCH_MAX);
    }

    fn at(x: f32) -> Rect {
        Rect::from_min_size(pos2(x, 0.0), vec2(40.0, 20.0))
    }

    #[test]
    fn a_new_workspace_appears_in_place() {
        let slot = settle(None, at(50.0), true, 1.0, 0.15);
        assert_eq!(slot.at(1.0, 0.15), (at(50.0), 1.0));
        assert!(!slot.moving(1.0, 0.15));
    }

    #[test]
    fn a_pill_leaving_the_row_glides_into_the_stack_and_fades() {
        let shown = settle(None, at(50.0), true, 0.0, 0.15);
        let leaving = settle(Some(shown), at(0.0), false, 1.0, 0.15);
        assert_eq!(leaving.at(1.0, 0.15), (at(50.0), 1.0));
        let (mid, alpha) = leaving.at(1.05, 0.15);
        assert!(mid.min.x > 0.0 && mid.min.x < 50.0 && alpha > 0.0 && alpha < 1.0);
        assert_eq!(leaving.at(1.15, 0.15), (at(0.0), 0.0));
    }

    #[test]
    fn a_pill_entering_the_row_grows_out_of_the_stack() {
        let hidden = settle(None, at(0.0), false, 0.0, 0.15);
        let entering = settle(Some(hidden), at(50.0), true, 1.0, 0.15);
        assert_eq!(entering.at(1.0, 0.15), (at(0.0), 0.0));
        assert_eq!(entering.at(2.0, 0.15), (at(50.0), 1.0));
    }

    #[test]
    fn a_settled_pill_that_only_shifts_snaps() {
        let shown = settle(None, at(50.0), true, 0.0, 0.15);
        let shifted = settle(Some(shown), at(70.0), true, 1.0, 0.15);
        assert_eq!(shifted.at(1.0, 0.15), (at(70.0), 1.0));
    }

    #[test]
    fn a_pill_turned_around_mid_glide_continues_from_where_it_is() {
        let hidden = settle(None, at(0.0), false, 0.0, 0.15);
        let entering = settle(Some(hidden), at(50.0), true, 1.0, 0.15);
        let (here, alpha) = entering.at(1.05, 0.15);
        let back = settle(Some(entering), at(0.0), false, 1.05, 0.15);
        assert_eq!(back.at(1.05, 0.15), (here, alpha));
    }

    #[test]
    fn reduced_motion_snaps_the_glide() {
        let shown = settle(None, at(50.0), true, 0.0, 0.0);
        let leaving = settle(Some(shown), at(0.0), false, 1.0, 0.0);
        assert_eq!(leaving.at(1.0, 0.0), (at(0.0), 0.0));
    }
}
