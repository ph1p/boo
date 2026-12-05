//! The title bar's workspace row: a pill per workspace after the traffic
//! lights, a "+" that makes a new one, and, when the pills do not fit, a
//! stack of cards on the left that holds the ones left out.
//!
//! [`fit`] decides which pills show (a pure function of their widths); the
//! shown workspace always gets a pill, never only a place in the stack.
//! [`Row`] keeps the measured widths and names between frames, so a frame
//! measures and lays out once without allocating.

use std::ops::Range;
use std::sync::Arc;

use boo_plugin::style::{paint_icon, Button, Icon, IconSize, Motion, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Galley, Rect, Sense, Stroke, StrokeKind};

use super::tab_bar::{paint_pill, Look};
use super::text::{cap_top, drawable};
use super::workspace_menu::{self, rgb, Choice, Menu};
use super::workspace_ops::WorkspaceOp;
use super::{ChromeAction, Cx};
use crate::keys::Action;

/// Height of a pill, the stack and the "+" (the pane tab bar's pill).
const HEIGHT: f32 = Size::CONTROL_SM;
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

/// What the row keeps between frames: per workspace, its pill width and its
/// laid-out name.
#[derive(Debug, Default)]
pub struct Row {
    widths: Vec<f32>,
    names: Vec<Arc<Galley>>,
    pills: Vec<(usize, Rect)>,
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

        let plus = HEIGHT + GAP;
        let start = span.start;
        let available = (span.end - start - plus).max(0.0);
        let hidden_count = |range: &Range<usize>| model.workspaces.len() - range.len();
        let stack_width = |hidden: usize| {
            let label = painter.layout_no_wrap(hidden.to_string(), Type::CaptionStrong.font(), tokens.text_muted);
            (label.size().x + 2.0 * Space::SM).max(HEIGHT) + STACK_STEP * STACK_DEPTH as f32
        };
        // The stack's width depends on its count; two digits are the most
        // that matter, so measure with the widest guess.
        let shown = fit(&self.widths, GAP, available, stack_width(model.workspaces.len()), active);
        let hidden = hidden_count(&shown);

        let mut drag_from = None;
        let mut stack_rect = None;
        let mut x = start;
        if hidden > 0 {
            let width = stack_width(hidden);
            let body = Rect::from_min_size(pos2(x, mid - HEIGHT / 2.0), vec2(width, HEIGHT));
            // Its front card pulls out of the stack: the workspace just left of the first pill.
            let front = shown.start.checked_sub(1).filter(|&i| model.workspaces.get(i).is_some_and(|ws| !ws.pinned));
            let drag = self.stack(ui, &painter, body, hidden, shown.clone(), cx, front.is_some());
            if let (Some(from), Some(released)) = (front, drag) {
                drag_from = Some((from, released));
            }
            stack_rect = Some(body);
            occupied.push(body);
            x = body.right() + GAP;
        }

        // Pills; a lone pill shrinks to the room left.
        let room = (available - (x - start)).max(PILL_MIN);
        self.pills.clear();
        let dragging = ui.ctx().dragged_id();
        for index in shown.clone() {
            let ws = &model.workspaces[index];
            let width = if shown.len() == 1 { self.widths[index].min(room) } else { self.widths[index] };
            let pill = Rect::from_min_size(pos2(x, mid - HEIGHT / 2.0), vec2(width, HEIGHT));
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
            paint_pill(&painter, pill, Look { active: is_active, focused: true }, hover, None, cx);
            let (text, kind) = if is_active {
                (tokens.tab_active_text, Type::BodyStrong)
            } else {
                (tokens.tab_inactive_text, Type::Body)
            };
            let dot = pos2(pill.left() + PAD + IconSize::INLINE / 2.0, mid);
            let ink = ws.color.map(rgb);
            if ws.pinned {
                paint_icon(&painter, dot, Icon::Pin, IconSize::INLINE, ink.unwrap_or(tokens.text_muted));
            } else {
                painter.circle_filled(dot, Size::DOT / 2.0, ink.unwrap_or(tokens.neutral));
            }
            let left = dot.x + IconSize::INLINE / 2.0 + Space::ICON_GAP;
            let right = pill.right() - PAD;
            let name = &self.names[index];
            let truncated = name.size().x > right - left;
            let galley = if truncated {
                // Too long: the name ends in an ellipsis.
                let font = kind.font();
                let mut job =
                    egui::text::LayoutJob::simple_singleline(drawable(&ctx, &font, &ws.name).into_owned(), font, text);
                job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(0.0));
                painter.layout_job(job)
            } else {
                name.clone()
            };
            let clip = pill.intersect(Rect::everything_left_of(right + 1.0));
            painter.with_clip_rect(clip.intersect(rect)).galley(
                pos2(left, cap_top(&galley, kind.size(), mid)),
                galley,
                text,
            );

            if super::drag::any_active(&ctx) {
                // A drag elsewhere owns the release.
            } else if response.clicked() && !is_active {
                actions.push(ChromeAction::Switch(index));
            }
            if response.secondary_clicked() {
                let groups = cx.core.read_settings(|settings| settings.workspace_groups());
                let group = workspace_menu::group_of_each(&model.workspaces, &groups).get(index).copied().flatten();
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
            self.pills.push((index, pill));
            occupied.push(pill);
            x = pill.right() + GAP;
        }

        // Drag to reorder, across the stack too: a line where the pill would
        // land in the row, a highlight on the stack when it would go there.
        if let Some((from, released)) = drag_from {
            if let Some(pointer) = ctx.pointer_interact_pos() {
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

        // The "+": a new workspace.
        let plus = Rect::from_min_size(pos2(x, mid - HEIGHT / 2.0), vec2(HEIGHT, HEIGHT));
        let tooltip = super::tab_bar::action_tooltip("New Workspace", Action::NewWorkspace);
        let button = Button::icon_only(Icon::Plus).square(HEIGHT, IconSize::INLINE).tooltip(tooltip);
        if ui.put(plus, button).clicked() {
            actions.push(ChromeAction::NewWorkspace);
        }
        occupied.push(plus);

        if let Some(Choice::Do(action)) = take_stack(&ctx) {
            actions.push(action);
        }
        plus.right()
    }

    /// The stack of left-out workspaces: cards peeking out to the left of
    /// a front card with their count. A click lists them in a menu; a drag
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
    ) -> Option<bool> {
        let tokens = cx.tokens;
        let ctx = ui.ctx().clone();
        let id = egui::Id::unique("boo.header.workspace_stack");
        let sense = if draggable { Sense::click_and_drag() } else { Sense::click() };
        let response = ui.interact(body, id, sense).on_hover_cursor(egui::CursorIcon::PointingHand);
        let hover = ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(&ctx, Motion::HOVER));
        let depth = hidden.min(STACK_DEPTH + 1) - 1;
        let front = Rect::from_min_max(pos2(body.left() + STACK_STEP * STACK_DEPTH as f32, body.top()), body.max);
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

        if response.clicked() {
            let mut menu = Menu::new();
            for (index, ws) in cx.model.workspaces.iter().enumerate() {
                if shown.contains(&index) {
                    continue;
                }
                let mut item = boo_plugin::menu::MenuItem::new("", &ws.name);
                if index < 9 {
                    item = item.shortcut(format!("Primary+{}", index + 1));
                }
                menu.add(item, Choice::Do(ChromeAction::Switch(index)));
            }
            let pinned: Vec<bool> = cx.model.workspaces.iter().map(|ws| ws.pinned).collect();
            let end = shown.start;
            let moves = |i: usize| (stack_move(&pinned, end, i, false), stack_move(&pinned, end, i, true));
            if (0..end).any(|i| moves(i) != (None, None)) {
                menu.separator();
                menu.submenu("Reorder", |menu| {
                    for (index, ws) in cx.model.workspaces.iter().enumerate().take(end) {
                        let (up, down) = moves(index);
                        if up.is_none() && down.is_none() {
                            continue;
                        }
                        menu.submenu(&ws.name, |menu| {
                            for (label, to) in [("Move Up", up), ("Move Down", down)] {
                                let op = WorkspaceOp::Reorder { from: index, to: to.unwrap_or(index) };
                                menu.add(
                                    boo_plugin::menu::MenuItem::new("", label).enabled(to.is_some()),
                                    Choice::Do(ChromeAction::Workspace(op)),
                                );
                            }
                        });
                    }
                });
            }
            menu.show(&ctx, stack_owner());
        }
        let drag =
            (draggable && (ctx.dragged_id() == Some(id) || response.drag_stopped())).then(|| response.drag_stopped());
        if response.hovered() && drag.is_none() {
            let text = if hidden == 1 { "1 more workspace".to_string() } else { format!("{hidden} more workspaces") };
            response.on_hover_text(Type::Body.rich(text));
        }
        drag
    }
}

/// Who owns the stack menu's choice: the row itself, so a switch lands in
/// the same frame's actions.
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

    #[test]
    fn the_branch_chip_keeps_at_most_its_cap() {
        assert_eq!(branch_room(1000.0), BRANCH_MAX + Space::MD);
        assert!(branch_room(20.0) < BRANCH_MAX);
    }
}
