//! The title bar's workspace strip: pinned pills, then the top level in
//! model order, where the most recent loose workspaces and a tray per group
//! interleave as they do in the list, then "N more" for the rest. A quiet
//! search field (icon and ⌘P) and "+" sit at the right end.
//!
//! A pill drags anywhere: a line marks where it lands, a wash on a tray
//! that it joins (dropped on the head or between two members), a ring on a
//! pill it stacks onto. A group head drags the whole group. A double click
//! on a pill, or Rename… in a head's menu, renames it in place
//! ([`super::inline_rename`]). A tray shows its head and the active member
//! (or, with `workspaceGroupShowsLastOpened`, the one opened last); a click
//! on the head drops all its members down in a popover.
//!
//! Every pill leads with its agent status glyph ([`agent_status`]); the
//! active one carries its branch. Switching to a workspace that is not in
//! the strip deals it in as the newest recent: the oldest recent collapses
//! out, then the recents slide in from the left one after another.
//!
//! A tab dragged from a pane drops onto a pill to move there; resting on the
//! pill shows its workspace, and resting on a head or "N more" opens its
//! popover, whose rows work the same way ([`spring`]).
//!
//! When the strip is too narrow, [`fit`] gives way in a fixed order: recents
//! from the oldest (never the active one), then groups without the active
//! workspace move into "N more", then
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
use super::text::{baseline_top, cap_top, drawable};
use super::workspace_drop::{self as rules, Drop, Laid};
use super::workspace_list::Entry;
use super::workspace_menu::{self, group_menu, group_tint, rgb, Menu};
use super::workspace_ops::WorkspaceOp;
use super::workspace_strip::metrics::{FILL_INK, SLIDE_SECS};
use super::workspace_strip::Slide;
use super::{ChromeAction, Cx, Tokens};
use crate::keys::Action;
use crate::workspaces::WorkspaceInfo;

#[cfg(all(test, feature = "tab-drag"))]
mod drag_tests;
mod dragging;
mod fit;
mod overflow;
mod paint;
mod parts;
mod show;
mod spring;
#[cfg(test)]
mod tests;

pub use fit::{clear_order, strip_digit, strip_target};
use fit::{fit, list_drop, loose_fit, overflow_sections, publish_order, update_recents, Section, TrayWidth, Widths};
use paint::{
    follow, kbd_width, line, name_room, paint_fill, paint_kbd, pill_width, tray_divider, tray_fill, tray_rest,
    tray_wash,
};
use parts::head_chevron;
pub use parts::{search_field, search_field_width, search_hint, search_key};
use spring::{Spring, Sprung};

/// Height of a pill, a group head, "N more", the jump button and "+".
pub const HEIGHT: f32 = Size::CONTROL;
/// Between two parts of the strip.
const GAP: f32 = Space::XS;
/// A pill's padding before its glyph and after its name.
const PAD_LEFT: f32 = Space::SM;
const PAD_RIGHT: f32 = Space::MD;
/// The status glyph's box and the gap after it.
const GLYPH: f32 = agent_status::BOX;
const GLYPH_GAP: f32 = Space::ICON_GAP;
/// A name longer than this is cut short.
const NAME_MAX: f32 = 160.0;
/// While a name is edited: room for the cursor after the text, and the
/// least room, so an emptied name still gives a place to type.
const CURSOR: f32 = 2.0;
const RENAME_MIN: f32 = 24.0;
/// The active pill's branch after its name: a branch icon, then the name.
const BRANCH_MAX: f32 = 140.0;
const BRANCH_GAP: f32 = Space::MD;
const BRANCH_ICON: f32 = 12.0;
const BRANCH_ICON_GAP: f32 = 3.0;
/// How far the branch leans from the name's ink to the accent: set apart
/// from the name in hue, not sunk into the fill in brightness.
const BRANCH_TINT: f32 = 0.45;
/// The active pill's hairline: the accent at this opacity, so the pill
/// keeps an edge on a bar close to its fill.
const SELECTED_EDGE: f32 = 0.22;
/// How many loose workspaces the strip keeps as recents at the least; more
/// when the room holds them (see `Row::fits`).
pub const RECENTS: usize = 4;
/// The pinned separator.
const SEPARATOR: f32 = 1.0;
const SEPARATOR_HEIGHT: f32 = 16.0;
/// A group's tray: one faint capsule holding its head and shown member,
/// a short divider in the group colour between them. Its height and radius are the
/// drop target's and the drag hole's, a little taller than a pill.
const TRAY_HEIGHT: f32 = HEIGHT + 2.0 * Space::XS;
const TRAY_RADIUS: f32 = Radius::CONTROL + Space::XS;
/// The ink of the divider between a head and its shown member.
const TRAY_DIVIDER_INK: f32 = 0.45;
/// The divider's height, as a share of a pill's.
const TRAY_DIVIDER_HEIGHT: f32 = 0.5;
/// The ink of the wash behind the tray holding the active workspace.
const TRAY_WASH_INK: f32 = 0.14;
/// The ink of the capsule behind every other tray: enough to bind head and
/// member into one unit, quieter than the active one's wash.
const TRAY_REST_INK: f32 = 0.06;
/// The room for that divider: the head's and the pill's own padding
/// already space it.
const TRAY_GAP: f32 = Space::XXS;
/// A group head's padding and its chevron.
const HEAD_PAD_LEFT: f32 = Space::XS;
const HEAD_PAD_RIGHT: f32 = Space::SM;
const CHEVRON: f32 = 12.0;
/// "N more": padding, and its attention dot's size.
const MORE_PAD_LEFT: f32 = Space::MD;
const MORE_PAD_RIGHT: f32 = 6.0;
const BADGE: f32 = 10.0;
/// The jump button's padding.
const JUMP_PAD_LEFT: f32 = Space::SM;
const JUMP_PAD_RIGHT: f32 = Space::SM;
/// A shortcut chip: a badge, as tall as the rest.
const KBD_HEIGHT: f32 = key_hints::BADGE_HEIGHT;
const KBD_PAD: f32 = Space::XS;
/// The overflow popover.
const POP_WIDTH: f32 = 320.0;
/// A group's dropdown: narrower, it lists only the group's members.
const GROUP_POP_WIDTH: f32 = 260.0;
const POP_FOOTER: f32 = 32.0;
const POP_SECTION: f32 = Size::CONTROL_SM;
const POP_DROP: f32 = Space::XS;
const POP_IN: f32 = Motion::POP;
/// The switch motion: a recent deals in from `DEAL_FROM` over `DEAL`,
/// `DEAL_DELAY + DEAL_STEP * i` after the switch; the dropped one collapses
/// over `LEAVE`, drifting `LEAVE_TO` to the right.
const DEAL: f32 = Motion::POP;
const DEAL_DELAY: f32 = 0.09;
const DEAL_STEP: f32 = 0.03;
const DEAL_FROM: f32 = -8.0;
const LEAVE: f32 = Motion::SLIDE;
const LEAVE_TO: f32 = 12.0;
/// The selected row's and a drop target's accent wash.
const WASH: f32 = 0.15;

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
    /// A group member dragged within its list, which keeps it open.
    drag: Option<PopDrag>,
    /// Set when a dragged tab opened it.
    sprung: Option<Sprung>,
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
    group_pop: Option<GroupPop>,
    /// A workspace dragged out of a popover, which closed when it lifted.
    pop_drag: Option<PopDrag>,
    /// The head or "N more" a dragged tab rests on.
    spring: Option<super::drag::Dwell<Spring>>,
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
}

/// A group's members dropped down from its head, for a tray the strip has
/// no room to open.
#[derive(Clone, Debug)]
struct GroupPop {
    group: String,
    opened: f64,
    /// A member dragged within the list, which keeps it open.
    drag: Option<PopDrag>,
    /// Set when a dragged tab opened it.
    sprung: Option<Sprung>,
}

/// A workspace dragged out of a popover row: its zone in the strip and
/// the row it left, where its ghost starts.
#[derive(Clone, Copy, Debug)]
struct PopDrag {
    index: usize,
    zone: Zone,
    from: Rect,
}
