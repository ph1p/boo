//! Dragging tabs, shared by both tab bars, on the [`DragController`]. A bar
//! reports each pane's geometry, arms a drag from a tab's response, asks
//! [`offsets`] where its tabs slide and [`autoscroll`] how far its strip
//! scrolls; [`finish`] runs once a frame after every pane drew: it resolves
//! the drop target with [`boo_core::tab_drop`], paints the landing (an
//! insertion line, an "into" fill or a pane's split preview) and the ghost,
//! and on release answers with the move.
//!
//! Workspaces are targets too: the sidebar rows and the strip's pills
//! publish themselves ([`publish_workspace`]). Dropping a tab on one moves
//! it to that workspace; resting on one for [`drag::HOVER_SWITCH_SECS`]
//! shows it, so the tab can land in its panes (Swift's
//! `onWorkspaceHover`). A drop outside every target, or Escape, cancels and
//! the tab slides back. Boo has no tab windows to tear a tab off into.

use boo_core::tab_drop::{resolve_drop, DropQuery, DropTarget, DropZone, PaneGeometry, TabSlot};
use boo_core::{Id, PaneDirection, Rect};
use boo_plugin::style::{Radius, Size, Space};
use eframe::egui::{self, pos2, vec2, CursorIcon, LayerId, Order, Stroke};

use super::drag::{self, DragController, Dwell, Step};
use super::tab_bar::Face;
use super::tab_ops::TabOp;
use super::{ChromeAction, Cx};

/// The tab being dragged.
#[derive(Clone, Debug, PartialEq)]
pub struct Dragged {
    pub tab: Id,
    pub pane: Id,
    pub index: usize,
    pub face: Face,
}

fn controller() -> DragController<Dragged> {
    DragController::new("tab")
}

fn state_id() -> egui::Id {
    egui::Id::unique("boo.tab_drag")
}

/// What the bars and workspace lists published this frame, and what the
/// last frame resolved.
#[derive(Clone, Debug, Default)]
struct Targets {
    /// Tab strips the bars drew this frame.
    drawn: Vec<Drawn>,
    /// Workspace rows and pills drawn this frame: index and rect.
    workspaces: Vec<(usize, egui::Rect)>,
    /// Where the last frame's drop would land, for the bars' slide.
    landing: Option<DropTarget>,
    /// The workspace the pointer rests on.
    dwell: Option<Dwell<usize>>,
}

fn with<T>(ctx: &egui::Context, f: impl FnOnce(&mut Targets) -> T) -> T {
    ctx.data_mut(|data| f(data.get_temp_mut_or_default::<Targets>(state_id())))
}

/// Whether a tab is being dragged (or slides back).
pub fn is_dragging(ctx: &egui::Context) -> bool {
    controller().dragged(ctx).is_some()
}

/// The tab being dragged; its strip leaves its place empty.
pub fn dragged_tab(ctx: &egui::Context) -> Option<Id> {
    controller().dragged(ctx).map(|dragged| dragged.tab)
}

/// The widest a dragged tab's ghost gets.
const PREVIEW_WIDTH: f32 = 200.0;

/// Arms a drag of a tab from its response (pressed this frame).
pub fn track(response: &egui::Response, pane: Id, index: usize, tab: Id, face: Face) {
    // A tab as wide as its pane (a panel's header) drags a small pill.
    let preview = egui::vec2(PREVIEW_WIDTH, response.rect.height());
    controller().arm_preview(response, Dragged { tab, pane, index, face }, preview);
}

/// Reports a workspace target (a sidebar row, a strip pill): a tab dropped
/// on it moves there; resting on it shows that workspace.
pub fn publish_workspace(ctx: &egui::Context, index: usize, rect: egui::Rect) {
    if is_dragging(ctx) {
        with(ctx, |targets| targets.workspaces.push((index, rect)));
    }
}

/// [`publish_workspace`] for the workspace strip's pills.
pub fn publish_pill(ctx: &egui::Context, index: usize, rect: egui::Rect) {
    publish_workspace(ctx, index, rect);
}

pub fn to_core(rect: egui::Rect) -> Rect {
    Rect::new(rect.left() as f64, rect.top() as f64, rect.width() as f64, rect.height() as f64)
}

fn to_egui(rect: Rect) -> egui::Rect {
    egui::Rect::from_min_size(pos2(rect.x as f32, rect.y as f32), vec2(rect.width as f32, rect.height as f32))
}

/// A pane's tab strip as a bar drew it; its body comes from the model's
/// pane areas in [`finish`].
#[derive(Clone, Debug)]
struct Drawn {
    pane: Id,
    bar: Rect,
    slots: Vec<TabSlot>,
    tab_count: usize,
    vertical: bool,
}

/// Records where a bar drew a pane's tabs: the strip and each visible
/// tab's index and rect, before any slide.
pub fn record(
    ctx: &egui::Context,
    pane: &boo_core::pane::Pane,
    bar: egui::Rect,
    slots: Vec<(usize, egui::Rect)>,
    vertical: bool,
) {
    if !is_dragging(ctx) {
        return;
    }
    let crew = |index: usize| pane.group(pane.tabs()[index].group_id).is_some_and(|group| group.is_crew());
    let slots =
        slots.into_iter().map(|(index, rect)| TabSlot { index, rect: to_core(rect), in_crew: crew(index) }).collect();
    let drawn = Drawn { pane: pane.id, bar: to_core(bar), slots, tab_count: pane.tabs().len(), vertical };
    with(ctx, |targets| targets.drawn.push(drawn));
}

/// The positions in a strip showing `indices` (tab indices, in order) that
/// the drag leaves (`source`) and lands before (`insert`).
fn strip_positions(
    indices: &[usize],
    pane: Id,
    dragged: &Dragged,
    landing: Option<DropTarget>,
) -> (Option<usize>, Option<usize>) {
    let source = (dragged.pane == pane).then(|| indices.iter().position(|&i| i == dragged.index)).flatten();
    let insert = landing.and_then(|target| match target.zone {
        DropZone::Insert(index) if target.pane == pane => {
            Some(indices.iter().position(|&i| i >= index).unwrap_or(indices.len()))
        }
        _ => None,
    });
    (source, insert)
}

/// How far each of a strip's tabs (`(index, id)`, in order) slides along it
/// this frame while a tab drags: apart to open the landing slot, together
/// to close the dragged tab's place, back on a cancel. `gap`: one tab's
/// length along the strip.
pub fn offsets(ctx: &egui::Context, pane: Id, tabs: &[(usize, Id)], gap: f32) -> Vec<f32> {
    let control = controller();
    let Some(dragged) = control.dragged(ctx) else { return vec![0.0; tabs.len()] };
    let indices: Vec<usize> = tabs.iter().map(|(index, _)| *index).collect();
    let targets = if control.returning(ctx) {
        vec![0.0; tabs.len()]
    } else {
        let landing = with(ctx, |targets| targets.landing);
        let (source, insert) = strip_positions(&indices, pane, &dragged, landing);
        drag::slide_offsets(tabs.len(), source, insert, gap)
    };
    tabs.iter()
        .zip(targets)
        .map(|((_, id), target)| match control.anim_id(ctx, *id) {
            Some(anim) => drag::animate(ctx, anim, target),
            None => target,
        })
        .collect()
}

/// How far a strip spanning `bar` scrolls this frame while a tab is
/// dragged near its ends (`vertical`: along y).
pub fn autoscroll(ctx: &egui::Context, bar: egui::Rect, vertical: bool) -> f32 {
    if controller().dragging(ctx).is_none() {
        return 0.0;
    }
    let (pointer, dt) = ctx.input(|i| (i.pointer.latest_pos(), i.stable_dt.min(0.1)));
    let Some(pointer) = pointer.filter(|p| bar.contains(*p)) else { return 0.0 };
    let (pos, range) = if vertical { (pointer.y, bar.y_range()) } else { (pointer.x, bar.x_range()) };
    let velocity = drag::autoscroll_velocity(pos, range.min, range.max, drag::AUTOSCROLL_BAND, drag::AUTOSCROLL_MAX);
    if velocity != 0.0 {
        ctx.request_repaint();
    }
    velocity * dt
}

/// Joins each drawn strip with its pane's body.
fn geometry(drawn: Vec<Drawn>, areas: &[super::PaneArea]) -> Vec<PaneGeometry> {
    drawn
        .into_iter()
        .filter_map(|drawn| {
            let body = to_core(areas.iter().find(|area| area.pane == drawn.pane)?.body);
            Some(PaneGeometry {
                pane: drawn.pane,
                frame: union(drawn.bar, body),
                bar: drawn.bar,
                body,
                slots: drawn.slots,
                tab_count: drawn.tab_count,
                vertical: drawn.vertical,
            })
        })
        .collect()
}

fn union(a: Rect, b: Rect) -> Rect {
    to_core(to_egui(a).union(to_egui(b)))
}

/// The action a drop of `dragged` on `target` asks for.
fn drop_action(dragged: &Dragged, target: DropTarget) -> ChromeAction {
    let tab = dragged.tab;
    let op = match target.zone {
        DropZone::Insert(index) => TabOp::MoveTab { tab, to_pane: target.pane, index: Some(index) },
        DropZone::Center => TabOp::MoveTab { tab, to_pane: target.pane, index: None },
        DropZone::Group(index) => TabOp::GroupTabs { pane: target.pane, source: dragged.index, target: index },
        DropZone::SwapPanes => TabOp::SwapPanes(dragged.pane, target.pane),
        zone => {
            let (direction, whole_workspace) = zone.split_placement().unwrap_or((PaneDirection::Right, false));
            TabOp::SplitWithTab { tab, pane: target.pane, direction, whole_workspace }
        }
    };
    ChromeAction::Tab(op)
}

/// The action a drop on workspace `index` asks for: a move, unless the tab
/// is there already.
fn workspace_drop(dragged: &Dragged, index: usize, holds_tab: bool) -> Option<ChromeAction> {
    (!holds_tab).then_some(ChromeAction::Tab(TabOp::MoveToWorkspace { tab: dragged.tab, workspace: index }))
}

/// Resolves, paints and drops the dragged tab. Call once a frame after
/// every pane's bar and the workspace lists drew.
pub fn finish(ui: &egui::Ui, cx: &Cx) -> Vec<ChromeAction> {
    let ctx = ui.ctx().clone();
    let step = controller().update(&ctx);
    let targets = with(&ctx, std::mem::take);
    let mut actions = Vec::new();
    let (dragged, pointer, ghost) = match step {
        Step::Idle => return actions,
        Step::Returning { payload, ghost } => {
            paint_ghost(&ctx, cx, &payload, ghost);
            return actions;
        }
        Step::Dropped { payload, pointer } => (payload, pointer, None),
        Step::Dragging { payload, pointer, ghost } => (payload, pointer, Some(ghost)),
    };
    let (swap, now) = ctx.input(|i| (i.modifiers.alt, i.time));
    let holds = |index: usize| cx.model.workspaces.get(index).is_none_or(|ws| ws.tabs.contains(&dragged.tab));

    // A workspace row or pill under the pointer comes first.
    let over_workspace = targets.workspaces.iter().find(|(_, rect)| rect.contains(pointer)).copied();
    let panes = geometry(targets.drawn, &cx.model.panes);
    let workspace = panes.iter().map(|pane| to_egui(pane.frame)).reduce(|a, b| a.union(b));
    let source = panes.iter().any(|pane| pane.pane == dragged.pane).then_some((dragged.pane, dragged.index));
    let query = DropQuery {
        point: (pointer.x as f64, pointer.y as f64),
        workspace: workspace.map_or(Rect::new(0.0, 0.0, 0.0, 0.0), to_core),
        panes: &panes,
        source,
        swap,
    };
    let panel = panel_of(cx, dragged.tab);
    // A plugin's main panel can go back into the sidebar's switcher: on
    // the column's main card or a window-edge band, which beat the panes'
    // edge splits under them.
    let tuck = panel
        .as_deref()
        .filter(|id| !id.contains('/') && *id != boo_core::sidebar_layout::WORKSPACES)
        .filter(|_| over_workspace.is_none())
        .and_then(|_| super::sidebar_edges::target(&ctx, true, pointer));
    let target = if over_workspace.is_some() || tuck.is_some() { None } else { resolve_drop(&query) };
    // Terminals and panels do not share a pane: a drop into the other kind
    // slides back (a split beside it is fine).
    let target = target.filter(|target| {
        let panels = cx.model.ws.pane(target.pane).is_some_and(boo_core::pane::Pane::is_panel_pane);
        fits(target.zone, panels, panel.is_some())
    });

    // A panel tab over the sidebar column lands there as an island; a
    // terminal has no place there and slides back.
    let island = if over_workspace.is_none() && target.is_none() && tuck.is_none() {
        panel.clone().zip(super::sidebar_column::drop_slot(&ctx, pointer))
    } else {
        None
    };

    // The workspace list over the title bar goes back to being its switcher.
    let titlebar = if over_workspace.is_none() && target.is_none() && island.is_none() {
        panel
            .as_deref()
            .filter(|id| *id == boo_core::sidebar_layout::WORKSPACES)
            .and_then(|_| cx.model.regions.iter().find(|(part, _)| *part == super::islands::part::HEADER))
            .map(|(_, rect)| *rect)
            .filter(|rect| rect.contains(pointer))
    } else {
        None
    };

    let Some(ghost) = ghost else {
        // Released.
        if let Some((index, _)) = over_workspace {
            actions.extend(workspace_drop(&dragged, index, holds(index)));
        } else if let Some(target) = target {
            actions.push(drop_action(&dragged, target));
        } else if let Some(tuck) = tuck {
            let edge = match tuck {
                super::sidebar_edges::Tuck::Edge(drop) => Some(drop),
                super::sidebar_edges::Tuck::Main => None,
            };
            actions.push(ChromeAction::TuckPanel { tab: dragged.tab, panel: panel.unwrap_or_default(), edge });
        } else if let Some((island, slot)) = island {
            actions.push(ChromeAction::PinIsland { tab: dragged.tab, island, slot });
        } else if titlebar.is_some() {
            cx.core.write_settings(|s| s.set_workspaces_slot(boo_core::settings::WorkspacesSlot::Titlebar));
            actions.push(ChromeAction::CloseTab(dragged.tab));
            actions.push(ChromeAction::Refresh);
        }
        return actions;
    };

    // Still dragging: show where it lands and keep resolving.
    ctx.set_cursor_icon(CursorIcon::Grabbing);
    let painter = ctx.layer_painter(LayerId::new(Order::Foreground, state_id()));
    if let Some((_, rect)) = over_workspace.filter(|(index, _)| !holds(*index)) {
        painter.rect_filled(rect, Radius::CONTROL, cx.tokens.theme.accent_selection_fill);
    }
    if let Some(target) = target {
        if let Some(pane) = panes.iter().find(|pane| pane.pane == target.pane) {
            let gap = drag_gap(pane);
            paint_landing(&painter, cx, pane, &dragged, workspace.unwrap_or(egui::Rect::NOTHING), target, gap);
        }
    }
    if let Some((_, slot)) = &island {
        let column = super::sidebar_column::published(&ctx);
        let gap = super::islands::Metrics::default().gap;
        if let Some((column, y)) =
            column.and_then(|c| super::sidebar_column::slot_y(&c.placed, *slot, gap).map(|y| (c, y)))
        {
            let x = column.rect.x_range().shrink(Space::SM);
            painter.hline(x, y, Stroke::new(2.0, cx.tokens.accent));
        }
    }
    if let Some(rect) = titlebar {
        let accent = cx.tokens.accent;
        painter.rect_filled(rect.shrink(Space::XS), Radius::ISLAND, accent.gamma_multiply(0.12));
        painter.rect_stroke(rect.shrink(Space::XS), Radius::ISLAND, Stroke::new(2.0, accent), egui::StrokeKind::Inside);
    }
    if panel.as_deref().is_some_and(|id| !id.contains('/') && id != boo_core::sidebar_layout::WORKSPACES) {
        super::sidebar_edges::paint(&ctx, &cx.tokens.theme, true, Some(pointer));
    }
    paint_ghost(&ctx, cx, &dragged, ghost);

    let (dwell, due) = drag::dwell(targets.dwell, over_workspace.map(|(index, _)| index), now, drag::HOVER_SWITCH_SECS);
    if let Some(index) = dwell.filter(|_| due).map(|d| d.key) {
        if cx.model.active != Some(index) {
            actions.push(ChromeAction::Switch(index));
        }
    }
    if dwell.is_some_and(|d| !d.fired) {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
    with(&ctx, |next| {
        next.landing = target;
        next.dwell = dwell;
    });
    actions
}

/// Whether a tab (a panel when `panel`) may land in `zone` of a pane (a
/// panel pane when `panels`): into the pane only when it is the same kind.
fn fits(zone: DropZone, panels: bool, panel: bool) -> bool {
    let into = matches!(zone, DropZone::Insert(_) | DropZone::Center | DropZone::Group(_));
    !into || panels == panel
}

/// The sidebar panel `tab` shows, when it is a panel tab.
fn panel_of(cx: &Cx, tab: Id) -> Option<String> {
    cx.model
        .ws
        .panes()
        .values()
        .flat_map(|pane| pane.tabs())
        .find(|t| t.id == tab)?
        .state
        .content_state
        .panel()
        .map(str::to_string)
}

/// One tab's length along its strip.
fn drag_gap(pane: &PaneGeometry) -> f32 {
    pane.slots.first().map_or(0.0, |slot| if pane.vertical { slot.rect.height as f32 } else { slot.rect.width as f32 })
}

/// Paints where a drop on `target` lands: an insertion line in the opened
/// slot, an "into" fill on a tab, or the part of a pane a split takes.
fn paint_landing(
    painter: &egui::Painter,
    cx: &Cx,
    pane: &PaneGeometry,
    dragged: &Dragged,
    workspace: egui::Rect,
    target: DropTarget,
    gap: f32,
) {
    let tokens = cx.tokens;
    let body = to_egui(pane.body);
    let slot = |index: usize| pane.slots.iter().find(|slot| slot.index == index).map(|slot| to_egui(slot.rect));
    let area = |rect: egui::Rect| {
        painter.rect_filled(rect, Radius::INNER, tokens.drop_zone());
        painter.rect_stroke(rect, Radius::INNER, Stroke::new(Size::DROP_LINE, tokens.accent), egui::StrokeKind::Inside);
    };
    match target.zone {
        DropZone::Insert(_) => {
            let bar = to_egui(pane.bar);
            let indices: Vec<usize> = pane.slots.iter().map(|slot| slot.index).collect();
            let (source, insert) = strip_positions(&indices, pane.pane, dragged, Some(target));
            let spans: Vec<(f32, f32)> = pane
                .slots
                .iter()
                .map(|slot| {
                    let rect = to_egui(slot.rect);
                    if pane.vertical {
                        (rect.top(), rect.bottom())
                    } else {
                        (rect.left(), rect.right())
                    }
                })
                .collect();
            let offsets = drag::slide_offsets(spans.len(), source, insert, gap);
            let start = insert.and_then(|insert| drag::landing_start(&spans, &offsets, source, insert, gap));
            let wrapped = !pane.vertical
                && pane.slots.first().is_some_and(|first| pane.slots.iter().any(|slot| slot.rect.y != first.rect.y));
            let line = if wrapped {
                // Rows do not slide apart: the line stands before the tab
                // the drop lands ahead of, or after the last one.
                let rects: Vec<egui::Rect> = pane.slots.iter().map(|slot| to_egui(slot.rect)).collect();
                let (x, row) = match insert.and_then(|insert| rects.get(insert)) {
                    Some(rect) => (rect.left(), *rect),
                    None => rects.last().map_or((bar.left(), bar), |rect| (rect.right(), *rect)),
                };
                egui::Rect::from_center_size(pos2(x, row.center().y), vec2(Size::DROP_LINE, row.height() - Space::MD))
            } else if pane.vertical {
                let y = start.unwrap_or(bar.top());
                egui::Rect::from_center_size(pos2(bar.center().x, y), vec2(bar.width() - Space::MD, Size::DROP_LINE))
            } else {
                let x = start.unwrap_or(bar.left());
                egui::Rect::from_center_size(pos2(x, bar.center().y), vec2(Size::DROP_LINE, bar.height() - Space::MD))
            };
            painter.rect_filled(line, Size::DROP_LINE / 2.0, tokens.accent);
        }
        DropZone::Group(index) => {
            if let Some(rect) = slot(index) {
                painter.rect_filled(rect.shrink(Space::XXS), Radius::CONTROL, tokens.theme.accent_selection_fill);
            }
        }
        DropZone::Left => area(egui::Rect::from_min_max(body.min, pos2(body.center().x, body.bottom()))),
        DropZone::Right => area(egui::Rect::from_min_max(pos2(body.center().x, body.top()), body.max)),
        DropZone::Top => area(egui::Rect::from_min_max(body.min, pos2(body.right(), body.center().y))),
        DropZone::Bottom => area(egui::Rect::from_min_max(pos2(body.left(), body.center().y), body.max)),
        DropZone::Center | DropZone::SwapPanes => area(body.shrink(Space::XXS)),
        DropZone::WorkspaceEdge(edge) => area(edge_rect(workspace, edge)),
    }
}

/// The third of the workspace a whole-side split takes.
fn edge_rect(workspace: egui::Rect, edge: PaneDirection) -> egui::Rect {
    let (w, h) = (workspace.width() / 3.0, workspace.height() / 3.0);
    match edge {
        PaneDirection::Left => egui::Rect::from_min_max(workspace.min, pos2(workspace.left() + w, workspace.bottom())),
        PaneDirection::Right => egui::Rect::from_min_max(pos2(workspace.right() - w, workspace.top()), workspace.max),
        PaneDirection::Up => egui::Rect::from_min_max(workspace.min, pos2(workspace.right(), workspace.top() + h)),
        PaneDirection::Down => egui::Rect::from_min_max(pos2(workspace.left(), workspace.bottom() - h), workspace.max),
    }
}

/// The dragged tab's face at its own size: an active tab pill.
fn paint_ghost(ctx: &egui::Context, cx: &Cx, dragged: &Dragged, rect: egui::Rect) {
    use super::tab_bar::{paint_face, paint_pill, Look};
    drag::paint_ghost(ctx, "tab", rect, Radius::CONTROL, |painter| {
        let look = Look { active: true, focused: true };
        paint_pill(painter, rect, look, 0.0, None, cx);
        paint_face(painter, rect, &dragged.face, look, rect.right() - Space::MD, cx);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dragged() -> Dragged {
        Dragged {
            tab: Id::new(),
            pane: Id::new(),
            index: 1,
            face: Face {
                label: "zsh".into(),
                icon: boo_plugin::style::Icon::SquareTerminal,
                favicon: None,
                state: None,
                badge: None,
                accent: None,
            },
        }
    }

    fn op(action: ChromeAction) -> TabOp {
        match action {
            ChromeAction::Tab(op) => op,
            other => panic!("not a tab op: {other:?}"),
        }
    }

    #[test]
    fn drops_map_to_tab_ops() {
        let d = dragged();
        let pane = Id::new();
        let at = |zone| op(drop_action(&d, DropTarget { pane, zone }));
        assert_eq!(at(DropZone::Insert(2)), TabOp::MoveTab { tab: d.tab, to_pane: pane, index: Some(2) });
        assert_eq!(at(DropZone::Center), TabOp::MoveTab { tab: d.tab, to_pane: pane, index: None });
        assert_eq!(at(DropZone::Group(0)), TabOp::GroupTabs { pane, source: 1, target: 0 });
        assert_eq!(at(DropZone::SwapPanes), TabOp::SwapPanes(d.pane, pane));
        assert_eq!(
            at(DropZone::Top),
            TabOp::SplitWithTab { tab: d.tab, pane, direction: PaneDirection::Up, whole_workspace: false }
        );
        assert_eq!(
            at(DropZone::WorkspaceEdge(PaneDirection::Left)),
            TabOp::SplitWithTab { tab: d.tab, pane, direction: PaneDirection::Left, whole_workspace: true }
        );
    }

    #[test]
    fn a_drop_on_a_workspace_moves_the_tab_unless_it_is_there() {
        let d = dragged();
        assert_eq!(workspace_drop(&d, 2, false).map(op), Some(TabOp::MoveToWorkspace { tab: d.tab, workspace: 2 }));
        assert!(workspace_drop(&d, 2, true).is_none());
    }

    #[test]
    fn strip_positions_follow_the_shown_tabs() {
        let d = dragged();
        let other = Id::new();
        let insert = |pane, index| Some(DropTarget { pane, zone: DropZone::Insert(index) });
        // Tabs 0, 1, 3 show (2 sits in a collapsed group).
        let shown = [0, 1, 3];
        assert_eq!(strip_positions(&shown, d.pane, &d, insert(d.pane, 3)), (Some(1), Some(2)));
        assert_eq!(strip_positions(&shown, d.pane, &d, insert(d.pane, 2)), (Some(1), Some(2)));
        assert_eq!(strip_positions(&shown, d.pane, &d, insert(d.pane, 4)), (Some(1), Some(3)));
        // Landing in another strip: this one only closes the hole.
        assert_eq!(strip_positions(&shown, d.pane, &d, insert(other, 0)), (Some(1), None));
        assert_eq!(strip_positions(&shown, other, &d, insert(other, 0)), (None, Some(0)));
        let split = Some(DropTarget { pane: d.pane, zone: DropZone::Left });
        assert_eq!(strip_positions(&shown, d.pane, &d, split), (Some(1), None));
    }

    #[test]
    fn terminals_and_panels_keep_to_their_own_panes() {
        assert!(fits(DropZone::Center, true, true));
        assert!(fits(DropZone::Insert(0), false, false));
        assert!(!fits(DropZone::Center, true, false), "a terminal into a panel pane");
        assert!(!fits(DropZone::Insert(1), false, true), "a panel into a terminal pane");
        assert!(!fits(DropZone::Group(0), false, true));
        assert!(fits(DropZone::Left, false, true), "a split beside is fine");
        assert!(fits(DropZone::SwapPanes, true, false));
    }

    #[test]
    fn edge_splits_take_a_third_of_the_workspace() {
        let ws = egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 90.0));
        assert_eq!(edge_rect(ws, PaneDirection::Left), egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 90.0)));
        assert_eq!(edge_rect(ws, PaneDirection::Down), egui::Rect::from_min_max(pos2(0.0, 60.0), pos2(300.0, 90.0)));
    }
}
