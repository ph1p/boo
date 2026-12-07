//! The title bar's workspace strip: pinned pills, then the top level in
//! model order, where the most recent loose workspaces and a tray per group
//! interleave as they do in the list, then "N more" for the rest. A jump
//! button (search, ⌘P) and "+" sit at the right end.
//!
//! A pill drags anywhere: a line marks where it lands, a wash on a tray
//! that it joins (dropped on the head or between two members), a ring on a
//! pill it stacks onto. A group head drags the whole group. A double click
//! on a pill, or Rename… in a head's menu, renames it in place
//! ([`super::inline_rename`]); a click on a head folds it at once.
//!
//! Every pill leads with its agent status glyph ([`agent_status`]); the
//! active one carries its branch. Switching to a workspace that is not in
//! the strip deals it in as the newest recent: the oldest recent collapses
//! out, then the recents slide in from the left one after another.
//!
//! When the strip is too narrow, [`fit`] gives way in a fixed order: recents
//! from the oldest (never the active one), then groups collapse, then
//! collapsed groups without the active workspace move into "N more", then
//! the jump button drops its shortcut. Pinned pills always show.
//!
//! ⌘1-⌘9 follow the strip's order, which the row publishes for the app and
//! the quick switcher ([`strip_target`], [`strip_digit`]).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use boo_app::themes::chrome::material::PILL_FILL_BOOST;
use boo_core::workspace::{top_level, WorkspaceGroup};
use boo_core::Id;
use boo_plugin::style::{paint_icon, Button, Icon, IconSize, Motion, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Color32, Galley, Key, Modifiers, Rect, Sense, Stroke, StrokeKind};

use super::agent_status::{self, Status};
use super::inline_rename::{self, Look, Rename, Target};
use super::key_hints;
use super::quick_switcher::Mru;
use super::text::{cap_top, drawable};
use super::workspace_drop::{self as rules, Drop, Laid};
use super::workspace_list::Entry;
use super::workspace_menu::{self, group_menu, group_tint, rgb, Menu};
use super::workspace_ops::WorkspaceOp;
use super::workspace_strip::metrics::{FILL_INK, SLIDE_SECS};
use super::workspace_strip::Slide;
use super::{ChromeAction, Cx, Tokens};
use crate::keys::Action;
use crate::workspaces::WorkspaceInfo;

/// Height of a pill, a group head, "N more", the jump button and "+".
pub const HEIGHT: f32 = Size::CONTROL;
/// Between two parts of the strip.
const GAP: f32 = 4.0;
/// A pill's padding before its glyph and after its name.
const PAD_LEFT: f32 = 6.0;
const PAD_RIGHT: f32 = 10.0;
/// The status glyph's box and the gap after it.
const GLYPH: f32 = agent_status::BOX;
const GLYPH_GAP: f32 = 6.0;
/// A name longer than this is cut short.
const NAME_MAX: f32 = 160.0;
/// While a name is edited: room for the cursor after the text, and the
/// least room, so an emptied name still gives a place to type.
const CURSOR: f32 = 2.0;
const RENAME_MIN: f32 = 24.0;
/// The active pill's branch chip.
const BRANCH_MAX: f32 = 140.0;
const BRANCH_HEIGHT: f32 = 20.0;
const BRANCH_PAD: f32 = 6.0;
const BRANCH_GAP: f32 = 8.0;
/// How many loose workspaces the strip keeps as recents at the least; more
/// when the room holds them (see `Row::fits`).
pub const RECENTS: usize = 4;
/// The pinned separator.
const SEPARATOR: f32 = 1.0;
const SEPARATOR_HEIGHT: f32 = 16.0;
/// A group's tray: its padding, its height and the gap between its pills.
/// The pad is the same on every side, so the hover fill of a head or pill
/// sits concentric in the tray: `Radius::CONTROL + TRAY_PAD` is
/// `Radius::ISLAND`.
const TRAY_PAD: f32 = 3.0;
const TRAY_HEIGHT: f32 = HEIGHT + 2.0 * TRAY_PAD;
const TRAY_GAP: f32 = 2.0;
/// A group head's padding, its chevron and its count badge.
const HEAD_PAD_LEFT: f32 = 4.0;
const HEAD_PAD_RIGHT: f32 = 8.0;
const CHEVRON: f32 = 14.0;
const COUNT_HEIGHT: f32 = 16.0;
/// "N more": padding, and its badge's size and inset.
const MORE_PAD_LEFT: f32 = 10.0;
const MORE_PAD_RIGHT: f32 = 6.0;
const BADGE: f32 = 10.0;
const BADGE_INSET: f32 = 2.0;
/// The jump button's padding.
const JUMP_PAD_LEFT: f32 = 6.0;
const JUMP_PAD_RIGHT: f32 = 5.0;
/// A shortcut chip.
const KBD_HEIGHT: f32 = 18.0;
const KBD_PAD: f32 = 4.0;
/// The overflow popover.
const POP_WIDTH: f32 = 320.0;
/// A group's dropdown: narrower, it lists only the group's members.
const GROUP_POP_WIDTH: f32 = 260.0;
const POP_LIST_MAX: f32 = 440.0;
const POP_FOOTER: f32 = 32.0;
const POP_SECTION: f32 = 23.0;
const POP_DROP: f32 = 4.0;
const POP_IN: f32 = 0.18;
/// The switch motion: a recent deals in from `DEAL_FROM` over `DEAL`,
/// `DEAL_DELAY + DEAL_STEP * i` after the switch; the dropped one collapses
/// over `LEAVE`, drifting `LEAVE_TO` to the right.
const DEAL: f32 = 0.18;
const DEAL_DELAY: f32 = 0.09;
const DEAL_STEP: f32 = 0.03;
const DEAL_FROM: f32 = -8.0;
const LEAVE: f32 = 0.15;
const LEAVE_TO: f32 = 12.0;
/// The active fill's fade.
const ACTIVE_FADE: f32 = 0.10;
/// The group chevron's turn.
const CHEVRON_TURN: f32 = 0.12;
/// The selected row's and a drop target's accent wash.
const WASH: f32 = 0.15;

/// Ease-out cubic of `t` clamped to 0..1: fast start, soft landing, no
/// overshoot.
fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Keeps the strip's recents (newest first): drops ids no longer
/// `eligible` and any past `cap`, puts a newly `active` eligible workspace
/// first, and fills up to `cap` from `mru`, then `eligible`'s own order.
/// Returns whether the active one was dealt in and the one it pushed out.
fn update_recents(
    recent: &mut Vec<Id>,
    eligible: &[Id],
    mru: &[Id],
    active: Option<Id>,
    cap: usize,
) -> (bool, Option<Id>) {
    recent.retain(|id| eligible.contains(id));
    recent.truncate(cap);
    let mut dealt = false;
    let mut leaving = None;
    if let Some(id) = active.filter(|id| eligible.contains(id) && !recent.contains(id)) {
        recent.insert(0, id);
        dealt = true;
        if recent.len() > cap {
            leaving = recent.pop();
        }
    }
    for id in mru.iter().chain(eligible) {
        if recent.len() >= cap {
            break;
        }
        if eligible.contains(id) && !recent.contains(id) {
            recent.push(*id);
        }
    }
    (dealt, leaving)
}

/// A group tray's widths, expanded and collapsed, whether it holds the
/// active workspace and whether the user collapsed it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct TrayWidth {
    open: f32,
    shut: f32,
    active: bool,
    collapsed: bool,
    /// The tray the user opened last: it collapses after every other.
    keep: bool,
}

/// What [`fit`] measures: everything left of "+".
#[derive(Clone, Debug, Default, PartialEq)]
struct Widths {
    /// Pinned pills and the separator, each with its gap.
    fixed: f32,
    recents: Vec<f32>,
    /// Which recent is the active workspace.
    active_recent: Option<usize>,
    trays: Vec<TrayWidth>,
    /// Loose workspaces that are not recents: "N more" shows for them.
    hidden: usize,
    more: f32,
    jump: f32,
    jump_compact: f32,
}

/// What shows: per recent and per tray, and whether the jump button is
/// only its icon.
#[derive(Clone, Debug, PartialEq)]
struct Fit {
    recents: Vec<bool>,
    collapsed: Vec<bool>,
    dropped: Vec<bool>,
    compact: bool,
}

impl Fit {
    /// Whether anything went to "N more", `base` loose ones aside.
    fn hides(&self, base: usize) -> bool {
        base > 0 || self.recents.iter().any(|shown| !shown) || self.dropped.iter().any(|d| *d)
    }
}

/// How many of `pills` (widths, most recent first) fit in `room`, each with
/// its gap; while some are left out, "N more" (`more`, with its gap) needs
/// room too.
fn loose_fit(pills: &[f32], room: f32, more: f32) -> usize {
    let mut used = 0.0;
    for (n, width) in pills.iter().enumerate() {
        let rest = if n + 1 < pills.len() { more } else { 0.0 };
        if used + width + GAP + rest > room {
            return n;
        }
        used += width + GAP;
    }
    pills.len()
}

/// Fits the strip into `room`: gives way recent by recent from the oldest
/// (never the active one), then collapses trays from the last (the one
/// the user opened last after all others), then drops
/// collapsed trays without the active workspace, then makes the jump
/// button compact. Pinned pills always show, so it may still overflow.
fn fit(widths: &Widths, room: f32) -> Fit {
    let mut fit = Fit {
        recents: vec![true; widths.recents.len()],
        collapsed: widths.trays.iter().map(|tray| tray.collapsed).collect(),
        dropped: vec![false; widths.trays.len()],
        compact: false,
    };
    let total = |fit: &Fit| {
        let mut sum = widths.fixed;
        for (width, shown) in widths.recents.iter().zip(&fit.recents) {
            if *shown {
                sum += width + GAP;
            }
        }
        for (i, tray) in widths.trays.iter().enumerate() {
            if !fit.dropped[i] {
                sum += if fit.collapsed[i] { tray.shut } else { tray.open } + GAP;
            }
        }
        if fit.hides(widths.hidden) {
            sum += widths.more + GAP;
        }
        sum + if fit.compact { widths.jump_compact } else { widths.jump }
    };
    while total(&fit) > room {
        let recents = fit.recents.len();
        if let Some(i) = (0..recents).rev().find(|&i| fit.recents[i] && Some(i) != widths.active_recent) {
            fit.recents[i] = false;
            continue;
        }
        let trays = widths.trays.len();
        let open = |i: &usize| !fit.collapsed[*i] && !fit.dropped[*i];
        let next = (0..trays).rev().filter(open).find(|&i| !widths.trays[i].keep);
        if let Some(i) = next.or_else(|| (0..trays).rev().find(open)) {
            fit.collapsed[i] = true;
            continue;
        }
        if let Some(i) = (0..trays).rev().find(|&i| !fit.dropped[i] && !widths.trays[i].active) {
            fit.dropped[i] = true;
            continue;
        }
        if !fit.compact {
            fit.compact = true;
            continue;
        }
        break;
    }
    fit
}

/// Whether every character of `query` (spaces aside) appears in `text` in
/// order, ignoring case.
fn fuzzy(query: &str, text: &str) -> bool {
    let mut chars = text.chars().flat_map(char::to_lowercase);
    query.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).all(|q| chars.any(|c| c == q))
}

/// A section of the overflow popover: its title and its workspaces.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Section {
    title: String,
    rows: Vec<usize>,
}

/// The overflow popover's sections for `query`: Needs attention (hidden
/// ones that ask for the user, the most urgent first), Not in strip (the
/// other hidden ones), In strip, then one per group. A workspace matches
/// when its name, branch or group's name does; empty sections drop out.
fn overflow_sections(
    workspaces: &[WorkspaceInfo],
    statuses: &[Status],
    hidden: &[usize],
    in_strip: &[usize],
    groups: &[(&str, Vec<usize>)],
    query: &str,
) -> Vec<Section> {
    let matches = |index: usize| {
        let ws = &workspaces[index];
        let group = groups.iter().find(|(_, members)| members.contains(&index)).map(|(name, _)| *name);
        query.trim().is_empty()
            || fuzzy(query, &ws.name)
            || ws.branch.as_deref().is_some_and(|branch| fuzzy(query, branch))
            || group.is_some_and(|name| fuzzy(query, name))
    };
    let status = |index: usize| statuses.get(index).copied().unwrap_or_default();
    let mut attention: Vec<usize> = hidden.iter().copied().filter(|&i| status(i).attention() && matches(i)).collect();
    attention.sort_by_key(|&i| std::cmp::Reverse(status(i).rank()));
    let rest: Vec<usize> = hidden.iter().copied().filter(|&i| !status(i).attention() && matches(i)).collect();
    let strip: Vec<usize> = in_strip.iter().copied().filter(|&i| matches(i)).collect();
    let mut out = vec![
        Section { title: "Needs attention".into(), rows: attention },
        Section { title: "Not in strip".into(), rows: rest },
        Section { title: "In strip".into(), rows: strip },
    ];
    for (name, members) in groups {
        out.push(Section {
            title: (*name).to_string(),
            rows: members.iter().copied().filter(|&i| matches(i)).collect(),
        });
    }
    out.retain(|section| !section.rows.is_empty());
    out
}

fn order_id() -> egui::Id {
    egui::Id::unique("boo.header.workspace_strip.order")
}

/// Publishes the strip's order for ⌘1-⌘9.
fn publish_order(ctx: &egui::Context, order: Vec<Id>) {
    ctx.data_mut(|data| data.insert_temp(order_id(), Arc::new(order)));
}

/// Forgets the strip's order: ⌘1-⌘9 go back to the workspaces' own order.
/// The header calls it when it draws no strip.
pub fn clear_order(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<Arc<Vec<Id>>>(order_id()));
}

fn order(ctx: &egui::Context) -> Option<Arc<Vec<Id>>> {
    ctx.data(|data| data.get_temp::<Arc<Vec<Id>>>(order_id()))
}

/// The workspace ⌘`digit` switches to: the strip's `digit`th when the strip
/// shows, else the workspaces' own (9 is the last).
pub fn strip_target(ctx: &egui::Context, workspaces: &[WorkspaceInfo], digit: u8) -> Option<usize> {
    match order(ctx) {
        Some(order) => {
            let id = order.get(usize::from(digit).checked_sub(1)?)?;
            workspaces.iter().position(|ws| ws.id == *id)
        }
        None => crate::workspaces::workspace_for_digit(digit, workspaces.len()),
    }
}

/// The digit of workspace `index`'s ⌘ shortcut, as [`strip_target`] reads it.
pub fn strip_digit(ctx: &egui::Context, workspaces: &[WorkspaceInfo], index: usize) -> Option<u8> {
    match order(ctx) {
        Some(order) => {
            let id = workspaces.get(index)?.id;
            order.iter().position(|o| *o == id).filter(|&p| p < 9).map(|p| p as u8 + 1)
        }
        None => key_hints::tab_digit(index, workspaces.len()),
    }
}

/// Where a pill sits: it sets the look and whether it drags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
    Pinned,
    Recent,
    Tray(usize),
}

#[derive(Clone, Copy, Debug)]
struct Placed {
    index: usize,
    rect: Rect,
}

/// A recent on its way out.
#[derive(Clone, Copy, Debug)]
struct Leaving {
    id: Id,
    since: f64,
    width: f32,
}

/// The overflow popover's state.
#[derive(Debug, Default)]
struct Popover {
    query: String,
    selected: usize,
    opened: f64,
    focus: bool,
}

/// A drag in progress: a workspace pill (and its zone) or a group head, and
/// whether it was let go this frame.
#[derive(Clone, Copy, Debug)]
enum Dragged {
    Pill(usize, Zone),
    Group(usize),
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    what: Dragged,
    released: bool,
}

/// What a drop would show while the drag goes on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    /// A wash on this run's tray (and a ring on its head): the drop joins.
    Tray(usize),
    /// A ring on this pill: the drop stacks onto it.
    Ring(usize),
    /// Room opened at this insertion line's x.
    Line(f32),
}

/// What stands in the room a drag opens: the dragged pill (and whether it
/// shows its branch chip) or tray, or a workspace dragged in from another
/// window.
#[derive(Clone, Debug)]
enum Filler {
    Pill(usize, bool),
    Tray(usize),
    Incoming(Arc<Galley>),
}

/// The shape that marks where a drag lands, at the strip's rest positions.
#[derive(Clone, Debug)]
struct Fill {
    what: Filler,
    /// Where its left edge goes; it slides there.
    left: f32,
    width: f32,
    /// Where the dragged thing rests and the room it gives up once it
    /// lands elsewhere; none for an incoming one.
    lifted: Option<(f32, f32)>,
    /// Keys its slide: one per drag, so a new one starts where it is.
    key: u64,
}

/// The room a drag opens where it would land and the room its source gives
/// up, along the strip's rest positions, and what stands in that room. A
/// frame sets it, the next draws it.
#[derive(Clone, Debug, Default)]
struct Gap {
    slide: Slide,
    fill: Option<Fill>,
}

impl Gap {
    /// No room anywhere, for the model order `order`.
    fn at_rest(order: Slide) -> Self {
        Gap { slide: order, fill: None }
    }

    /// How far a part resting at `x` moves aside, eased.
    fn shift(&self, ctx: &egui::Context, key: impl std::hash::Hash + std::fmt::Debug, x: f32) -> f32 {
        self.slide.shift(ctx, key, x)
    }

    /// Opens room at the insertion line `line` over `laid`, and gives up the
    /// dragged thing's own: the fill moves to where the room starts.
    fn open_at(&mut self, laid: &[Laid], line: f32) {
        let Some(fill) = self.fill.as_mut() else { return };
        let starts = laid.iter().flat_map(|item| {
            let (span, items) = match item {
                Laid::Item { span, .. } => (span, &[][..]),
                Laid::Group { span, items, .. } => (span, &items[..]),
            };
            std::iter::once(span.start).chain(items.iter().map(|(_, s)| s.start))
        });
        let start = starts.filter(|&s| s >= line).min_by(f32::total_cmp).unwrap_or(line + GAP / 2.0);
        self.slide.open = Some((line, fill.width + GAP));
        self.slide.hole = fill.lifted;
        fill.left = start - fill.lifted.filter(|(at, _)| start > at + 0.5).map_or(0.0, |(_, w)| w);
    }

    /// Whether group `g` is lifted out of the strip.
    fn lifts_tray(&self, g: usize) -> bool {
        matches!(self.fill, Some(Fill { what: Filler::Tray(t), .. }) if t == g)
    }

    /// Whether workspace `index` is lifted out of the strip.
    fn lifts_pill(&self, index: usize) -> bool {
        matches!(self.fill, Some(Fill { what: Filler::Pill(i, _), .. }) if i == index)
    }
}

/// What the row keeps between frames.
#[derive(Debug, Default)]
pub struct Row {
    mru: Mru,
    /// The strip's recents, newest first.
    recent: Vec<Id>,
    started: bool,
    deal_at: Option<f64>,
    /// The recents the last switch brought in: only they deal; the others
    /// slide to their new places.
    dealing: Vec<Id>,
    /// Where each recent was last drawn, and the place each one that stays
    /// slides from after a switch.
    xs: HashMap<Id, f32>,
    slides: HashMap<Id, f32>,
    leaving: Option<Leaving>,
    /// Each workspace's last pill width, for the one that leaves.
    widths: HashMap<Id, f32>,
    popover: Option<Popover>,
    pills: Vec<Placed>,
    heads: Vec<(usize, Rect)>,
    /// What this frame drew, in model order, for drops.
    laid: Vec<Laid>,
    /// The top-level group runs: group index and member range.
    runs: Vec<(usize, Range<usize>)>,
    /// An open inline rename of a pill or a head.
    renaming: Option<Rename>,
    /// How many loose pills the room held last frame: the recents grow to
    /// it, so "N more" only takes what does not fit.
    fits: usize,
    /// The group the user opened last: its tray stays open the longest.
    opened: Option<String>,
    group_pop: Option<GroupPop>,
    /// The room a drag, here or from another window, opens.
    gap: Gap,
}

/// What every part of one frame reads.
struct Frame<'a> {
    ctx: egui::Context,
    cx: &'a Cx<'a>,
    painter: egui::Painter,
    clip: Rect,
    mid: f32,
    active: Option<usize>,
    statuses: Vec<Status>,
    names: Vec<Arc<Galley>>,
    /// The workspace whose name is being edited: its name is the typed
    /// text, drawn by the field instead of the face.
    renaming: Option<usize>,
    branch: Option<Arc<Galley>>,
    digits: Vec<Option<u8>>,
    groups: Vec<WorkspaceGroup>,
    group_of: Vec<Option<usize>>,
    /// The strip at rest in the model order, for [`Gap::slide`].
    rest: Slide,
}

/// What a group head shows.
struct HeadLook<'a> {
    name: &'a Arc<Galley>,
    count: &'a Arc<Galley>,
    aggregate: Status,
    collapsed: bool,
    /// Whether it would show open, kept over the other trays: if not, a
    /// click drops its members down in a popover instead.
    fits_open: bool,
}

/// A group's members dropped down from its head, for a tray the strip has
/// no room to open.
#[derive(Clone, Debug)]
struct GroupPop {
    group: String,
    opened: f64,
}

/// `text` laid out in one line of `kind`, cut short at `max`.
fn line(painter: &egui::Painter, ctx: &egui::Context, text: &str, kind: Type, color: Color32, max: f32) -> Arc<Galley> {
    let font = kind.font();
    let mut job = egui::text::LayoutJob::simple_singleline(drawable(ctx, &font, text).into_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max.max(0.0));
    painter.layout_job(job)
}

/// The room for a name `width` wide: more while it is `edited`, for the
/// cursor and for an emptied name.
fn name_room(width: f32, edited: bool) -> f32 {
    if edited {
        (width + CURSOR).max(RENAME_MIN)
    } else {
        width
    }
}

/// A shortcut chip's width for its label.
fn kbd_width(label: &Galley) -> f32 {
    (label.size().x + 2.0 * KBD_PAD).max(KBD_HEIGHT).ceil()
}

/// Paints a shortcut chip with `label`, its left edge at `left`.
fn paint_kbd(painter: &egui::Painter, left: f32, mid: f32, label: Arc<Galley>, tokens: &Tokens) {
    let rect = Rect::from_min_size(pos2(left, mid - KBD_HEIGHT / 2.0), vec2(kbd_width(&label), KBD_HEIGHT));
    painter.rect_stroke(rect, Radius::SM, Stroke::new(1.0, tokens.border), StrokeKind::Inside);
    let at = pos2(rect.center().x - label.size().x / 2.0, cap_top(&label, Type::Caption.size(), mid));
    painter.galley(at, label, tokens.text_muted);
}

/// `rect` moved by how far the pointer has travelled since the press.
fn follow(ctx: &egui::Context, rect: Rect) -> Rect {
    let press = ctx.input(|i| i.pointer.press_origin());
    match (press, ctx.pointer_interact_pos()) {
        (Some(press), Some(pointer)) => rect.translate(pointer - press),
        _ => rect,
    }
}

/// Paints the shape that marks where a drag lands: the dragged pill or
/// tray, faint, sliding to the room the strip makes for it.
/// A tray's wash and hairline: its group colour, or a neutral grey for an
/// uncoloured group, a step stronger than any loose pill's fill. Translucent
/// materials wash out fills, so they get the bar's boost.
/// A pill's width around a name `name` wide, with `extra` beside it.
fn pill_width(name: f32, extra: f32) -> f32 {
    (PAD_LEFT + GLYPH + GLYPH_GAP + name + extra + PAD_RIGHT).ceil()
}

fn tray_colors(frame: &Frame, g: usize) -> (Color32, Color32) {
    let tokens = frame.cx.tokens;
    let boost = if tokens.material.island_alpha() < 1.0 { PILL_FILL_BOOST as f32 } else { 1.0 };
    let (base, fill, edge) = match group_tint(&frame.groups[g]) {
        Some(tint) => (tint, 0.14, 0.4),
        None => (tokens.text_muted, 0.1, 0.25),
    };
    (base.gamma_multiply(fill * boost), base.gamma_multiply(edge))
}

fn paint_fill(frame: &Frame, gap: &Gap) {
    let Some(fill) = &gap.fill else { return };
    let ctx = &frame.ctx;
    let tokens = frame.cx.tokens;
    let id = egui::Id::unique(("boo.workspace_row.fill", fill.key));
    let left = ctx.animate_value_with_time(id, fill.left, Motion::secs(ctx, SLIDE_SECS));
    let height = if matches!(fill.what, Filler::Tray(_)) { TRAY_HEIGHT } else { HEIGHT };
    let rect = Rect::from_min_size(pos2(left, frame.mid - height / 2.0), vec2(fill.width, height));
    let mut ink = frame.painter.clone();
    ink.multiply_opacity(FILL_INK);
    match &fill.what {
        Filler::Tray(g) => {
            let (fill, edge) = tray_colors(frame, *g);
            frame.painter.rect_filled(rect, Radius::ISLAND, fill.gamma_multiply(FILL_INK));
            frame.painter.rect_stroke(rect, Radius::ISLAND, Stroke::new(1.0, edge), StrokeKind::Inside);
        }
        Filler::Pill(index, chip) => {
            frame.painter.rect_filled(rect, Radius::CONTROL, tokens.hover);
            frame.paint_pill(&ink, rect, *index, *chip, 0.0, 0.0, 0.0);
        }
        Filler::Incoming(name) => {
            frame.painter.rect_filled(rect, Radius::CONTROL, tokens.hover);
            let name = name.clone();
            let at = pos2(rect.left() + PAD_LEFT + GLYPH + GLYPH_GAP, cap_top(&name, Type::Control.size(), frame.mid));
            ink.galley(at, name, tokens.text);
        }
    }
}

impl Frame<'_> {
    /// A pill's width: padding, glyph, name and, when `chip`, the active
    /// one's branch.
    fn pill_width(&self, index: usize, chip: bool) -> f32 {
        let branch = match (&self.branch, chip && self.active == Some(index)) {
            (Some(branch), true) => BRANCH_GAP + branch.size().x + 2.0 * BRANCH_PAD,
            _ => 0.0,
        };
        pill_width(self.name_width(index), branch)
    }

    /// The room for a pill's name: the name, or the typed text and the
    /// cursor while it is edited.
    fn name_width(&self, index: usize) -> f32 {
        name_room(self.names[index].size().x, self.renaming == Some(index))
    }

    /// The type style and ink of a pill's name.
    fn name_look(&self, index: usize, hover: f32) -> (Type, Color32) {
        let tokens = self.cx.tokens;
        if self.active == Some(index) {
            (Type::ControlStrong, tokens.tab_active_text)
        } else {
            (Type::Control, tokens.text_muted.lerp_to_gamma(tokens.text, hover))
        }
    }

    /// Where a pill's name sits in `rect`: the label's box, which the
    /// rename field takes so the text stays in place.
    fn name_rect(&self, rect: Rect, index: usize) -> Rect {
        let (kind, _) = self.name_look(index, 0.0);
        let name = &self.names[index];
        let left = rect.left() + PAD_LEFT + GLYPH + GLYPH_GAP;
        let top = cap_top(name, kind.size(), rect.center().y);
        Rect::from_min_size(pos2(left, top), vec2(self.name_width(index), name.size().y))
    }

    /// Paints the glyph of workspace `index` centred at `center`: its
    /// status, or a pin for an idle pinned one.
    fn glyph(&self, painter: &egui::Painter, index: usize, center: egui::Pos2) {
        let ws = &self.cx.model.workspaces[index];
        let status = self.statuses[index];
        let color = ws.color.map(rgb);
        if ws.pinned && status == Status::Idle {
            paint_icon(painter, center, Icon::Pin, IconSize::INLINE, color.unwrap_or(self.cx.tokens.text_muted));
        } else {
            let id = egui::Id::unique(("boo.workspace_status", ws.id));
            agent_status::paint(&self.ctx, painter, id, center, status, color, self.cx.tokens);
        }
    }

    /// Paints a pill's face in `rect`: fill, glyph, name, branch. As
    /// `close` goes from 0 to 1 the glyph gives way to the close X.
    #[allow(clippy::too_many_arguments)]
    fn paint_pill(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        index: usize,
        chip: bool,
        hover: f32,
        on: f32,
        close: f32,
    ) {
        let tokens = self.cx.tokens;
        if on > 0.0 {
            painter.rect_filled(rect, Radius::CONTROL, tokens.tab_active.gamma_multiply(on));
        }
        if hover > 0.0 {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover.gamma_multiply(hover));
        }
        let mid = rect.center().y;
        let glyph = pos2(rect.left() + PAD_LEFT + GLYPH / 2.0, mid);
        if close < 1.0 {
            let mut faded = painter.clone();
            faded.multiply_opacity(1.0 - close);
            self.glyph(&faded, index, glyph);
        }
        let is_active = self.active == Some(index);
        let (_, ink) = self.name_look(index, hover);
        if close > 0.0 {
            paint_icon(painter, glyph, Icon::X, IconSize::INLINE, ink.gamma_multiply(close));
        }
        let name = self.name_rect(rect, index);
        if self.renaming != Some(index) {
            painter.galley(name.min, self.names[index].clone(), ink);
        }
        if let (true, true, Some(branch)) = (chip, is_active, &self.branch) {
            let x = name.right() + BRANCH_GAP;
            let width = branch.size().x + 2.0 * BRANCH_PAD;
            let chip = Rect::from_min_size(pos2(x, mid - BRANCH_HEIGHT / 2.0), vec2(width, BRANCH_HEIGHT));
            painter.rect_stroke(chip, Radius::SM, Stroke::new(1.0, tokens.border), StrokeKind::Inside);
            let at = pos2(x + BRANCH_PAD, cap_top(branch, Type::MonoCaption.size(), mid));
            painter.galley(at, branch.clone(), tokens.text_faint);
        }
    }
}

impl Row {
    /// Whether a pill or a head is being renamed: the header then claims
    /// the keyboard.
    pub fn renaming(&self) -> bool {
        self.renaming.is_some()
    }

    /// Drops an open rename, as when the strip goes away.
    pub fn stop_renaming(&mut self) {
        self.renaming = None;
    }

    /// Draws the strip in `rect`, laid out within `span` (from clear of the
    /// traffic lights to the title bar's right end). Adds what it occupies
    /// (for the window drag) and the actions of its clicks; returns where
    /// it ends.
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
        crate::digits::mark(ui, rect, crate::digits::Level::Workspaces);
        let workspaces = &model.workspaces;
        let count = workspaces.len();
        let active = model.active.filter(|&i| i < count);
        let ids: Vec<Id> = workspaces.iter().map(|ws| ws.id).collect();
        let now = ctx.input(|i| i.time);
        let reduced = Motion::reduced(&ctx);

        let groups = cx.core.read_settings(|settings| settings.workspace_groups());
        let group_of = workspace_menu::group_of_each(workspaces, &groups);
        let members: Vec<Vec<usize>> =
            (0..groups.len()).map(|g| (0..count).filter(|&i| group_of[i] == Some(g)).collect()).collect();

        // Recents: the loose workspaces most recently shown.
        if let Some(a) = active {
            if self.mru.touch(ids[a]) {
                self.mru.retain(&ids);
            }
        }
        let loose: Vec<usize> = (0..count).filter(|&i| !workspaces[i].pinned && group_of[i].is_none()).collect();
        let eligible: Vec<Id> = loose.iter().map(|&i| ids[i]).collect();
        let mru: Vec<Id> = self.mru.order(&ids).into_iter().map(|i| ids[i]).collect();
        let before = self.recent.clone();
        let cap = self.fits.max(RECENTS);
        let (dealt, left) = update_recents(&mut self.recent, &eligible, &mru, active.map(|a| ids[a]), cap);
        if self.started && !reduced {
            if dealt {
                self.deal_at = Some(now);
                self.dealing = self.recent.iter().copied().filter(|id| !before.contains(id)).collect();
                self.slides = self
                    .recent
                    .iter()
                    .filter_map(|id| self.xs.get(id).map(|&x| (*id, x)))
                    .filter(|(id, _)| !self.dealing.contains(id))
                    .collect();
            }
            if let Some(id) = left {
                if let Some(&width) = self.widths.get(&id) {
                    self.leaving = Some(Leaving { id, since: now, width });
                }
            }
        }
        self.started = true;
        if self.leaving.is_some_and(|l| {
            reduced || now - l.since >= f64::from(LEAVE) || !ids.contains(&l.id) || self.recent.contains(&l.id)
        }) {
            self.leaving = None;
        }
        self.xs.retain(|id, _| self.recent.contains(id));
        let position = |id: &Id| ids.iter().position(|w| w == id);
        let recents: Vec<usize> = self.recent.iter().filter_map(position).collect();
        let pinned: Vec<usize> = (0..count).filter(|&i| workspaces[i].pinned).collect();
        let trays: Vec<usize> = (0..groups.len()).filter(|&g| !members[g].is_empty()).collect();

        // Measure.
        let painter = ui.painter().with_clip_rect(rect);
        // A name being edited measures the typed text, so its pill grows
        // and shrinks as the user types.
        let renaming = self.renaming.as_ref().and_then(|rename| {
            let index = workspaces.iter().position(|ws| rename.is(&Target::Workspace(ws.id)))?;
            Some((index, rename.text.as_str()))
        });
        let names: Vec<Arc<Galley>> = workspaces
            .iter()
            .enumerate()
            .map(|(i, ws)| {
                let kind = if active == Some(i) { Type::ControlStrong } else { Type::Control };
                let text = renaming.filter(|(at, _)| *at == i).map_or(ws.name.as_str(), |(_, text)| text);
                line(&painter, &ctx, text, kind, tokens.text, NAME_MAX)
            })
            .collect();
        let renaming = renaming.map(|(index, _)| index);
        let branch = active
            .and_then(|a| workspaces[a].branch.as_deref())
            .map(|b| line(&painter, &ctx, b, Type::MonoCaption, tokens.text_faint, BRANCH_MAX - 2.0 * BRANCH_PAD));
        let statuses = Status::each(workspaces, &model.agents);
        let mut frame = Frame {
            ctx: ctx.clone(),
            cx,
            painter,
            clip: rect,
            mid: rect.center().y,
            active,
            statuses,
            names,
            renaming,
            branch,
            digits: vec![None; count],
            groups,
            group_of,
            rest: Slide::at_rest(&ids),
        };
        let gap = self.gap.clone();
        let head_names: Vec<Arc<Galley>> = frame
            .groups
            .iter()
            .map(|group| {
                let edited = self.renaming.as_ref().filter(|r| r.is(&Target::Group(group.id.clone())));
                let text = edited.map_or(group.name.as_str(), |r| r.text.as_str());
                line(&frame.painter, &ctx, text, Type::ControlStrong, tokens.text_muted, NAME_MAX)
            })
            .collect();
        let edited_head = frame
            .groups
            .iter()
            .position(|group| self.renaming.as_ref().is_some_and(|r| r.is(&Target::Group(group.id.clone()))));
        let head_room = |g: usize| name_room(head_names[g].size().x, edited_head == Some(g));
        let counts: Vec<Arc<Galley>> = members
            .iter()
            .map(|m| frame.painter.layout_no_wrap(m.len().to_string(), Type::CaptionStrong.font(), tokens.text_muted))
            .collect();
        let aggregate: Vec<Status> =
            members.iter().map(|m| Status::most_urgent(m.iter().map(|&i| frame.statuses[i]))).collect();
        let head_width = |g: usize| {
            let glyph = if aggregate[g] == Status::Idle { 0.0 } else { GLYPH_GAP + GLYPH };
            let badge = (counts[g].size().x + 2.0 * KBD_PAD).max(COUNT_HEIGHT);
            (HEAD_PAD_LEFT + CHEVRON + GLYPH_GAP + head_room(g) + GLYPH_GAP + badge + glyph + HEAD_PAD_RIGHT).ceil()
        };
        let tray_members = |g: usize, collapsed: bool| -> Vec<usize> {
            members[g].iter().copied().filter(|&i| !collapsed || active == Some(i)).collect()
        };
        let tray_width = |frame: &Frame, g: usize, collapsed: bool| {
            let pills: f32 = tray_members(g, collapsed).iter().map(|&i| TRAY_GAP + frame.pill_width(i, false)).sum();
            TRAY_PAD + head_width(g) + pills + TRAY_PAD
        };
        let more_label = |frame: &Frame, n: usize| {
            frame.painter.layout_no_wrap(format!("{n} more"), Type::Control.font(), tokens.text_muted)
        };
        let more_width =
            |label: &Galley| (MORE_PAD_LEFT + label.size().x + Space::XXS + CHEVRON + MORE_PAD_RIGHT).ceil();
        let jump_key = key_hints::action_label(Action::QuickSwitcher, model.mac)
            .map(|key| frame.painter.layout_no_wrap(key, Type::Caption.font(), tokens.text_muted));
        let jump_width = (JUMP_PAD_LEFT
            + IconSize::STANDARD
            + jump_key.as_ref().map_or(0.0, |key| GLYPH_GAP + kbd_width(key))
            + JUMP_PAD_RIGHT)
            .ceil();

        let separator = !pinned.is_empty() && (!recents.is_empty() || !trays.is_empty());
        let fixed = pinned.iter().map(|&i| frame.pill_width(i, true) + GAP).sum::<f32>()
            + if separator { SEPARATOR + GAP } else { 0.0 };
        let widths = Widths {
            fixed,
            recents: recents.iter().map(|&i| frame.pill_width(i, true)).collect(),
            active_recent: active.and_then(|a| recents.iter().position(|&i| i == a)),
            trays: trays
                .iter()
                .map(|&g| TrayWidth {
                    open: tray_width(&frame, g, false),
                    shut: tray_width(&frame, g, true),
                    active: active.is_some_and(|a| members[g].contains(&a)),
                    collapsed: frame.groups[g].is_collapsed,
                    keep: self.opened.as_deref() == Some(frame.groups[g].id.as_str()),
                })
                .collect(),
            hidden: loose.len() - recents.len(),
            more: more_width(&more_label(&frame, count)),
            jump: jump_width,
            jump_compact: HEIGHT,
        };
        let room = span.end - span.start - HEIGHT - GAP;
        let fitted = fit(&widths, room);
        // Whether each tray would show open if it were the one kept.
        let fits_open: Vec<bool> = (0..trays.len())
            .map(|t| {
                if !fitted.collapsed[t] {
                    return true;
                }
                let mut w = widths.clone();
                for (i, tray) in w.trays.iter_mut().enumerate() {
                    tray.keep = i == t;
                }
                w.trays[t].collapsed = false;
                !fit(&w, room).collapsed[t]
            })
            .collect();
        // How many loose pills the room holds beside the rest, most recent
        // first; next frame's recents grow or shrink to it.
        let trays_width: f32 =
            widths.trays.iter().map(|tray| if tray.collapsed { tray.shut } else { tray.open } + GAP).sum();
        let by_recency: Vec<usize> = mru.iter().filter_map(position).filter(|i| loose.contains(i)).collect();
        let fits = loose_fit(
            &by_recency.iter().map(|&i| frame.pill_width(i, true)).collect::<Vec<_>>(),
            room - widths.fixed - trays_width - widths.jump,
            widths.more + GAP,
        );
        if fits != self.fits {
            self.fits = fits;
            ctx.request_repaint();
        }

        // The top level in model order: loose workspaces and groups
        // interleave freely.
        let tops: Vec<top_level::TopItem> = {
            let slots: Vec<top_level::Slot> = (0..count)
                .map(|i| top_level::Slot {
                    pinned: workspaces[i].pinned,
                    group: frame.group_of[i].map(|g| frame.groups[g].id.as_str()),
                })
                .collect();
            top_level::items(&slots)
        };

        // Who shows where, and the strip's order for ⌘1-⌘9.
        let shown_recents: Vec<usize> =
            recents.iter().zip(&fitted.recents).filter(|(_, shown)| **shown).map(|(&i, _)| i).collect();
        let shown_trays: Vec<(usize, bool, bool)> = trays
            .iter()
            .enumerate()
            .filter(|&(t, _)| !fitted.dropped[t])
            .map(|(t, &g)| (g, fitted.collapsed[t], fits_open[t]))
            .collect();
        let mut hidden: Vec<usize> = loose.iter().copied().filter(|i| !shown_recents.contains(i)).collect();
        for (t, &g) in trays.iter().enumerate() {
            if fitted.dropped[t] {
                hidden.extend(&members[g]);
            }
        }
        let mut strip: Vec<usize> = pinned.clone();
        for top in &tops {
            match top {
                top_level::TopItem::Workspace(i) if shown_recents.contains(i) => strip.push(*i),
                top_level::TopItem::Group { members: run, .. }
                    if shown_trays.iter().any(|&(g, ..)| frame.group_of[run.start] == Some(g)) =>
                {
                    strip.extend(run.clone());
                }
                _ => {}
            }
        }
        publish_order(&ctx, strip.iter().map(|&i| ids[i]).collect());
        for (p, &i) in strip.iter().enumerate().take(9) {
            frame.digits[i] = Some(p as u8 + 1);
        }

        // Draw, left to right.
        self.pills.clear();
        self.heads.clear();
        self.laid.clear();
        self.runs.clear();
        let mid = frame.mid;
        let mut x = span.start;
        let mut drag = None;
        for &i in &pinned {
            let width = frame.pill_width(i, true);
            let slot = Rect::from_min_size(pos2(x, mid - HEIGHT / 2.0), vec2(width, HEIGHT));
            self.pill(ui, &frame, slot, i, Zone::Pinned, (0.0, 1.0), occupied, actions, &mut drag);
            self.laid.push(Laid::Item { index: i, span: slot.left()..slot.right() });
            x += width + GAP;
        }
        if separator {
            let bar = Rect::from_center_size(pos2(x + SEPARATOR / 2.0, mid), vec2(SEPARATOR, SEPARATOR_HEIGHT));
            frame.painter.rect_filled(bar, 0.0, tokens.border);
            x += SEPARATOR + GAP;
        }
        let since_deal = self.deal_at.map(|at| (now - at) as f32);
        let mut moving = false;
        // After the pinned pills, the top level in model order: the shown
        // recents and the trays interleave as the list does.
        for top in &tops {
            match top {
                top_level::TopItem::Workspace(i) => {
                    let i = *i;
                    if shown_recents.contains(&i) {
                        let width = frame.pill_width(i, true);
                        let slot = Rect::from_min_size(pos2(x, mid - HEIGHT / 2.0), vec2(width, HEIGHT));
                        // Newcomers deal in, one after another; the others
                        // slide over to their new places while the leaving
                        // one collapses.
                        let shift = match self.dealing.iter().position(|id| *id == ids[i]) {
                            Some(k) => {
                                let e = since_deal
                                    .map_or(1.0, |t| ease_out((t - DEAL_DELAY - DEAL_STEP * k as f32) / DEAL));
                                moving |= e < 1.0;
                                (DEAL_FROM * (1.0 - e), e)
                            }
                            None => match (self.slides.get(&ids[i]), since_deal) {
                                (Some(&from), Some(t)) => {
                                    let e = ease_out(t / LEAVE);
                                    moving |= e < 1.0;
                                    ((from - x) * (1.0 - e), 1.0)
                                }
                                _ => (0.0, 1.0),
                            },
                        };
                        self.xs.insert(ids[i], x);
                        let aside = if gap.lifts_pill(i) { 0.0 } else { gap.shift(&ctx, ids[i], slot.left()) };
                        let shift = (shift.0 + aside, shift.1);
                        self.pill(ui, &frame, slot, i, Zone::Recent, shift, occupied, actions, &mut drag);
                        self.laid.push(Laid::Item { index: i, span: slot.left()..slot.right() });
                        self.widths.insert(ids[i], width);
                        x += width + GAP;
                    } else if let Some(leaving) = self.leaving.filter(|l| l.id == ids[i]) {
                        let e = ease_out((now - leaving.since) as f32 / LEAVE);
                        let slot = Rect::from_min_size(
                            pos2(x + LEAVE_TO * e, mid - HEIGHT / 2.0),
                            vec2(leaving.width, HEIGHT),
                        );
                        // Clipped to the room it still takes, so what
                        // follows never slides under it.
                        let room =
                            Rect::from_min_size(pos2(x, rect.top()), vec2(leaving.width * (1.0 - e), rect.height()));
                        let mut faded = frame.painter.with_clip_rect(room.intersect(frame.clip));
                        faded.multiply_opacity(1.0 - e);
                        frame.paint_pill(&faded, slot, i, false, 0.0, 0.0, 0.0);
                        x += (leaving.width + GAP) * (1.0 - e);
                        ctx.request_repaint();
                    }
                }
                top_level::TopItem::Group { members: run_members, .. } => {
                    let Some(g) = frame.group_of[run_members.start] else { continue };
                    let run = self.runs.len();
                    self.runs.push((g, run_members.clone()));
                    let Some(&(_, collapsed, fits_open)) = shown_trays.iter().find(|(t, ..)| *t == g) else { continue };
                    let width = tray_width(&frame, g, collapsed);
                    let tray = Rect::from_min_size(pos2(x, mid - TRAY_HEIGHT / 2.0), vec2(width, TRAY_HEIGHT));
                    // A dragged tray leaves the strip: the fill stands in for
                    // it. The others make room by their edges, so a tray a
                    // pill drops into grows.
                    let lifted = gap.lifts_tray(g);
                    let (left, right) = if lifted {
                        (0.0, 0.0)
                    } else {
                        (
                            gap.shift(&ctx, ("tray", g), tray.left()),
                            gap.shift(&ctx, ("tray-end", g), tray.right() - 0.5),
                        )
                    };
                    let shown = Rect::from_min_max(tray.min + vec2(left, 0.0), tray.max + vec2(right, 0.0));
                    let rest_painter = frame.painter.clone();
                    if lifted {
                        frame.painter.multiply_opacity(0.0);
                    }
                    // The tray holds its head and members in one island, washed
                    // and edged in its group colour so it reads apart from loose
                    // pills.
                    let (fill, edge) = tray_colors(&frame, g);
                    frame.painter.rect_filled(shown, Radius::ISLAND, fill);
                    frame.painter.rect_stroke(shown, Radius::ISLAND, Stroke::new(1.0, edge), StrokeKind::Inside);
                    occupied.push(shown);
                    let head =
                        Rect::from_min_size(pos2(x + TRAY_PAD + left, mid - HEIGHT / 2.0), vec2(head_width(g), HEIGHT));
                    let look = HeadLook {
                        name: &head_names[g],
                        count: &counts[g],
                        aggregate: aggregate[g],
                        collapsed,
                        fits_open,
                    };
                    self.head(ui, &frame, head, g, look, occupied, actions, &mut drag);
                    let mut px = head.right();
                    let mut pills = Vec::new();
                    for i in tray_members(g, collapsed) {
                        px += TRAY_GAP;
                        let width = frame.pill_width(i, false);
                        let slot = Rect::from_min_size(pos2(px, mid - HEIGHT / 2.0), vec2(width, HEIGHT));
                        let aside =
                            if gap.lifts_pill(i) || lifted { 0.0 } else { gap.shift(&ctx, ids[i], slot.left()) };
                        self.pill(ui, &frame, slot, i, Zone::Tray(g), (aside, 1.0), occupied, actions, &mut drag);
                        pills.push((i, slot.left()..slot.right()));
                        px += width;
                    }
                    frame.painter = rest_painter;
                    self.laid.push(Laid::Group {
                        run,
                        group: g,
                        members: run_members.clone(),
                        span: tray.left()..tray.right(),
                        head: head.left()..head.right(),
                        items: pills,
                    });
                    x += width + GAP;
                }
            }
        }
        if moving {
            ctx.request_repaint();
        } else {
            self.deal_at = None;
            self.dealing.clear();
            self.slides.clear();
        }
        paint_fill(&frame, &gap);
        let more = (!hidden.is_empty()).then(|| {
            let label = more_label(&frame, hidden.len());
            let button = Rect::from_min_size(pos2(x, mid - HEIGHT / 2.0), vec2(more_width(&label), HEIGHT));
            let button = button.translate(vec2(gap.shift(&ctx, "more", button.left()), 0.0));
            self.more(ui, &frame, button, label, &hidden, now, occupied);
            button
        });
        let end = more.map_or(x, |button| button.right() + GAP);

        // The right end: jump, then "+".
        let jump_w = if fitted.compact { HEIGHT } else { widths.jump };
        let plus_left = (span.end - HEIGHT).max(end + jump_w + GAP);
        let plus = Rect::from_min_size(pos2(plus_left, mid - HEIGHT / 2.0), vec2(HEIGHT, HEIGHT));
        let jump = Rect::from_min_size(pos2(plus.left() - GAP - jump_w, mid - HEIGHT / 2.0), vec2(jump_w, HEIGHT));
        self.jump(ui, &frame, jump, if fitted.compact { None } else { jump_key }, occupied, actions);
        let tooltip = super::tab_bar::action_tooltip("New Workspace", Action::NewWorkspace);
        let button = Button::icon_only(Icon::Plus).square(HEIGHT, IconSize::INLINE).tooltip(tooltip);
        if ui.put(plus, button).clicked() {
            actions.push(ChromeAction::NewWorkspace);
        }
        key_hints::register_action(&ctx, plus, Action::NewWorkspace, model.mac, key_hints::Place::Bottom);
        occupied.push(plus);

        match more {
            Some(button) => {
                let groups: Vec<(&str, Vec<usize>)> =
                    trays.iter().map(|&g| (frame.groups[g].name.as_str(), members[g].clone())).collect();
                let in_strip: Vec<usize> = pinned.iter().chain(&shown_recents).copied().collect();
                self.overflow(&frame, button, &hidden, &in_strip, &groups, now, actions);
            }
            None => self.popover = None,
        }
        self.group_popover(&frame, &members, now, actions);
        match drag {
            Some(drag) => self.drop(&frame, drag, actions),
            None => self.gap = self.incoming(&frame),
        }
        if self.widths.len() > count * 2 + 8 {
            self.widths.retain(|id, _| ids.contains(id));
        }
        plus.right()
    }

    /// One workspace pill in `slot`, drawn `shift` (x offset, opacity) from
    /// it. Notes a drag of it in `drag`.
    #[allow(clippy::too_many_arguments)]
    fn pill(
        &mut self,
        ui: &mut egui::Ui,
        frame: &Frame,
        slot: Rect,
        index: usize,
        zone: Zone,
        shift: (f32, f32),
        occupied: &mut Vec<Rect>,
        actions: &mut Vec<ChromeAction>,
        drag: &mut Option<Drag>,
    ) {
        let ctx = &frame.ctx;
        let model = frame.cx.model;
        let tokens = frame.cx.tokens;
        let ws = &model.workspaces[index];
        let id = egui::Id::unique(("boo.header.workspace", ws.id));
        let sense = if zone == Zone::Pinned { Sense::click() } else { Sense::click_and_drag() };
        let response = ui.interact(slot, id, sense);
        if zone == Zone::Pinned {
            response.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
        } else {
            super::drag::grab_on_hover(&response);
        }
        let is_active = frame.active == Some(index);
        let hover_secs = Motion::secs(ctx, Motion::HOVER);
        // Over the close X the pill still counts as hovered.
        let pointed = response.hovered() || (response.contains_pointer() && !super::drag::any_active(ctx));
        let hover = ctx.animate_bool_with_time(id.with("hover"), pointed && !is_active, hover_secs);
        let on = ctx.animate_bool_with_time(id.with("active"), is_active, Motion::secs(ctx, ACTIVE_FADE));
        let dragged = ctx.dragged_id() == Some(id);
        let mut painter = frame.painter.clone();
        painter.multiply_opacity(shift.1);
        let draw = slot.translate(vec2(shift.0, 0.0));
        let chip = !matches!(zone, Zone::Tray(_));
        let renaming = frame.renaming == Some(index);
        // Hovering a pill turns its glyph into a close X: the X needs no
        // room of its own, so the pill stays as narrow as its name.
        let closable = model.workspaces.len() > 1 && !ws.pinned;
        let reach = closable && response.contains_pointer() && !renaming && !dragged && !super::drag::any_active(ctx);
        let close = ctx.animate_bool_with_time(id.with("close"), reach, hover_secs);
        // The X takes clicks only once it fully shows, and never as the
        // second click of a double-click: that one renames the pill.
        let clicked_at = id.with("clicked-at");
        let now = ctx.input(|i| i.time);
        let pairing = ctx.options(|o| o.input_options.max_double_click_delay);
        let last = ctx.data(|d| d.get_temp::<f64>(clicked_at)).unwrap_or(f64::NEG_INFINITY);
        let armed = reach && close >= 1.0 && now - last > pairing;
        let mut closing = false;
        if armed {
            let spot =
                Rect::from_min_max(draw.min, pos2(draw.left() + PAD_LEFT + GLYPH + GLYPH_GAP / 2.0, draw.bottom()));
            let x = ui.interact(spot.intersect(frame.clip), id.with("close-x"), Sense::click());
            if x.hovered() {
                let center = pos2(draw.left() + PAD_LEFT + GLYPH / 2.0, draw.center().y);
                painter.circle_filled(center, GLYPH / 2.0 + 2.0, tokens.hover_strong);
            }
            closing = x.clicked();
        }
        if closing {
            actions.push(ChromeAction::AskClose(ws.id));
        }
        // A dragged pill leaves its place: the fill stands in for it.
        if !dragged {
            if response.is_pointer_button_down_on() && !is_active {
                painter.rect_filled(draw, Radius::CONTROL, tokens.hover_strong);
            }
            frame.paint_pill(&painter, draw, index, chip, hover, on, close);
        }
        if renaming {
            // The text stays where the name was, in its type and ink; only
            // the cursor shows the name is being edited.
            let (kind, ink) = frame.name_look(index, hover);
            // As tall as the pill and centred on the name: a shorter field
            // grows downwards and drops the text below the line.
            let name = frame.name_rect(draw, index);
            let field = Rect::from_center_size(name.center(), vec2(name.width(), HEIGHT));
            let look = Look::inline(kind.font(), ink, egui::Align::LEFT);
            inline_rename::show(&mut self.renaming, ui, field, look, actions);
        }

        if super::drag::any_active(ctx) {
            // A drag elsewhere owns the release.
        } else if response.double_clicked() {
            // The first click of the two switched already.
            self.renaming = Some(Rename::workspace(ws.id, &ws.name));
        } else if response.clicked() && !is_active {
            actions.push(ChromeAction::Switch(index));
        }
        if response.clicked() {
            ctx.data_mut(|d| d.insert_temp(clicked_at, now));
        }
        if response.secondary_clicked() {
            let group = frame.group_of.get(index).copied().flatten();
            let mut menu = Menu::new();
            workspace_menu::workspace_items(&mut menu, &model.workspaces, index, group, &frame.groups);
            workspace_menu::show(ctx, menu);
        }
        if zone != Zone::Pinned && (dragged || response.drag_stopped()) {
            *drag = Some(Drag { what: Dragged::Pill(index, zone), released: response.drag_stopped() });
        }
        if let Some(digit) = frame.digits[index] {
            let action = Action::SwitchWorkspace(digit);
            key_hints::register_action(ctx, slot.intersect(frame.clip), action, model.mac, key_hints::Place::Bottom);
        }
        self.pills.push(Placed { index, rect: slot });
        occupied.push(slot);
    }

    /// A group's head in `rect`: chevron, name, count and, when a member
    /// has one, the most urgent status. A click collapses or expands it; a
    /// right click opens the group's menu.
    #[allow(clippy::too_many_arguments)]
    fn head(
        &mut self,
        ui: &mut egui::Ui,
        frame: &Frame,
        rect: Rect,
        g: usize,
        look: HeadLook,
        occupied: &mut Vec<Rect>,
        actions: &mut Vec<ChromeAction>,
        drag: &mut Option<Drag>,
    ) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        let painter = &frame.painter;
        let group = &frame.groups[g];
        let id = egui::Id::unique(("boo.header.workspace_group", &group.id));
        let response = ui.interact(rect, id, Sense::click_and_drag());
        super::drag::grab_on_hover(&response);
        let dragged = ctx.dragged_id() == Some(id);
        let renaming = self.renaming.as_ref().is_some_and(|r| r.is(&Target::Group(group.id.clone())));
        if dragged {
            // The origin keeps a hollow slot while the ghost follows.
            let hollow = tokens.text_faint.gamma_multiply(0.5);
            painter.rect_stroke(rect, Radius::CONTROL, Stroke::new(1.0, hollow), StrokeKind::Inside);
        }
        if dragged || response.drag_stopped() {
            *drag = Some(Drag { what: Dragged::Group(g), released: response.drag_stopped() });
        }
        let hover = ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(ctx, Motion::HOVER));
        let open = ctx.animate_bool_with_time(id.with("open"), !look.collapsed, Motion::secs(ctx, CHEVRON_TURN));
        let popped = self.group_pop.as_ref().is_some_and(|pop| pop.group == group.id);
        if popped {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover_strong);
        } else if hover > 0.0 {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover.gamma_multiply(hover));
        }
        let mid = rect.center().y;
        let ink = if popped { tokens.text } else { tokens.text_muted.lerp_to_gamma(tokens.text, hover) };
        let chevron = pos2(rect.left() + HEAD_PAD_LEFT + CHEVRON / 2.0, mid);
        agent_status::paint_chevron(painter, chevron, CHEVRON, open, group_tint(group).unwrap_or(ink));
        let mut left = chevron.x + CHEVRON / 2.0 + GLYPH_GAP;
        let name = pos2(left, cap_top(look.name, Type::ControlStrong.size(), mid));
        let room = name_room(look.name.size().x, renaming);
        if renaming {
            // The name is edited where it stands, in its type and ink.
            let galley = Rect::from_min_size(name, vec2(room, look.name.size().y));
            let field = Rect::from_center_size(galley.center(), vec2(room, HEIGHT));
            let style = Look::inline(Type::ControlStrong.font(), ink, egui::Align::LEFT);
            inline_rename::show(&mut self.renaming, ui, field, style, actions);
        } else {
            painter.galley(name, look.name.clone(), ink);
        }
        left += room + GLYPH_GAP;
        let badge = Rect::from_min_size(
            pos2(left, mid - COUNT_HEIGHT / 2.0),
            vec2((look.count.size().x + 2.0 * KBD_PAD).max(COUNT_HEIGHT), COUNT_HEIGHT),
        );
        painter.rect_filled(badge, COUNT_HEIGHT / 2.0, tokens.hover_strong);
        let at =
            pos2(badge.center().x - look.count.size().x / 2.0, cap_top(look.count, Type::CaptionStrong.size(), mid));
        painter.galley(at, look.count.clone(), tokens.text_muted);
        if look.aggregate != Status::Idle {
            let center = pos2(badge.right() + GLYPH_GAP + GLYPH / 2.0, mid);
            agent_status::paint(ctx, painter, id.with("status"), center, look.aggregate, None, tokens);
        }

        if super::drag::any_active(ctx) {
            // A drag elsewhere owns the release.
        } else {
            let toggle = || ChromeAction::Workspace(WorkspaceOp::ToggleGroup(group.id.clone()));
            // A click folds or unfolds at once; Rename… in its menu renames.
            if inline_rename::requested(ctx, &Target::Group(group.id.clone())) {
                self.renaming = Some(Rename::group(&group.id, &group.name));
                self.group_pop = None;
            } else if response.clicked() {
                if !look.collapsed {
                    actions.push(toggle());
                    if self.opened.as_deref() == Some(group.id.as_str()) {
                        self.opened = None;
                    }
                } else if look.fits_open {
                    // Kept open from now on, over the other trays.
                    if group.is_collapsed {
                        actions.push(toggle());
                    }
                    self.opened = Some(group.id.clone());
                    self.group_pop = None;
                } else {
                    // No room to open it: drop its members down.
                    let open = self.group_pop.as_ref().is_some_and(|pop| pop.group == group.id);
                    self.group_pop =
                        (!open).then(|| GroupPop { group: group.id.clone(), opened: ctx.input(|i| i.time) });
                }
            }
        }
        group_menu(&response, group);
        self.heads.push((g, rect));
        occupied.push(rect);
    }

    /// "N more": the count of workspaces out of the strip, a badge in the
    /// most urgent of their statuses. A click opens the popover.
    #[allow(clippy::too_many_arguments)]
    fn more(
        &mut self,
        ui: &mut egui::Ui,
        frame: &Frame,
        rect: Rect,
        label: Arc<Galley>,
        hidden: &[usize],
        now: f64,
        occupied: &mut Vec<Rect>,
    ) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        let painter = &frame.painter;
        let id = egui::Id::unique("boo.header.workspace_more");
        let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let hover = ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(ctx, Motion::HOVER));
        let open = self.popover.is_some();
        if open {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover_strong);
        } else if hover > 0.0 {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover.gamma_multiply(hover));
        }
        let mid = rect.center().y;
        let ink = if open { tokens.text } else { tokens.text_muted.lerp_to_gamma(tokens.text, hover) };
        let left = rect.left() + MORE_PAD_LEFT;
        painter.galley(pos2(left, cap_top(&label, Type::Control.size(), mid)), label.clone(), ink);
        let chevron = pos2(left + label.size().x + Space::XXS + CHEVRON / 2.0, mid);
        paint_icon(painter, chevron, Icon::ChevronDown, IconSize::INLINE, ink);
        let urgent = Status::most_urgent(hidden.iter().map(|&i| frame.statuses[i]).filter(|s| s.badges()));
        if urgent.badges() {
            let center = agent_status::corner(rect, BADGE, BADGE_INSET);
            agent_status::paint_badge(painter, center, BADGE, urgent, tokens.window, tokens);
        }
        if response.clicked() {
            self.popover = if open { None } else { Some(Popover { opened: now, focus: true, ..Popover::default() }) };
        }
        if !open {
            let asking = hidden.iter().filter(|&&i| frame.statuses[i].attention()).count();
            let text = match asking {
                0 => "Show all workspaces".to_string(),
                1 => "1 hidden workspace needs you".to_string(),
                n => format!("{n} hidden workspaces need you"),
            };
            response.on_hover_text(Type::Body.rich(text));
        }
        occupied.push(rect);
    }

    /// The jump button: a search icon and, unless `key` is `None`, the
    /// quick switcher's shortcut. A click opens the quick switcher.
    fn jump(
        &self,
        ui: &mut egui::Ui,
        frame: &Frame,
        rect: Rect,
        key: Option<Arc<Galley>>,
        occupied: &mut Vec<Rect>,
        actions: &mut Vec<ChromeAction>,
    ) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        let painter = &frame.painter;
        let id = egui::Id::unique("boo.header.workspace_jump");
        let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let hover = ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(ctx, Motion::HOVER));
        if hover > 0.0 {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover.gamma_multiply(hover));
        }
        let mid = rect.center().y;
        let ink = tokens.text_muted.lerp_to_gamma(tokens.text, hover);
        let icon_x =
            if key.is_some() { rect.left() + JUMP_PAD_LEFT + IconSize::STANDARD / 2.0 } else { rect.center().x };
        paint_icon(painter, pos2(icon_x, mid), Icon::Search, IconSize::STANDARD, ink);
        if let Some(key) = key {
            paint_kbd(painter, icon_x + IconSize::STANDARD / 2.0 + GLYPH_GAP, mid, key, tokens);
        }
        if response.clicked() {
            actions.push(ChromeAction::Run(Action::QuickSwitcher));
        }
        key_hints::register_action(ctx, rect, Action::QuickSwitcher, frame.cx.model.mac, key_hints::Place::Bottom);
        response.on_hover_text(super::tab_bar::action_tooltip("Jump to Workspace", Action::QuickSwitcher));
        occupied.push(rect);
    }

    /// Finishes a drag: a ghost under the pointer and what the drop would
    /// do. The strip makes room where it lands among the top level or in a
    /// tray, and the dragged shape slides there; a wash marks a tray that
    /// it joins over the head, a ring a pill it stacks onto. On release,
    /// the move.
    fn drop(&mut self, frame: &Frame, drag: Drag, actions: &mut Vec<ChromeAction>) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        self.gap = Gap::at_rest(frame.rest);
        let Some(pointer) = ctx.pointer_interact_pos() else { return };
        if !drag.released {
            self.ghost(frame, drag.what);
            self.gap.fill = self.lift(frame, drag.what);
        }
        if !frame.clip.expand(Space::MD).contains(pointer) {
            // Far from the row: onto another window, or into one of its own.
            if let (true, Dragged::Pill(index, _)) = (drag.released, drag.what) {
                actions.extend(super::drag::drop_away(ctx, pointer, index, frame.clip));
            }
            return;
        }
        let entries: Vec<Entry> = frame
            .cx
            .model
            .workspaces
            .iter()
            .enumerate()
            .map(|(i, ws)| Entry { pinned: ws.pinned, group: frame.group_of[i], ..Entry::default() })
            .collect();
        let top_only = matches!(drag.what, Dragged::Group(_));
        let Some((hover, nearest)) = rules::aim(&self.laid, pointer.x, GAP, top_only) else { return };
        let runs: Vec<Range<usize>> = self.runs.iter().map(|(_, run)| run.clone()).collect();
        let (op, shown) = match drag.what {
            Dragged::Pill(from, _) => match rules::resolve(hover, from, &entries) {
                Some(Drop::JoinGroup(run)) => {
                    let Some((g, _)) = self.runs.get(run) else { return };
                    (WorkspaceOp::JoinGroup { from, group: frame.groups[*g].id.clone() }, Shown::Tray(run))
                }
                Some(Drop::Stack(onto)) => (WorkspaceOp::Stack { from, onto }, Shown::Ring(onto)),
                Some(Drop::Reorder(to)) => (WorkspaceOp::Reorder { from, to }, Shown::Line(nearest.pos)),
                None => return,
            },
            Dragged::Group(g) => {
                let Some((_, moving)) = self.runs.iter().find(|(rg, _)| *rg == g) else { return };
                let Some(to) = rules::group_drop_index(hover.insertion, moving.clone(), &runs, &entries) else {
                    return;
                };
                // The snapped index may differ from the nearest boundary.
                let line = rules::boundaries(&self.laid, GAP, true)
                    .into_iter()
                    .find(|b| b.at == to)
                    .map_or(nearest.pos, |b| b.pos);
                (WorkspaceOp::MoveGroup { group: frame.groups[g].id.clone(), to }, Shown::Line(line))
            }
        };
        if drag.released {
            actions.push(ChromeAction::Workspace(op));
            return;
        }
        let painter = &frame.painter;
        match shown {
            Shown::Tray(run) => {
                let tray = self.laid.iter().find_map(|item| match item {
                    Laid::Group { run: r, span, .. } if *r == run => Some(span.clone()),
                    _ => None,
                });
                if let Some(span) = tray {
                    let rect = Rect::from_x_y_ranges(
                        span.start..=span.end,
                        frame.mid - TRAY_HEIGHT / 2.0..=frame.mid + TRAY_HEIGHT / 2.0,
                    );
                    painter.rect_filled(rect, Radius::ISLAND, tokens.accent.gamma_multiply(WASH));
                    let ring = Stroke::new(1.0, tokens.focus_border);
                    painter.rect_stroke(rect, Radius::ISLAND, ring, StrokeKind::Inside);
                }
            }
            Shown::Ring(onto) => {
                if let Some(pill) = self.pills.iter().find(|p| p.index == onto) {
                    painter.rect_filled(pill.rect, Radius::CONTROL, tokens.accent.gamma_multiply(WASH));
                    let ring = Stroke::new(1.0, tokens.focus_border);
                    painter.rect_stroke(pill.rect, Radius::CONTROL, ring, StrokeKind::Inside);
                }
            }
            Shown::Line(x) => self.gap.open_at(&self.laid, x),
        }
    }

    /// The fill for what is dragged, resting where it was lifted from.
    fn lift(&self, frame: &Frame, what: Dragged) -> Option<Fill> {
        let ctx = &frame.ctx;
        let press = ctx.input(|i| i.pointer.press_start_time()).unwrap_or_default();
        let (what, rest, gap, id) = match what {
            Dragged::Pill(from, zone) => {
                let rest = self.pills.iter().find(|p| p.index == from)?.rect;
                let tray = matches!(zone, Zone::Tray(_));
                let gap = if tray { TRAY_GAP } else { GAP };
                (Filler::Pill(from, !tray), rest.x_range(), gap, egui::Id::unique(("pill", from)))
            }
            Dragged::Group(g) => {
                let span = self.laid.iter().find_map(|item| match item {
                    Laid::Group { group, span, .. } if *group == g => Some(span.clone()),
                    _ => None,
                })?;
                (Filler::Tray(g), egui::Rangef::new(span.start, span.end), GAP, egui::Id::unique(("tray", g)))
            }
        };
        let width = rest.span();
        Some(Fill {
            what,
            left: rest.min,
            width,
            lifted: Some((rest.min, width + gap)),
            key: id.with(press.to_bits()).value(),
        })
    }

    /// The room a workspace dragged in another window opens over this
    /// strip, among the top level after the pinned; offered to the drag, so
    /// a release here lands it there.
    fn incoming(&self, frame: &Frame) -> Gap {
        let ctx = &frame.ctx;
        let mut gap = Gap::at_rest(frame.rest);
        let incoming = super::drag::incoming(ctx).filter(|incoming| frame.clip.expand(Space::MD).contains(incoming.at));
        let lead = frame.cx.model.workspaces.iter().take_while(|ws| ws.pinned).count();
        let boundary = incoming.as_ref().and_then(|incoming| {
            rules::boundaries(&self.laid, GAP, true)
                .into_iter()
                .filter(|b| b.at >= lead)
                .min_by(|a, b| (a.pos - incoming.at.x).abs().total_cmp(&(b.pos - incoming.at.x).abs()))
        });
        super::drag::offer(ctx, boundary.map(|b| b.at));
        let (Some(incoming), Some(boundary)) = (incoming, boundary) else { return gap };
        let name = line(&frame.painter, ctx, &incoming.name, Type::Control, Color32::PLACEHOLDER, NAME_MAX);
        gap.fill = Some(Fill {
            width: pill_width(name.size().x, 0.0),
            what: Filler::Incoming(name),
            left: boundary.pos,
            lifted: None,
            key: egui::Id::unique("boo.workspace_row.incoming").value(),
        });
        gap.open_at(&self.laid, boundary.pos);
        ctx.request_repaint();
        gap
    }

    /// The ghost of what is dragged, under the pointer.
    fn ghost(&self, frame: &Frame, what: Dragged) {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        match what {
            Dragged::Pill(from, zone) => {
                let Some(origin) = self.pills.iter().find(|p| p.index == from) else { return };
                let ghost = follow(ctx, origin.rect);
                let chip = !matches!(zone, Zone::Tray(_));
                // Far from the row, a release opens a window: the ghost shows one.
                if let Some(pointer) = ctx.pointer_interact_pos() {
                    let name = &frame.cx.model.workspaces[from].name;
                    let t = super::drag::follow_away(ctx, pointer, frame.clip, name);
                    if t > 0.0 {
                        let away = (pointer, t);
                        return super::drag::paint_window_ghost(
                            ctx,
                            "workspace_pill",
                            away,
                            ghost,
                            Radius::CONTROL,
                            name,
                            tokens,
                        );
                    }
                }
                super::drag::paint_ghost(ctx, "workspace_pill", ghost, Radius::CONTROL, |painter| {
                    painter.rect_filled(ghost, Radius::CONTROL, tokens.floating);
                    frame.paint_pill(painter, ghost, from, chip, 0.0, 0.0, 0.0);
                });
            }
            Dragged::Group(g) => {
                let Some(&(_, head)) = self.heads.iter().find(|(h, _)| *h == g) else { return };
                let ghost = follow(ctx, head);
                let group = &frame.groups[g];
                let name = line(&frame.painter, ctx, &group.name, Type::ControlStrong, tokens.text, NAME_MAX);
                super::drag::paint_ghost(ctx, "workspace_group", ghost, Radius::CONTROL, |painter| {
                    painter.rect_filled(ghost, Radius::CONTROL, tokens.floating);
                    let mid = ghost.center().y;
                    let chevron = pos2(ghost.left() + HEAD_PAD_LEFT + CHEVRON / 2.0, mid);
                    let ink = group_tint(group).unwrap_or(tokens.text_muted);
                    agent_status::paint_chevron(painter, chevron, CHEVRON, 1.0, ink);
                    let left = chevron.x + CHEVRON / 2.0 + GLYPH_GAP;
                    painter.galley(pos2(left, cap_top(&name, Type::ControlStrong.size(), mid)), name, tokens.text);
                });
            }
        }
    }

    /// The members of a tray with no room to open, dropped down from its
    /// head while open. A click on one switches to it; Esc, a click outside
    /// or a second click on the head closes.
    fn group_popover(&mut self, frame: &Frame, members: &[Vec<usize>], now: f64, actions: &mut Vec<ChromeAction>) {
        let Some(pop) = self.group_pop.take() else { return };
        let Some(g) = frame.groups.iter().position(|group| group.id == pop.group) else { return };
        let Some(&(_, head)) = self.heads.iter().find(|(h, _)| *h == g) else { return };
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            return;
        }
        let section = Section { title: frame.groups[g].name.clone(), rows: members[g].clone() };
        let t = if Motion::reduced(ctx) { 1.0 } else { ease_out((now - pop.opened) as f32 / POP_IN) };
        if t < 1.0 {
            ctx.request_repaint();
        }
        let top = head.bottom() + Space::SM - POP_DROP * (1.0 - t);
        let mut chosen = None;
        let area = egui::Area::new(egui::Id::unique("boo.header.workspace_group_pop"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(head.left() - Space::SM, top))
            .constrain(true)
            .show(ctx, |ui| {
                ui.multiply_opacity(t);
                egui::Frame::new()
                    .fill(tokens.floating)
                    .stroke(Stroke::new(1.0, tokens.border))
                    .corner_radius(Radius::corners(Radius::ISLAND))
                    .shadow(ctx.global_style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        let width = GROUP_POP_WIDTH - 2.0;
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        section_title(ui, &section, width, tokens);
                        egui::ScrollArea::vertical().max_height(POP_LIST_MAX).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            for &index in &section.rows {
                                let selected = frame.active == Some(index);
                                if Self::overflow_row(ui, frame, width, index, selected) {
                                    chosen = Some(index);
                                }
                            }
                            ui.add_space(Space::SM);
                        });
                    });
            });
        if let Some(index) = chosen {
            if frame.active != Some(index) {
                actions.push(ChromeAction::Switch(index));
            }
            return;
        }
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !head.contains(p))
        });
        if !outside {
            self.group_pop = Some(pop);
        }
    }

    /// The overflow popover under `button`, while open: a filter field, the
    /// sections, and a footer. ↑↓ choose, ↵ opens, Esc or a click outside
    /// closes.
    #[allow(clippy::too_many_arguments)]
    fn overflow(
        &mut self,
        frame: &Frame,
        button: Rect,
        hidden: &[usize],
        in_strip: &[usize],
        groups: &[(&str, Vec<usize>)],
        now: f64,
        actions: &mut Vec<ChromeAction>,
    ) {
        let Some(mut pop) = self.popover.take() else { return };
        let ctx = &frame.ctx;
        let cx = frame.cx;
        let tokens = cx.tokens;
        let workspaces = &cx.model.workspaces;
        let sections = overflow_sections(workspaces, &frame.statuses, hidden, in_strip, groups, &pop.query);
        let rows: Vec<usize> = sections.iter().flat_map(|s| s.rows.iter().copied()).collect();

        let (up, down, enter, escape) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if escape {
            return;
        }
        if down {
            pop.selected += 1;
        }
        if up {
            pop.selected = pop.selected.saturating_sub(1);
        }
        pop.selected = pop.selected.min(rows.len().saturating_sub(1));
        let mut chosen = if enter { rows.get(pop.selected).copied() } else { None };
        let mut all = false;

        let t = if Motion::reduced(ctx) { 1.0 } else { ease_out((now - pop.opened) as f32 / POP_IN) };
        if t < 1.0 {
            ctx.request_repaint();
        }
        let top = button.bottom() + Space::SM - POP_DROP * (1.0 - t);
        let left = (button.right() - POP_WIDTH).max(Space::SM);
        let area = egui::Area::new(egui::Id::unique("boo.header.workspace_overflow"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(left, top))
            .constrain(true)
            .show(ctx, |ui| {
                ui.multiply_opacity(t);
                egui::Frame::new()
                    .fill(tokens.floating)
                    .stroke(Stroke::new(1.0, tokens.border))
                    .corner_radius(Radius::corners(Radius::ISLAND))
                    .shadow(ctx.global_style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        let width = POP_WIDTH - 2.0;
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        filter_field(ui, &mut pop, width, tokens);

                        egui::ScrollArea::vertical().max_height(POP_LIST_MAX).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            if rows.is_empty() {
                                let (rect, _) = ui.allocate_exact_size(vec2(width, 2.0 * HEIGHT), Sense::hover());
                                ui.painter().text(
                                    rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "No workspace matches.",
                                    Type::Control.font(),
                                    tokens.text_faint,
                                );
                                return;
                            }
                            let mut n = 0;
                            for section in &sections {
                                section_title(ui, section, width, tokens);
                                for &index in &section.rows {
                                    let selected = n == pop.selected;
                                    if Self::overflow_row(ui, frame, width, index, selected) {
                                        chosen = Some(index);
                                    }
                                    n += 1;
                                }
                            }
                            ui.add_space(Space::SM);
                        });

                        all = footer(ui, width, cx.model.mac, tokens);
                    });
            });

        if all {
            actions.push(ChromeAction::Run(Action::QuickSwitcher));
            return;
        }
        if let Some(index) = chosen {
            if frame.active != Some(index) {
                actions.push(ChromeAction::Switch(index));
            }
            return;
        }
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !button.contains(p))
        });
        if !outside {
            self.popover = Some(pop);
        }
    }

    /// One row of the popover: glyph, name, branch, and the status word
    /// when it asks for the user, else the shortcut. Returns whether it was
    /// clicked.
    fn overflow_row(ui: &mut egui::Ui, frame: &Frame, width: f32, index: usize, selected: bool) -> bool {
        let ctx = &frame.ctx;
        let tokens = frame.cx.tokens;
        let ws = &frame.cx.model.workspaces[index];
        let (outer, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
        let rect = outer.shrink2(vec2(Space::SM, 0.0));
        let id = egui::Id::unique(("boo.header.workspace_overflow.row", ws.id));
        let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, Radius::CONTROL, tokens.accent.gamma_multiply(WASH));
        } else if response.hovered() {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover);
        }
        let mid = rect.center().y;
        frame.glyph(painter, index, pos2(rect.left() + Space::SM + GLYPH / 2.0, mid));
        let left = rect.left() + Space::SM + GLYPH + GLYPH_GAP;
        let status = frame.statuses[index];
        let key = frame.digits[index]
            .and_then(|digit| key_hints::action_label(Action::SwitchWorkspace(digit), frame.cx.model.mac));
        let trailing = if status.attention() {
            let word = painter.layout_no_wrap(status.word().into(), Type::Caption.font(), status.color(tokens));
            let w = word.size().x;
            let at = pos2(rect.right() - Space::MD - w, cap_top(&word, Type::Caption.size(), mid));
            painter.galley(at, word, status.color(tokens));
            w
        } else if let Some(key) = key {
            let label = painter.layout_no_wrap(key, Type::Caption.font(), tokens.text_muted);
            let w = kbd_width(&label);
            paint_kbd(painter, rect.right() - Space::MD - w, mid, label, tokens);
            w
        } else {
            0.0
        };
        let room = rect.right() - Space::MD - trailing - Space::MD - left;
        let kind = if frame.active == Some(index) { Type::ControlStrong } else { Type::Control };
        let name = line(painter, ctx, &ws.name, kind, tokens.text, room.min(NAME_MAX));
        let name_w = name.size().x;
        painter.galley(pos2(left, cap_top(&name, kind.size(), mid)), name, tokens.text);
        if let Some(branch) = &ws.branch {
            let room = room - name_w - Space::SM;
            if room > 24.0 {
                let galley = line(painter, ctx, branch, Type::MonoCaption, tokens.text_faint, room);
                let at = pos2(left + name_w + Space::SM, cap_top(&galley, Type::MonoCaption.size(), mid));
                painter.galley(at, galley, tokens.text_faint);
            }
        }
        response.clicked()
    }
}

/// The popover's filter field: a search icon and a frameless text edit on a
/// subtle well. Takes focus the frame the popover opens.
fn filter_field(ui: &mut egui::Ui, pop: &mut Popover, width: f32, tokens: &Tokens) {
    let (outer, _) = ui.allocate_exact_size(vec2(width, HEIGHT + 2.0 * Space::SM), Sense::hover());
    let field = outer.shrink(Space::SM);
    let painter = ui.painter();
    painter.rect_filled(field, Radius::CONTROL, tokens.theme.subtle_fill);
    painter.rect_stroke(field, Radius::CONTROL, Stroke::new(1.0, tokens.border), StrokeKind::Inside);
    let icon = pos2(field.left() + Space::MD + IconSize::INLINE / 2.0, field.center().y);
    paint_icon(painter, icon, Icon::Search, IconSize::INLINE, tokens.text_muted);
    let text = Rect::from_min_max(
        pos2(icon.x + IconSize::INLINE / 2.0 + GLYPH_GAP, field.top()),
        pos2(field.right() - Space::MD, field.bottom()),
    );
    let before = pop.query.len();
    let edit = egui::TextEdit::singleline(&mut pop.query)
        .frame(egui::Frame::NONE)
        .hint_text(Type::Body.rich("Filter workspaces").color(tokens.text_faint))
        .font(Type::Control.font())
        .text_color(tokens.text)
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(text.width());
    let response = ui.put(text, edit);
    if std::mem::take(&mut pop.focus) {
        response.request_focus();
    }
    if response.changed() || pop.query.len() != before {
        pop.selected = 0;
    }
}

/// A section's title and count.
fn section_title(ui: &mut egui::Ui, section: &Section, width: f32, tokens: &Tokens) {
    let (head, _) = ui.allocate_exact_size(vec2(width, POP_SECTION), Sense::hover());
    let painter = ui.painter();
    let title = painter.layout_no_wrap(section.title.clone(), Type::CaptionStrong.font(), tokens.text_muted);
    let y = head.bottom() - Space::XS - Type::CaptionStrong.size() / 2.0;
    let left = head.left() + Space::SM + Space::MD;
    let title_w = title.size().x;
    painter.galley(pos2(left, cap_top(&title, Type::CaptionStrong.size(), y)), title, tokens.text_muted);
    let count = painter.layout_no_wrap(section.rows.len().to_string(), Type::Caption.font(), tokens.text_faint);
    let at = pos2(left + title_w + Space::SM, cap_top(&count, Type::Caption.size(), y));
    painter.galley(at, count, tokens.text_faint);
}

/// The popover's footer: "↵ Open" on the left, "⌘P All" on the right.
/// Returns whether "All" was clicked.
fn footer(ui: &mut egui::Ui, width: f32, mac: bool, tokens: &Tokens) -> bool {
    let (foot, _) = ui.allocate_exact_size(vec2(width, POP_FOOTER), Sense::hover());
    let painter = ui.painter();
    painter.hline(foot.x_range(), foot.top(), Stroke::new(1.0, tokens.border));
    let mid = foot.center().y;
    let open = painter.layout_no_wrap("↵ Open".into(), Type::Caption.font(), tokens.text_muted);
    let at = pos2(foot.left() + Space::LG, cap_top(&open, Type::Caption.size(), mid));
    painter.galley(at, open, tokens.text_muted);
    let key = key_hints::action_label(Action::QuickSwitcher, mac).unwrap_or_default();
    let label = format!("{key} All").trim().to_string();
    let galley = painter.layout_no_wrap(label, Type::Caption.font(), tokens.text_muted);
    let size = galley.size() + vec2(2.0 * Space::SM, 2.0 * Space::XS);
    let rect = Rect::from_min_size(pos2(foot.right() - Space::SM - size.x, mid - size.y / 2.0), size);
    let id = egui::Id::unique("boo.header.workspace_overflow.all");
    let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let ink = if response.hovered() { tokens.text } else { tokens.text_muted };
    if response.hovered() {
        ui.painter().rect_filled(rect, Radius::SM, tokens.hover);
    }
    let at = pos2(rect.left() + Space::SM, cap_top(&galley, Type::Caption.size(), mid));
    ui.painter().galley(at, galley, ink);
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> Id {
        format!("00000000-0000-0000-0000-{n:012}").parse().expect("id")
    }

    #[test]
    fn a_new_active_workspace_deals_in_first_and_pushes_out_the_oldest() {
        let eligible: Vec<Id> = (1..=6).map(id).collect();
        let mut recent = vec![id(1), id(2), id(3), id(4)];
        let (dealt, leaving) = update_recents(&mut recent, &eligible, &[], Some(id(5)), RECENTS);
        assert!(dealt);
        assert_eq!(leaving, Some(id(4)));
        assert_eq!(recent, vec![id(5), id(1), id(2), id(3)]);
    }

    #[test]
    fn switching_among_recents_keeps_their_order() {
        let eligible: Vec<Id> = (1..=6).map(id).collect();
        let mut recent = vec![id(1), id(2), id(3), id(4)];
        let (dealt, leaving) = update_recents(&mut recent, &eligible, &[], Some(id(3)), RECENTS);
        assert!(!dealt);
        assert_eq!(leaving, None);
        assert_eq!(recent, vec![id(1), id(2), id(3), id(4)]);
    }

    #[test]
    fn recents_fill_from_the_mru_then_model_order_and_drop_the_ineligible() {
        let eligible = vec![id(1), id(2), id(3), id(5), id(6)];
        let mut recent = vec![id(4), id(2)];
        let (dealt, _) = update_recents(&mut recent, &eligible, &[id(6), id(4)], None, RECENTS);
        assert!(!dealt);
        assert_eq!(recent, vec![id(2), id(6), id(1), id(3)]);
    }

    #[test]
    fn loose_pills_fill_the_room_and_leave_space_for_more() {
        // Each pill takes 100 + GAP; "more" 50.
        let pills = [100.0; 6];
        assert_eq!(loose_fit(&pills, 10_000.0, 50.0), 6);
        let step = 100.0 + GAP;
        // Room for three pills and "more".
        assert_eq!(loose_fit(&pills, 3.0 * step + 50.0, 50.0), 3);
        assert_eq!(loose_fit(&pills, 3.0 * step + 49.0, 50.0), 2);
        // The last one needs no "more" after it.
        assert_eq!(loose_fit(&pills, 6.0 * step, 50.0), 6);
        assert_eq!(loose_fit(&pills, 0.0, 50.0), 0);
    }

    #[test]
    fn a_wider_cap_keeps_more_recents_and_a_narrower_one_drops_the_oldest() {
        let eligible: Vec<Id> = (1..=6).map(id).collect();
        let mut recent = vec![id(1), id(2), id(3), id(4)];
        update_recents(&mut recent, &eligible, &[], None, 6);
        assert_eq!(recent, vec![id(1), id(2), id(3), id(4), id(5), id(6)]);
        update_recents(&mut recent, &eligible, &[], None, 4);
        assert_eq!(recent, vec![id(1), id(2), id(3), id(4)]);
    }

    fn widths(recents: usize, trays: usize) -> Widths {
        Widths {
            fixed: 0.0,
            recents: vec![100.0; recents],
            active_recent: Some(0),
            trays: vec![TrayWidth { open: 200.0, shut: 80.0, active: false, collapsed: false, keep: false }; trays],
            hidden: 0,
            more: 60.0,
            jump: 50.0,
            jump_compact: 28.0,
        }
    }

    #[test]
    fn everything_shows_when_it_fits() {
        let fit = fit(&widths(3, 1), 1000.0);
        assert_eq!(fit.recents, vec![true; 3]);
        assert_eq!(fit.collapsed, vec![false]);
        assert!(!fit.compact);
    }

    #[test]
    fn recents_give_way_from_the_oldest_but_never_the_active_one() {
        let mut w = widths(4, 0);
        w.active_recent = Some(3);
        // 4 × 104 + 50 = 466; "N more" (64) joins once one goes.
        let some = fit(&w, 400.0);
        assert_eq!(some.recents, vec![true, false, false, true]);
        let most = fit(&w, 10.0);
        assert_eq!(most.recents, vec![false, false, false, true]);
        assert!(most.compact);
    }

    #[test]
    fn the_tray_opened_last_collapses_after_the_others() {
        let mut w = widths(1, 2);
        w.trays[1].keep = true;
        // Room for one open tray: the kept one stays, though it is last.
        assert_eq!(fit(&w, 450.0).collapsed, vec![true, false]);
        assert_eq!(fit(&w, 340.0).collapsed, vec![true, true]);
    }

    #[test]
    fn then_trays_collapse_then_drop_then_the_jump_turns_compact() {
        let w = widths(1, 2);
        // recent 104 + trays 2 × 204 + jump 50 = 562.
        assert_eq!(fit(&w, 450.0).collapsed, vec![false, true]);
        let both = fit(&w, 340.0);
        assert_eq!(both.collapsed, vec![true, true]);
        assert_eq!(both.dropped, vec![false, false]);
        // collapsed: 104 + 2 × 84 + 50 = 322; dropping one adds "N more":
        // 104 + 84 + 64 + 50 = 302.
        let one = fit(&w, 310.0);
        assert_eq!(one.dropped, vec![false, true]);
        let all = fit(&w, 100.0);
        assert_eq!(all.dropped, vec![true, true]);
        assert!(all.compact);
    }

    #[test]
    fn a_tray_with_the_active_workspace_never_drops() {
        let mut w = widths(0, 2);
        w.active_recent = None;
        w.trays[1].active = true;
        let fit = fit(&w, 10.0);
        assert_eq!(fit.dropped, vec![true, false]);
    }

    #[test]
    fn fuzzy_matches_a_subsequence_ignoring_case() {
        assert!(fuzzy("frp", "feat/rust-port"));
        assert!(fuzzy("BOO", "boo"));
        assert!(fuzzy("", "anything"));
        assert!(!fuzzy("xyz", "boo"));
        assert!(!fuzzy("oob", "boo"));
    }

    fn ws(name: &str, branch: Option<&str>) -> WorkspaceInfo {
        WorkspaceInfo {
            id: Id::new(),
            name: name.into(),
            color: None,
            pinned: false,
            branch: branch.map(Into::into),
            panes: 1,
            tabs: Vec::new(),
            folder: String::new(),
        }
    }

    #[test]
    fn overflow_sections_put_the_hidden_that_ask_first() {
        let all = vec![ws("a", None), ws("b", None), ws("c", None), ws("d", None), ws("e", Some("main"))];
        let statuses = vec![Status::Idle, Status::Error, Status::NeedsInput, Status::Idle, Status::Done];
        let groups = vec![("innoq", vec![4])];
        let sections = overflow_sections(&all, &statuses, &[0, 1, 2], &[3], &groups, "");
        let titles: Vec<&str> = sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Needs attention", "Not in strip", "In strip", "innoq"]);
        assert_eq!(sections[0].rows, vec![2, 1]);
        assert_eq!(sections[1].rows, vec![0]);
    }

    #[test]
    fn the_filter_matches_name_branch_or_group_and_drops_empty_sections() {
        let all = vec![ws("korro", None), ws("handbook", Some("fix/login")), ws("site", None)];
        let statuses = vec![Status::Idle; 3];
        let groups = vec![("innoq", vec![2])];
        let by_branch = overflow_sections(&all, &statuses, &[0, 1], &[], &groups, "login");
        assert_eq!(by_branch, vec![Section { title: "Not in strip".into(), rows: vec![1] }]);
        let by_group = overflow_sections(&all, &statuses, &[0, 1], &[], &groups, "inq");
        assert_eq!(by_group, vec![Section { title: "innoq".into(), rows: vec![2] }]);
        assert!(overflow_sections(&all, &statuses, &[0, 1], &[], &groups, "zzz").is_empty());
    }

    #[test]
    fn digits_follow_the_published_strip_order() {
        let ctx = egui::Context::default();
        let all = vec![ws("a", None), ws("b", None), ws("c", None)];
        assert_eq!(strip_target(&ctx, &all, 9), Some(2));
        publish_order(&ctx, vec![all[2].id, all[0].id]);
        assert_eq!(strip_target(&ctx, &all, 1), Some(2));
        assert_eq!(strip_target(&ctx, &all, 2), Some(0));
        assert_eq!(strip_target(&ctx, &all, 3), None);
        assert_eq!(strip_digit(&ctx, &all, 2), Some(1));
        assert_eq!(strip_digit(&ctx, &all, 1), None);
        clear_order(&ctx);
        assert_eq!(strip_target(&ctx, &all, 1), Some(0));
    }
}
