//! Dragging tabs, shared by both tab bars, on the [`DragController`]. A bar
//! reports each pane's geometry, arms a drag from a tab's response, asks
//! [`offsets`] where its tabs slide and [`autoscroll`] how far its strip
//! scrolls; [`finish`] runs once a frame after every pane drew: it resolves
//! the drop target with [`boo_core::tab_drop`], paints the landing (an
//! insertion line, an "into" fill or a pane's split preview) and the ghost,
//! and on release answers with the move.
//!
//! Workspaces are targets too: the sidebar rows, the title bar strip's
//! pills and its popovers' rows publish themselves ([`publish_workspace`]).
//! Dropping a tab on one moves it to that workspace; resting on one for
//! [`drag::HOVER_SWITCH_SECS`] shows it, so the tab can land in its panes.
//! The switch may lay the list out anew, so that workspace stays the target
//! until the pointer moves on ([`Targets::held`]). A drop into a strip glides
//! the ghost into the tab's new place. Resting on a tab's middle arms a
//! group drop ([`group`]); a drop outside every Boo window tears the tab off
//! into a new one ([`tear_off`]). A drop over nothing else, or Escape,
//! cancels and the tab slides back.

use boo_core::pane::Pane;
use boo_core::tab_drop::{DropQuery, DropTarget, DropZone, PaneGeometry, TabSlot};
use boo_core::{Id, PaneDirection, Rect};
use boo_plugin::style::{Radius, Size, Space};
use eframe::egui::{self, pos2, vec2, CursorIcon, LayerId, Order, Stroke};

use super::drag::{self, DragController, Dwell, Step};
use super::tab_bar::Face;
use super::tab_ops::TabOp;
use super::{ChromeAction, Cx};

mod group;
mod tear_off;

/// The tab being dragged.
#[derive(Clone, Debug, PartialEq)]
pub struct Dragged {
    pub tab: Id,
    pub pane: Id,
    pub index: usize,
    /// The panel the tab shows, when it is a panel tab. Kept here because a
    /// switch under the drag leaves the workspace where it can be looked up.
    pub panel: Option<String>,
    pub face: Face,
}

fn controller() -> DragController<Dragged> {
    DragController::new("tab")
}

/// Each window drags on its own: the context's data is shared by all, and
/// one window's strips are no targets in another.
fn state_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("boo.tab_drag").with(ctx.viewport_id())
}

/// What the bars and workspace lists published this frame, and what the
/// last frame resolved.
#[derive(Clone, Debug, Default)]
struct Targets {
    /// Tab strips the bars drew this frame.
    drawn: Vec<Drawn>,
    /// Workspace rows and pills drawn this frame, the topmost last: index
    /// and rect. No index marks a popover that covers what is under it.
    workspaces: Vec<(Option<usize>, egui::Rect)>,
    /// Where the last frame's drop would land, for the bars' slide.
    landing: Option<DropTarget>,
    /// The workspace the pointer rests on.
    dwell: Option<Dwell<usize>>,
    /// The workspace resting on it just showed, and where the pointer was.
    held: Option<(usize, egui::Pos2)>,
    /// The tab middle the pointer rests on, arming a group drop.
    rest: Option<group::Rest>,
    /// The dragged tab's length along its strip, as last drawn: every strip
    /// opens a slot that size, and the landing line stands where they slide.
    gap: Option<f32>,
}

fn with<T>(ctx: &egui::Context, f: impl FnOnce(&mut Targets) -> T) -> T {
    // The key first: `viewport_id` locks the context, which `data_mut` holds.
    let id = state_id(ctx);
    ctx.data_mut(|data| f(data.get_temp_mut_or_default::<Targets>(id)))
}

/// Whether a tab is being dragged (or slides back).
pub fn is_dragging(ctx: &egui::Context) -> bool {
    controller().dragged(ctx).is_some()
}

/// The tab being dragged; its strip leaves its place empty.
pub fn dragged_tab(ctx: &egui::Context) -> Option<Id> {
    controller().dragged(ctx).map(|dragged| dragged.tab)
}

/// Whether the tab being dragged shows a panel.
pub fn drags_panel(ctx: &egui::Context) -> bool {
    controller().dragged(ctx).is_some_and(|dragged| dragged.panel.is_some())
}

/// Reports where a strip shows `tab` this frame. The dragged tab's ghost
/// slides back there on a cancel, or glides there after a drop moved it.
pub fn home(ctx: &egui::Context, tab: Id, rect: egui::Rect) {
    if dragged_tab(ctx) == Some(tab) {
        controller().set_home(ctx, rect);
    }
}

/// The widest a dragged tab's ghost gets.
const PREVIEW_WIDTH: f32 = 200.0;

/// Arms a drag of tab `index` of `pane` from its response (pressed this frame).
pub fn track(response: &egui::Response, pane: &Pane, index: usize, face: Face) {
    let Some(tab) = pane.tabs().get(index) else { return };
    let panel = tab.state.content_state.panel().map(str::to_string);
    let dragged = Dragged { tab: tab.id, pane: pane.id, index, panel, face };
    // A tab as wide as its pane (a panel's header) drags a small pill.
    let preview = egui::vec2(PREVIEW_WIDTH, response.rect.height());
    controller().arm_preview(response, dragged, preview);
}

/// Reports a workspace target (a sidebar row, a strip pill): a tab dropped
/// on it moves there; resting on it shows that workspace.
pub fn publish_workspace(ctx: &egui::Context, index: usize, rect: egui::Rect) {
    if is_dragging(ctx) {
        with(ctx, |targets| targets.workspaces.push((Some(index), rect)));
    }
}

/// Reports a popover: a tab over it aims at nothing under it. Publish its
/// rows after it.
pub fn publish_cover(ctx: &egui::Context, rect: egui::Rect) {
    if is_dragging(ctx) {
        with(ctx, |targets| targets.workspaces.push((None, rect)));
    }
}

/// Where a tab is being dragged (not while it slides back).
pub fn pointer(ctx: &egui::Context) -> Option<egui::Pos2> {
    controller().dragging(ctx)?;
    ctx.pointer_latest_pos()
}

/// Whether the dragged tab still rests where it switched workspaces.
pub fn held(ctx: &egui::Context) -> bool {
    let held = with(ctx, |targets| targets.held);
    pointer(ctx).is_some_and(|pointer| still_held(held, pointer).is_some())
}

/// `held` until the pointer moves away from where it switched.
fn still_held(held: Option<(usize, egui::Pos2)>, pointer: egui::Pos2) -> Option<(usize, egui::Pos2)> {
    held.filter(|(_, at)| at.distance(pointer) <= Space::SM)
}

/// What a tab at `pointer` aims at among the published `workspaces`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Over {
    Workspace(usize, egui::Rect),
    /// A popover, between its rows.
    Cover,
    Nothing,
}

fn over(workspaces: &[(Option<usize>, egui::Rect)], held: Option<usize>, pointer: egui::Pos2) -> Over {
    if let Some(index) = held {
        let shown = workspaces.iter().rev().find(|(i, _)| *i == Some(index));
        return Over::Workspace(index, shown.map_or(egui::Rect::NOTHING, |(_, rect)| *rect));
    }
    match workspaces.iter().rev().find(|(_, rect)| rect.contains(pointer)) {
        Some(&(Some(index), rect)) => Over::Workspace(index, rect),
        Some((None, _)) => Over::Cover,
        None => Over::Nothing,
    }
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
    /// The part of the bar that shows tabs: the landing line stays in it.
    view: Rect,
    slots: Vec<TabSlot>,
    tab_count: usize,
    roots: usize,
    vertical: bool,
    /// The dragged tab's length along this strip, when it sits here.
    gap: Option<f32>,
    /// A panel pane's stack of cards ([`record_cards`]), not a strip.
    cards: bool,
}

/// Records where a bar drew a pane's tabs: the strip and each tab's index
/// and rect, before any slide.
pub fn record(
    ctx: &egui::Context,
    pane: &boo_core::pane::Pane,
    bar: egui::Rect,
    slots: Vec<(usize, egui::Rect)>,
    vertical: bool,
) {
    record_strip(ctx, pane, bar, bar, slots, vertical);
}

/// Like [`record`], for a strip that scrolls: `view` is the part of `bar`
/// that shows tabs. Give every tab's slot, the ones scrolled out of view
/// too: a drop past the last tab shown lands before the next hidden one,
/// not at the end.
pub fn record_strip(
    ctx: &egui::Context,
    pane: &boo_core::pane::Pane,
    bar: egui::Rect,
    view: egui::Rect,
    slots: Vec<(usize, egui::Rect)>,
    vertical: bool,
) {
    let Some(dragged) = controller().dragged(ctx) else { return };
    let gap = pane
        .index_of(dragged.tab)
        .and_then(|index| slots.iter().find(|(at, _)| *at == index))
        .map(|(_, rect)| if vertical { rect.height() } else { rect.width() });
    let slots = slots.into_iter().map(|(index, rect)| TabSlot { index, rect: to_core(rect) }).collect();
    let drawn = Drawn {
        pane: pane.id,
        bar: to_core(bar),
        view: to_core(view),
        slots,
        tab_count: pane.tabs().len(),
        roots: pane.root_count(),
        vertical,
        gap,
        cards: false,
    };
    with(ctx, |targets| targets.drawn.push(drawn));
}

/// A panel pane's stack of cards as the target of a dragged panel: over
/// its middle the panel lands between the cards, before the one whose
/// upper half is under the pointer; its sides still split the pane.
pub fn record_cards(
    ctx: &egui::Context,
    pane: &boo_core::pane::Pane,
    frame: egui::Rect,
    cards: Vec<(usize, egui::Rect)>,
) {
    if controller().dragged(ctx).is_none() {
        return;
    }
    let side = frame.width() * boo_core::tab_drop::EDGE_FRACTION as f32;
    let middle = egui::Rect::from_x_y_ranges(frame.x_range().shrink(side), frame.y_range());
    let drawn = Drawn {
        pane: pane.id,
        bar: to_core(middle),
        view: to_core(middle),
        slots: cards.into_iter().map(|(index, rect)| TabSlot { index, rect: to_core(rect) }).collect(),
        tab_count: pane.tabs().len(),
        roots: pane.root_count(),
        vertical: true,
        gap: None,
        cards: true,
    };
    with(ctx, |targets| targets.drawn.push(drawn));
}

/// The positions in a strip showing `indices` (tab indices, in order) that
/// the drag leaves and lands before (`insert`). `source`: the dragged
/// tab's index, when it sits in this strip.
fn strip_positions(
    indices: &[usize],
    pane: Id,
    source: Option<usize>,
    landing: Option<DropTarget>,
) -> (Option<usize>, Option<usize>) {
    let source = source.and_then(|source| indices.iter().position(|&i| i == source));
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
/// length along the strip, when the dragged tab was not drawn yet.
pub fn offsets(ctx: &egui::Context, pane: Id, tabs: &[(usize, Id)], gap: f32) -> Vec<f32> {
    let control = controller();
    let Some(dragged) = control.dragged(ctx) else { return vec![0.0; tabs.len()] };
    if control.landing(ctx) {
        // The strip already shows the drop's result: nothing slides.
        return vec![0.0; tabs.len()];
    }
    let indices: Vec<usize> = tabs.iter().map(|(index, _)| *index).collect();
    let targets = if control.returning(ctx) {
        vec![0.0; tabs.len()]
    } else {
        let (landing, shared) = with(ctx, |targets| (targets.landing, targets.gap));
        // By its id: a tab closed or moved under the drag shifts its index.
        let source = tabs.iter().find(|(_, id)| *id == dragged.tab).map(|(index, _)| *index);
        let (source, insert) = strip_positions(&indices, pane, source, landing);
        drag::slide_offsets(tabs.len(), source, insert, shared.unwrap_or(gap))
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
    drag::edge_autoscroll(ctx, bar, vertical)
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
                roots: drawn.roots,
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
    let control = controller();
    let step = control.update(&ctx);
    let targets = with(&ctx, std::mem::take);
    let mut actions = Vec::new();
    let (payload, pointer, ghost) = match step {
        Step::Idle => return actions,
        Step::Returning { payload, ghost } => {
            if exists(cx, payload.tab) {
                paint_ghost(&ctx, cx, &payload, ghost);
            } else {
                control.end(&ctx);
            }
            return actions;
        }
        Step::Dropped { payload, pointer } => (payload, pointer, None),
        Step::Dragging { payload, pointer, ghost } => (payload, pointer, Some(ghost)),
    };
    // The model may change under the drag (a tab closed, an agent moved its
    // crew): follow the tab by its id, and end the drag once it is gone.
    if !exists(cx, payload.tab) {
        control.end(&ctx);
        return actions;
    }
    let dragged = match cx.model.ws.find_tab(payload.tab) {
        Some((pane, index)) if (pane, index) != (payload.pane, payload.index) => {
            let dragged = Dragged { pane, index, ..payload };
            control.refresh(&ctx, dragged.clone());
            dragged
        }
        _ => payload,
    };
    let (swap, now) = ctx.input(|i| (i.modifiers.alt, i.time));
    let holds = |index: usize| cx.model.workspaces.get(index).is_none_or(|ws| ws.tabs.contains(&dragged.tab));

    // A workspace row or pill under the pointer comes first.
    let mut held = still_held(targets.held, pointer);
    let over = over(&targets.workspaces, held.map(|(index, _)| index), pointer);
    let over_workspace = match over {
        Over::Workspace(index, rect) => Some((index, rect)),
        Over::Cover | Over::Nothing => None,
    };
    // Nothing under a workspace target or a popover takes the tab.
    let free = over == Over::Nothing;
    let gap = targets.drawn.iter().find(|drawn| drawn.pane == dragged.pane).and_then(|drawn| drawn.gap);
    let views: Vec<(Id, Rect)> = targets.drawn.iter().map(|drawn| (drawn.pane, drawn.view)).collect();
    let stacks: Vec<Id> = targets.drawn.iter().filter(|drawn| drawn.cards).map(|drawn| drawn.pane).collect();
    let panes = geometry(targets.drawn, &cx.model.panes);
    let workspace = panes.iter().map(|pane| to_egui(pane.frame)).reduce(|a, b| a.union(b));
    let source = panes.iter().any(|pane| pane.pane == dragged.pane).then_some((dragged.pane, dragged.index));
    let query = DropQuery {
        point: (pointer.x as f64, pointer.y as f64),
        workspace: workspace.map_or(Rect::new(0.0, 0.0, 0.0, 0.0), to_core),
        panes: &panes,
        source,
        swap,
        // Armed or not, [`group::resolve`] decides.
        group: false,
    };
    let panel = dragged.panel.as_deref();
    // A plugin's main panel can go back into the sidebar's switcher (the
    // column's main card or the sidebar's edge band); any panel into the
    // aside across from it. Both beat the panes' edge splits under them.
    let mover = panel
        .filter(|id| *id != boo_core::sidebar_layout::WORKSPACES)
        .map(|id| super::sidebar_edges::Mover::of(id, true));
    let tuck = mover.filter(|_| free).and_then(|mover| super::sidebar_edges::target(&ctx, mover, pointer));
    let (target, rest) =
        if !free || tuck.is_some() { (None, None) } else { group::resolve(&ctx, query, targets.rest, swap, now) };
    // Terminals and panels do not share a pane: a drop into the other kind
    // slides back (a split beside it is fine).
    let target = target.filter(|target| {
        let panels = cx.model.ws.pane(target.pane).is_some_and(Pane::is_panel_pane);
        fits(target.zone, panels, panel.is_some())
    });
    // Cards take a panel between them: they do not group, and a slot next
    // to the card's own place leaves the stack as it is.
    let target = target.and_then(|target| {
        if !stacks.contains(&target.pane) {
            return Some(target);
        }
        let target = match target.zone {
            DropZone::Group(_) => boo_core::tab_drop::resolve_drop(&DropQuery { group: false, ..query })?,
            _ => target,
        };
        (!stays_in_stack(target, source)).then_some(target)
    });

    // A panel tab over the sidebar column lands there as an island; a
    // terminal has no place there and slides back.
    let island = if free && target.is_none() && tuck.is_none() {
        panel.zip(super::sidebar_column::drop_slot(&ctx, pointer))
    } else {
        None
    };

    // The workspace list over the title bar goes back to being its switcher.
    let titlebar = if free && target.is_none() && island.is_none() {
        panel
            .filter(|id| *id == boo_core::sidebar_layout::WORKSPACES)
            .and_then(|_| cx.model.regions.iter().find(|(part, _)| *part == super::islands::part::HEADER))
            .map(|(_, rect)| *rect)
            .filter(|rect| rect.contains(pointer))
    } else {
        None
    };

    // Dropped outside every window and every target: a window of its own.
    let torn = (free && target.is_none() && tuck.is_none() && island.is_none() && titlebar.is_none())
        .then(|| tear_off::frame(&ctx, cx, dragged.tab, pointer))
        .flatten();

    let Some(ghost) = ghost else {
        // Released.
        if let Some((index, _)) = over_workspace {
            actions.extend(workspace_drop(&dragged, index, holds(index)));
        } else if let Some(target) = target {
            actions.push(drop_action(&dragged, target));
            if lands_in_strip(target.zone) {
                control.land(&ctx);
            }
        } else if let Some(to) = tuck {
            actions.push(ChromeAction::TuckPanel {
                tab: dragged.tab,
                panel: panel.unwrap_or_default().to_string(),
                to,
            });
        } else if let Some((island, slot)) = island {
            actions.push(ChromeAction::PinIsland { tab: dragged.tab, island: island.to_string(), slot });
        } else if titlebar.is_some() {
            cx.core.write_settings(|s| s.set_workspaces_slot(boo_core::settings::WorkspacesSlot::Titlebar));
            actions.push(ChromeAction::MovedTab(dragged.tab));
            actions.push(ChromeAction::Refresh);
        } else if let Some(frame) = torn {
            actions.push(ChromeAction::DetachTab { tab: dragged.tab, frame });
        }
        if actions.is_empty() {
            // Let go over nothing, or where it already is: back home.
            control.slide_back(&ctx);
        }
        return actions;
    };

    // Still dragging: show where it lands and keep resolving.
    ctx.set_cursor_icon(CursorIcon::Grabbing);
    let painter = ctx.layer_painter(LayerId::new(Order::Foreground, state_id(&ctx)));
    if let Some((_, rect)) = over_workspace.filter(|(index, rect)| rect.is_positive() && !holds(*index)) {
        painter.rect_filled(rect, Radius::CONTROL, cx.tokens.theme.accent_selection_fill);
    }
    let fade = group::fade(&ctx, target.is_some_and(|target| matches!(target.zone, DropZone::Group(_))));
    if let Some(target) = target {
        if let Some(pane) = panes.iter().find(|pane| pane.pane == target.pane) {
            let view = views.iter().find(|(id, _)| *id == pane.pane).map_or(pane.bar, |(_, view)| *view);
            let mark = Mark {
                gap: drag_gap(gap, pane),
                view: to_egui(view),
                workspace: workspace.unwrap_or(egui::Rect::NOTHING),
                fresh: mark_kind(targets.landing) != mark_kind(Some(target)),
                stack: stacks.contains(&pane.pane),
                ghost,
                fade,
            };
            paint_landing(&ctx, &painter, cx, pane, &dragged, target, mark);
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
    if let Some(mover) = mover {
        super::sidebar_edges::paint(&ctx, &cx.tokens.theme, mover, Some(pointer));
    }
    tear_off::paint(&ctx, cx, &dragged, ghost, pointer, torn.is_some());

    let (dwell, due) = drag::dwell(targets.dwell, over_workspace.map(|(index, _)| index), now, drag::HOVER_SWITCH_SECS);
    if let Some(index) = dwell.filter(|_| due).map(|d| d.key) {
        if cx.model.active != Some(index) {
            actions.push(ChromeAction::Switch(index));
            held = Some((index, pointer));
        }
    }
    if dwell.is_some_and(|d| !d.fired) {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
    with(&ctx, |next| {
        next.landing = target;
        next.dwell = dwell;
        next.held = held;
        next.rest = rest;
        next.gap = gap;
    });
    actions
}

/// Whether the tab is still open somewhere: in the workspace shown, or in
/// another one (the drag showed it by resting on its row).
fn exists(cx: &Cx, tab: Id) -> bool {
    cx.model.ws.find_tab(tab).is_some() || cx.model.workspaces.iter().any(|ws| ws.tabs.contains(&tab))
}

/// Whether a drop in `zone` puts the tab into a strip: its ghost glides
/// into the new place there. A split's new pane has no place to glide to.
fn lands_in_strip(zone: DropZone) -> bool {
    matches!(zone, DropZone::Insert(_) | DropZone::Center | DropZone::Group(_))
}

/// Which landing mark a target shows, and in which pane: a mark that moves
/// within one pane eases there, one that changes kind or pane appears at
/// its place.
fn mark_kind(target: Option<DropTarget>) -> Option<(Id, u8)> {
    target.map(|target| {
        let kind = match target.zone {
            DropZone::Insert(_) => 0,
            DropZone::Group(_) => 1,
            DropZone::WorkspaceEdge(_) => 2,
            _ => 3,
        };
        (target.pane, kind)
    })
}

/// Whether a tab (a panel when `panel`) may land in `zone` of a pane (a
/// panel pane when `panels`): into the pane only when it is the same kind.
fn fits(zone: DropZone, panels: bool, panel: bool) -> bool {
    !lands_in_strip(zone) || panels == panel
}

/// A card dropped into its own stack right above or below its place: it
/// would not move.
fn stays_in_stack(target: DropTarget, source: Option<(Id, usize)>) -> bool {
    let DropZone::Insert(index) = target.zone else { return false };
    source.is_some_and(|(pane, from)| pane == target.pane && (index == from || index == from + 1))
}

/// Where the line between a stack's cards stands for a drop before
/// `index`: in the gap above that card, or at the stack's top or bottom.
fn stack_line(cards: &[egui::Rect], slots: &[TabSlot], index: usize) -> Option<egui::Rect> {
    let (first, last) = (cards.first()?, cards.last()?);
    let half = Size::DROP_LINE / 2.0;
    let y = match slots.iter().position(|slot| slot.index == index) {
        Some(0) => first.top() + half,
        Some(at) => (cards[at - 1].bottom() + cards[at].top()) / 2.0,
        None => last.bottom() - half,
    };
    let x = first.x_range().shrink(Space::SM);
    Some(egui::Rect::from_x_y_ranges(x, y - half..=y + half))
}

/// One tab's length along a strip: the dragged tab's as drawn (`dragged`),
/// else the average of the strip's tabs.
fn drag_gap(dragged: Option<f32>, pane: &PaneGeometry) -> f32 {
    dragged.unwrap_or_else(|| {
        let length = |slot: &TabSlot| if pane.vertical { slot.rect.height } else { slot.rect.width };
        (pane.slots.iter().map(length).sum::<f64>() / pane.slots.len().max(1) as f64) as f32
    })
}

/// How [`paint_landing`] places its mark.
#[derive(Clone, Copy, Debug)]
struct Mark {
    /// The length the strip's tabs slide apart by.
    gap: f32,
    /// The part of the strip that shows tabs: the insertion line stays in
    /// it, even before a tab scrolled out of view.
    view: egui::Rect,
    workspace: egui::Rect,
    /// The mark appears at its place instead of easing there from the last
    /// one: it changed kind or pane.
    fresh: bool,
    /// The pane is a stack of panel cards: the line stands between two.
    stack: bool,
    /// Where the ghost floats: the group hint hangs under it.
    ghost: egui::Rect,
    /// How far the group highlight faded in.
    fade: f32,
}

/// Paints where a drop on `target` lands: an insertion line in the opened
/// slot, an "into" fill on a tab, or the part of a pane a split takes. The
/// mark eases after the pointer instead of jumping.
fn paint_landing(
    ctx: &egui::Context,
    painter: &egui::Painter,
    cx: &Cx,
    pane: &PaneGeometry,
    dragged: &Dragged,
    target: DropTarget,
    mark: Mark,
) {
    let tokens = cx.tokens;
    let body = to_egui(pane.body);
    let source = (dragged.pane == pane.pane).then_some(dragged.index);
    let glide = |rect: egui::Rect| glide_rect(ctx, rect, mark.fresh);
    let area = |rect: egui::Rect| {
        let rect = glide(rect);
        painter.rect_filled(rect, Radius::INNER, tokens.drop_zone());
        painter.rect_stroke(rect, Radius::INNER, Stroke::new(Size::DROP_LINE, tokens.accent), egui::StrokeKind::Inside);
    };
    match target.zone {
        DropZone::Insert(index) if mark.stack => {
            let cards: Vec<egui::Rect> = pane.slots.iter().map(|slot| to_egui(slot.rect)).collect();
            if let Some(line) = stack_line(&cards, &pane.slots, index) {
                painter.rect_filled(glide(line), Size::DROP_LINE / 2.0, tokens.accent);
            }
        }
        DropZone::Insert(_) => {
            let bar = to_egui(pane.bar);
            let indices: Vec<usize> = pane.slots.iter().map(|slot| slot.index).collect();
            let (from, insert) = strip_positions(&indices, pane.pane, source, Some(target));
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
            let offsets = drag::slide_offsets(spans.len(), from, insert, mark.gap);
            let start = insert.and_then(|insert| drag::landing_start(&spans, &offsets, from, insert, mark.gap));
            let wrapped = !pane.vertical
                && pane.slots.first().is_some_and(|first| pane.slots.iter().any(|slot| slot.rect.y != first.rect.y));
            let half = Size::DROP_LINE / 2.0;
            let along =
                |at: f32, range: egui::Rangef| at.clamp(range.min + half, (range.max - half).max(range.min + half));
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
                let y = along(start.unwrap_or(bar.top()), mark.view.y_range());
                egui::Rect::from_center_size(pos2(bar.center().x, y), vec2(bar.width() - Space::MD, Size::DROP_LINE))
            } else {
                let x = along(start.unwrap_or(bar.left()), mark.view.x_range());
                egui::Rect::from_center_size(pos2(x, bar.center().y), vec2(Size::DROP_LINE, bar.height() - Space::MD))
            };
            painter.rect_filled(glide(line), half, tokens.accent);
        }
        DropZone::Group(index) => {
            // Where the strip shows the tab: its tabs close the source's
            // place.
            if let Some(rect) = pane.closed_slot(source, index).map(to_egui) {
                group::paint(painter, cx, pane, index, glide(rect), mark.ghost, mark.fade);
            }
        }
        DropZone::Left => area(egui::Rect::from_min_max(body.min, pos2(body.center().x, body.bottom()))),
        DropZone::Right => area(egui::Rect::from_min_max(pos2(body.center().x, body.top()), body.max)),
        DropZone::Top => area(egui::Rect::from_min_max(body.min, pos2(body.right(), body.center().y))),
        DropZone::Bottom => area(egui::Rect::from_min_max(pos2(body.left(), body.center().y), body.max)),
        DropZone::Center | DropZone::SwapPanes => area(body.shrink(Space::XXS)),
        DropZone::WorkspaceEdge(edge) => area(edge_rect(mark.workspace, edge)),
    }
}

/// Eases the landing mark toward `rect`, one edge at a time; a `fresh`
/// mark starts there.
fn glide_rect(ctx: &egui::Context, rect: egui::Rect, fresh: bool) -> egui::Rect {
    let control = controller();
    let edge = |name: &'static str, value: f32| {
        let Some(id) = control.anim_id(ctx, ("mark", name)) else { return value };
        if fresh {
            ctx.data_mut(|data| data.remove::<drag::Tween>(id));
        }
        drag::glide(ctx, id, value)
    };
    egui::Rect::from_min_max(
        pos2(edge("left", rect.left()), edge("top", rect.top())),
        pos2(edge("right", rect.right()), edge("bottom", rect.bottom())),
    )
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
            panel: None,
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
    fn a_popover_covers_the_workspaces_under_it() {
        let rect = |x: f32, y: f32, w: f32, h: f32| egui::Rect::from_min_size(pos2(x, y), vec2(w, h));
        let (pill, row) = (rect(0.0, 0.0, 100.0, 24.0), rect(5.0, 30.0, 90.0, 24.0));
        let published = [(Some(1), pill), (None, rect(0.0, 10.0, 100.0, 90.0)), (Some(2), row)];
        assert_eq!(over(&published, None, pos2(10.0, 5.0)), Over::Workspace(1, pill));
        assert_eq!(over(&published, None, pos2(10.0, 15.0)), Over::Cover, "the pill is hidden there");
        assert_eq!(over(&published, None, pos2(10.0, 40.0)), Over::Workspace(2, row));
        assert_eq!(over(&published, None, pos2(200.0, 40.0)), Over::Nothing);
    }

    #[test]
    fn a_workspace_stays_the_target_after_its_switch_until_the_pointer_moves() {
        let at = pos2(50.0, 10.0);
        let held = Some((1, at));
        assert_eq!(still_held(held, at + vec2(2.0, 0.0)), held);
        assert_eq!(still_held(held, at + vec2(Space::SM + 1.0, 0.0)), None);
        // The strip moved: another pill is under the pointer now.
        let pill = |x: f32| egui::Rect::from_min_size(pos2(x, 0.0), vec2(80.0, 24.0));
        let published = [(Some(1), pill(200.0)), (Some(2), pill(10.0))];
        assert_eq!(over(&published, Some(1), at), Over::Workspace(1, pill(200.0)));
        assert_eq!(over(&published, None, at), Over::Workspace(2, pill(10.0)));
        assert_eq!(over(&[], Some(1), at), Over::Workspace(1, egui::Rect::NOTHING));
    }

    #[test]
    fn strip_positions_follow_the_shown_tabs() {
        let d = dragged();
        let other = Id::new();
        let insert = |pane, index| Some(DropTarget { pane, zone: DropZone::Insert(index) });
        // Tabs 0, 1, 3 show (2 sits in a collapsed group); tab 1 drags.
        let shown = [0, 1, 3];
        let own = Some(1);
        assert_eq!(strip_positions(&shown, d.pane, own, insert(d.pane, 3)), (Some(1), Some(2)));
        assert_eq!(strip_positions(&shown, d.pane, own, insert(d.pane, 2)), (Some(1), Some(2)));
        assert_eq!(strip_positions(&shown, d.pane, own, insert(d.pane, 4)), (Some(1), Some(3)));
        // Landing in another strip: this one only closes the hole.
        assert_eq!(strip_positions(&shown, d.pane, own, insert(other, 0)), (Some(1), None));
        assert_eq!(strip_positions(&shown, other, None, insert(other, 0)), (None, Some(0)));
        let split = Some(DropTarget { pane: d.pane, zone: DropZone::Left });
        assert_eq!(strip_positions(&shown, d.pane, own, split), (Some(1), None));
        // A dragged tab in a collapsed group leaves no hole.
        assert_eq!(strip_positions(&shown, d.pane, Some(2), insert(d.pane, 0)), (None, Some(0)));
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
    fn a_card_dropped_next_to_its_place_stays() {
        let (pane, other) = (Id::new(), Id::new());
        let at = |pane, index| DropTarget { pane, zone: DropZone::Insert(index) };
        assert!(stays_in_stack(at(pane, 1), Some((pane, 1))));
        assert!(stays_in_stack(at(pane, 2), Some((pane, 1))));
        assert!(!stays_in_stack(at(pane, 0), Some((pane, 1))));
        assert!(!stays_in_stack(at(pane, 3), Some((pane, 1))));
        assert!(!stays_in_stack(at(other, 1), Some((pane, 1))), "another stack takes it");
        assert!(!stays_in_stack(DropTarget { pane, zone: DropZone::Left }, Some((pane, 1))));
    }

    #[test]
    fn the_stack_line_stands_in_the_gap_between_cards() {
        let card = |top: f32| egui::Rect::from_x_y_ranges(0.0..=100.0, top..=top + 100.0);
        let cards = [card(0.0), card(110.0)];
        let slots: Vec<TabSlot> =
            cards.iter().enumerate().map(|(index, rect)| TabSlot { index, rect: to_core(*rect) }).collect();
        let y = |index| stack_line(&cards, &slots, index).map(|line| line.center().y);
        assert_eq!(y(1), Some(105.0));
        assert_eq!(y(0), Some(Size::DROP_LINE / 2.0));
        assert_eq!(y(2), Some(210.0 - Size::DROP_LINE / 2.0));
        assert_eq!(stack_line(&[], &[], 0), None);
    }

    #[test]
    fn only_drops_into_a_strip_glide_into_place() {
        assert!(lands_in_strip(DropZone::Insert(0)));
        assert!(lands_in_strip(DropZone::Center));
        assert!(lands_in_strip(DropZone::Group(1)));
        assert!(!lands_in_strip(DropZone::Left));
        assert!(!lands_in_strip(DropZone::SwapPanes));
        assert!(!lands_in_strip(DropZone::WorkspaceEdge(PaneDirection::Up)));
    }

    #[test]
    fn a_mark_eases_only_within_its_kind_and_pane() {
        let (a, b) = (Id::new(), Id::new());
        let at = |pane, zone| mark_kind(Some(DropTarget { pane, zone }));
        assert_eq!(at(a, DropZone::Insert(0)), at(a, DropZone::Insert(3)));
        assert_eq!(at(a, DropZone::Left), at(a, DropZone::Bottom));
        assert_ne!(at(a, DropZone::Insert(0)), at(a, DropZone::Group(0)));
        assert_ne!(at(a, DropZone::Insert(0)), at(b, DropZone::Insert(0)));
        assert_ne!(mark_kind(None), at(a, DropZone::Center));
    }

    #[test]
    fn strips_slide_by_the_dragged_tabs_length() {
        let pane = Id::new();
        let slot = |index, x: f64, width| TabSlot { index, rect: Rect::new(x, 0.0, width, 30.0) };
        let geometry = PaneGeometry {
            pane,
            frame: Rect::new(0.0, 0.0, 400.0, 300.0),
            bar: Rect::new(0.0, 0.0, 400.0, 30.0),
            body: Rect::new(0.0, 30.0, 400.0, 270.0),
            slots: vec![slot(0, 0.0, 100.0), slot(1, 100.0, 60.0)],
            tab_count: 2,
            roots: 2,
            vertical: false,
        };
        assert_eq!(drag_gap(Some(140.0), &geometry), 140.0);
        assert_eq!(drag_gap(None, &geometry), 80.0);
    }

    #[test]
    fn edge_splits_take_a_third_of_the_workspace() {
        let ws = egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 90.0));
        assert_eq!(edge_rect(ws, PaneDirection::Left), egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 90.0)));
        assert_eq!(edge_rect(ws, PaneDirection::Down), egui::Rect::from_min_max(pos2(0.0, 60.0), pos2(300.0, 90.0)));
    }
}
