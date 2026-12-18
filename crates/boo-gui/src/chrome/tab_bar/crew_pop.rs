//! A crew's list, opened from its badge the way a workspace group opens:
//! a floating card whose title row lands where the tab stands, with the
//! crew's members unrolling below it. It fades in and out with the same
//! motion; a click on a member selects its tab, Esc or a click outside
//! closes it.

use boo_core::agents::State;
use boo_core::pane::Pane;
use boo_core::Id;
use boo_plugin::style::{Motion, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Key, Modifiers, Rect, Sense, Stroke};

use super::pill::{crew_label, crew_row, face, paint_face, paint_state_mark, Look};
use super::{ChromeAction, Cx};
use crate::chrome::agent_status::Status;
use crate::chrome::text::cap_top;

/// The card's width, as a workspace group's list; wider over a wider tab.
const WIDTH: f32 = 260.0;
/// The gap above and below the title row: the card's top sits this far
/// above the tab. Its left edge is the tab's, so it hangs from the tab
/// alone and never reaches over its neighbour.
const INSET: f32 = Space::XS;
/// A member row's height.
const ROW: f32 = Size::CONTROL;
/// A member's state mark.
const MARK: f32 = 7.0;
/// The accent wash under the member in view.
const WASH: f32 = 0.15;

/// The open (or closing) crew list. One per window.
#[derive(Clone, Copy, Debug)]
struct CrewPop {
    /// The parent tab whose crew it lists.
    tab: Id,
    opened: f64,
    /// When it closed, while it fades out.
    closed: Option<f64>,
}

fn store_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("boo.tab_bar.crew_pop").with(ctx.viewport_id())
}

fn load(ctx: &egui::Context) -> Option<CrewPop> {
    let id = store_id(ctx);
    ctx.data(|d| d.get_temp::<CrewPop>(id))
}

fn save(ctx: &egui::Context, pop: Option<CrewPop>) {
    let id = store_id(ctx);
    ctx.data_mut(|d| match pop {
        Some(pop) => {
            d.insert_temp(id, pop);
        }
        None => {
            d.remove::<CrewPop>(id);
        }
    });
}

/// Closes the list, fading it out unless motion is reduced.
fn close(ctx: &egui::Context, pop: CrewPop, now: f64) {
    let closing = (!Motion::reduced(ctx)).then_some(CrewPop { closed: Some(now), ..pop });
    save(ctx, closing);
}

/// Whether the crew list of `tab` is open, not fading out.
pub(super) fn is_open(ctx: &egui::Context, tab: Id) -> bool {
    load(ctx).is_some_and(|pop| pop.tab == tab && pop.closed.is_none())
}

/// Opens the crew list of `tab`, or closes it when it is open.
pub(crate) fn toggle(ctx: &egui::Context, tab: Id) {
    let now = ctx.input(|i| i.time);
    match load(ctx) {
        Some(pop) if pop.tab == tab && pop.closed.is_none() => close(ctx, pop, now),
        _ => save(ctx, Some(CrewPop { tab, opened: now, closed: None })),
    }
}

/// Shows the crew list of `members` (the parent tab, then its helpers) if
/// it is open or fading out.
/// `head` is the tab's pill (or the pane title), which toggles the list:
/// a click on it is not a click outside.
pub(super) fn show(
    ui: &egui::Ui,
    head: Rect,
    pane: &Pane,
    members: &[usize],
    cx: &Cx,
    actions: &mut Vec<ChromeAction>,
) {
    let ctx = ui.ctx();
    let index = members[0];
    let tab = pane.tabs()[index].id;
    let Some(pop) = load(ctx).filter(|pop| pop.tab == tab) else { return };
    let now = ctx.input(|i| i.time);
    let live = pop.closed.is_none();
    let t = match pop.closed {
        _ if Motion::reduced(ctx) => 1.0,
        None => Motion::ease_out((now - pop.opened) as f32 / Motion::POP),
        Some(closed) => 1.0 - Motion::ease_out((now - closed) as f32 / Motion::POP),
    };
    if !live && t <= 0.0 {
        save(ctx, None);
        return;
    }
    if t < 1.0 {
        ctx.request_repaint();
    }
    if live && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        close(ctx, pop, now);
        return;
    }
    let (area, picked) = card(ctx, head, pane, members, t, live, cx);
    if !live {
        return;
    }
    if let Some(member) = picked.chosen {
        actions.push(ChromeAction::SelectTab { pane: pane.id, index: member });
        close(ctx, pop, now);
        return;
    }
    let outside = ctx.input(|i| {
        i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.contains(p) && !head.contains(p))
    });
    if picked.title || outside {
        close(ctx, pop, now);
    }
}

/// What a click in the card asked for.
#[derive(Default)]
struct Picked {
    /// A member row: its tab index.
    chosen: Option<usize>,
    /// The title row, which closes the list as the badge would.
    title: bool,
}

/// Draws the card at opacity `t`, its list unrolled by `t` while it opens.
/// Returns its rect and, when `live`, what was clicked.
fn card(
    ctx: &egui::Context,
    head: Rect,
    pane: &Pane,
    members: &[usize],
    t: f32,
    live: bool,
    cx: &Cx,
) -> (Rect, Picked) {
    let tokens = cx.tokens;
    let index = members[0];
    let inset = INSET + Size::HAIRLINE;
    let mut picked = Picked::default();
    let area = egui::Area::new(egui::Id::unique(("boo.tab_bar.crew_pop.card", pane.tabs()[index].id)))
        .order(egui::Order::Foreground)
        .fixed_pos(head.min - vec2(Size::HAIRLINE, inset))
        .constrain(true)
        .interactable(live)
        .show(ctx, |ui| {
            ui.multiply_opacity(t);
            egui::Frame::new()
                .fill(tokens.floating)
                .stroke(Stroke::new(Size::HAIRLINE, tokens.border))
                .corner_radius(Radius::corners(Radius::ISLAND))
                .shadow(ctx.global_style().visuals.popup_shadow)
                .show(ui, |ui| {
                    let width = (WIDTH - 2.0).max(head.width());
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    picked.title = title(ui, pane, index, width, head.size(), cx);
                    // The list unrolls down from the title as it opens: it
                    // lays out at full size and only its clip grows.
                    let unroll = if live { t } else { 1.0 };
                    let full = members.len() as f32 * ROW + Space::SM;
                    let (shown, _) = ui.allocate_exact_size(vec2(width, full * unroll), Sense::hover());
                    let room = Rect::from_min_size(shown.min, vec2(width, full));
                    let mut list = ui.new_child(egui::UiBuilder::new().max_rect(room));
                    list.set_clip_rect(shown.intersect(ui.clip_rect()));
                    list.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    let active = pane.active_tab_index();
                    for &member in members {
                        if row(&mut list, pane, member, width, active == Some(member), cx) {
                            picked.chosen = Some(member);
                        }
                    }
                });
        });
    if !live {
        picked = Picked::default();
    }
    (area.response.rect, picked)
}

/// The title row: the parent tab's face, drawn where the tab stands, so the
/// tab reads as having opened into the list. Returns whether it was clicked.
fn title(ui: &mut egui::Ui, pane: &Pane, index: usize, width: f32, head: egui::Vec2, cx: &Cx) -> bool {
    let (row, response) = ui.allocate_exact_size(vec2(width, head.y + 2.0 * INSET), Sense::click());
    let rect = Rect::from_min_size(row.min + vec2(0.0, INSET), head);
    let face = face(pane, index, cx);
    let look = Look { active: false, focused: true };
    paint_face(ui.painter(), rect, &face, look, row.right() - Space::MD, cx);
    let edge = Stroke::new(Size::HAIRLINE, cx.tokens.border);
    ui.painter().hline(row.x_range().shrink(Space::SM), row.bottom() - Size::HAIRLINE / 2.0, edge);
    ui.add_space(Space::XS);
    response.clicked()
}

/// One member: its state mark, handle and name, and its state on the
/// right. The member in view carries the accent wash. Returns whether it
/// was clicked.
fn row(ui: &mut egui::Ui, pane: &Pane, member: usize, width: f32, selected: bool, cx: &Cx) -> bool {
    let tokens = cx.tokens;
    let (outer, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
    let rect = outer.shrink2(vec2(Space::SM, 0.0));
    let id = egui::Id::unique(("boo.tab_bar.crew_pop.row", pane.tabs()[member].id));
    let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, Radius::CONTROL, tokens.accent.gamma_multiply(WASH));
    } else if response.hovered() {
        painter.rect_filled(rect, Radius::CONTROL, tokens.hover);
    }
    let mid = rect.center().y;
    let mark = pos2(rect.left() + Space::MD + MARK / 2.0, mid);
    let agent = crew_row(pane, member, cx);
    match agent {
        Some(agent) => paint_state_mark(painter, mark, MARK, agent.state, tokens),
        None => {
            painter.circle_stroke(mark, MARK / 2.0 - 0.5, Stroke::new(1.0, tokens.text_muted));
        }
    }
    let left = mark.x + MARK / 2.0 + Space::ICON_GAP;
    let state = agent.map(|agent| agent.state);
    let word = state.map_or("No agent", |state| Status::from_state(state).word());
    let ink = match state {
        Some(State::NeedsInput) => Status::from_state(State::NeedsInput).color(tokens),
        _ => tokens.text_muted,
    };
    let word = painter.layout_no_wrap(word.into(), Type::Caption.font(), ink);
    let word_left = rect.right() - Space::MD - word.size().x;
    painter.galley(pos2(word_left, cap_top(&word, Type::Caption.size(), mid)), word, ink);
    let room = (word_left - Space::MD - left).max(0.0);
    let font = Type::Control.font();
    let mut job = egui::text::LayoutJob::simple_singleline(crew_label(pane, member, cx), font, tokens.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let name = painter.layout_job(job);
    painter.galley(pos2(left, cap_top(&name, Type::Control.size(), mid)), name, tokens.text);
    response.clicked()
}
