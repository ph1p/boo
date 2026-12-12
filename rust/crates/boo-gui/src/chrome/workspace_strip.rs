//! Where every pill, group tray and group header of the workspace bar goes:
//! one pure pass that drawing, hit-testing
//! and drop targets all read. Positions run from 0 along the bar; the caller
//! measures the text and shifts the result into place.

use std::ops::Range;

use boo_plugin::style::Motion;
use eframe::egui;

use super::workspace_drop::{self as rules, Hover, Member, Segment};
pub use super::workspace_drop::{valid_drop_index, Drop};

/// The toolbar metrics for the strip.
pub mod metrics {
    use boo_plugin::style::{IconSize, Radius, Size, Space};

    pub const PILL_HEIGHT: f32 = Size::CONTROL;
    /// Between two pills, or a pill and a tray.
    pub const GAP: f32 = Space::GAP;
    /// Inside a tray, around its header and members.
    pub const GROUP_PAD: f32 = Space::XXS;
    pub const TRAY_HEIGHT: f32 = PILL_HEIGHT + 2.0 * GROUP_PAD;
    /// Text start of the shown pill.
    pub const LEAD_IN: f32 = Space::LG;
    pub const CLOSE_SIZE: f32 = Size::CLOSE;
    pub const CLOSE_INSET: f32 = Space::SM;
    /// Room a pill keeps for its close button.
    pub const CLOSE_SLOT: f32 = CLOSE_SIZE + 2.0 * CLOSE_INSET;
    pub const MIN_PILL: f32 = 56.0;
    /// A pinned pill: text plus a pin, no close button.
    pub const PINNED_EXTRA: f32 = 24.0 + 13.0;
    pub const CHIP_PAD_X: f32 = Space::LG;
    /// The room of the group chevron; its icon is drawn at [`CHEVRON_ICON`].
    pub const CHEVRON: f32 = Space::MD;
    pub const CHEVRON_ICON: f32 = IconSize::INLINE;
    pub const CHIP_GAP: f32 = Space::ICON_GAP;
    pub const CHIP_MAX: f32 = 180.0;
    pub const BADGE_HEIGHT: f32 = Space::XL;
    /// Text plus this is a count badge's width.
    pub const BADGE_PAD: f32 = Space::LG;
    /// From a collapsed header's badge to the tray's right edge.
    pub const BADGE_INSET: f32 = (TRAY_HEIGHT - BADGE_HEIGHT) / 2.0 - GROUP_PAD;
    pub const CORNER_RADIUS: f32 = Radius::CONTROL;
    /// The corners of a group tray, which sits [`GROUP_PAD`] around its pills.
    pub const TRAY_RADIUS: f32 = CORNER_RADIUS + GROUP_PAD;
    pub const PLUS_SIZE: f32 = Size::CONTROL;
    /// Widest a pill gets; a longer name ends in an ellipsis.
    pub const PILL_MAX: f32 = 220.0;
    /// Between the "»" overflow button and `+`.
    pub const BUTTON_GAP: f32 = Space::XS;
    /// How far a scrolled edge of the strip fades out.
    pub const FADE: f32 = Space::XXL;
    /// Motion: scrolls, reveals and sliding pills ease out over this long.
    pub const SLIDE_SECS: f32 = boo_plugin::style::Motion::SLIDE;
    /// The ink of the shape a drag leaves where it would land.
    pub const FILL_INK: f32 = 0.45;
    /// How far below or above the bar a dragged pill may go and still drop.
    pub const DROP_SLOP: f32 = 40.0;
    /// A drag this close to a scrolled edge scrolls the strip ...
    pub const EDGE_ZONE: f32 = 32.0;
    /// ... at up to this many points a second, at the very edge.
    pub const EDGE_SPEED: f32 = 600.0;
}

use metrics::*;

/// A pill's width for a name `text` wide.
pub fn pill_width(text: f32, pinned: bool) -> f32 {
    if pinned {
        (text + PINNED_EXTRA).ceil()
    } else {
        (text + LEAD_IN + CLOSE_SLOT).max(MIN_PILL).ceil()
    }
}

/// A group header's width: chevron and name, plus the member count badge
/// (`badge`: the count's text width) when collapsed.
pub fn chip_width(name: f32, badge: Option<f32>) -> f32 {
    let mut width = CHIP_PAD_X + CHEVRON + CHIP_GAP + name + CHIP_PAD_X;
    if let Some(text) = badge {
        width += CHIP_GAP + text + BADGE_PAD + BADGE_INSET - CHIP_PAD_X;
    }
    width.min(CHIP_MAX).ceil()
}

/// One workspace as the strip sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub width: f32,
    /// Index into the group list; `None` for ungrouped and pinned workspaces.
    pub group: Option<usize>,
    pub active: bool,
    /// Something in it wants attention: shown on a collapsed header when hidden.
    pub activity: bool,
    pub pinned: bool,
}

impl Member for Item {
    fn pinned(&self) -> bool {
        self.pinned
    }
    fn group(&self) -> Option<usize> {
        self.group
    }
}

/// One group as the strip sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub collapsed: bool,
    pub chip_width: f32,
}

/// One run of a group's members, drawn as a tray with a header.
#[derive(Clone, Debug, PartialEq)]
pub struct Tray {
    pub group: usize,
    /// The tray's left and right edge.
    pub min_x: f32,
    pub max_x: f32,
    pub chip_x: f32,
    pub chip_width: f32,
    pub members: Range<usize>,
    /// Members a collapsed header hides.
    pub hidden: usize,
    pub hidden_activity: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StripLayout {
    pub pill_x: Vec<f32>,
    pub widths: Vec<f32>,
    pub hidden: Vec<bool>,
    /// Whether each pill sits in a tray.
    pub grouped: Vec<bool>,
    pub trays: Vec<Tray>,
    /// The whole strip, the gap after the last item excluded.
    pub width: f32,
}

impl StripLayout {
    pub fn new(items: &[Item], groups: &[Group]) -> Self {
        let n = items.len();
        let mut layout = StripLayout {
            pill_x: vec![0.0; n],
            widths: vec![0.0; n],
            hidden: vec![false; n],
            grouped: vec![false; n],
            ..Default::default()
        };
        let mut x = 0.0;
        for segment in rules::segments(items, groups.len()) {
            let (g, members) = match segment {
                Segment::Single(i) => {
                    layout.pill_x[i] = x;
                    layout.widths[i] = items[i].width;
                    x += items[i].width + GAP;
                    continue;
                }
                Segment::Group(g, members) => (g, members),
            };
            let min_x = x;
            x += GROUP_PAD;
            let chip_x = x;
            x += groups[g].chip_width + GROUP_PAD;
            let mut hidden = 0;
            let mut hidden_activity = false;
            for k in members.clone() {
                layout.grouped[k] = true;
                layout.pill_x[k] = x;
                if groups[g].collapsed && !items[k].active {
                    layout.hidden[k] = true;
                    hidden += 1;
                    hidden_activity |= items[k].activity;
                } else {
                    layout.widths[k] = items[k].width;
                    x += items[k].width + GROUP_PAD;
                }
            }
            layout.trays.push(Tray {
                group: g,
                min_x,
                max_x: x,
                chip_x,
                chip_width: groups[g].chip_width,
                members,
                hidden,
                hidden_activity,
            });
            x += GAP;
        }
        layout.width = (x - GAP).max(0.0);
        layout
    }

    fn visible(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.pill_x.len()).filter(|i| !self.hidden[*i])
    }

    /// Left and right edge of pill `index`.
    pub fn pill(&self, index: usize) -> (f32, f32) {
        (self.pill_x[index], self.pill_x[index] + self.widths[index])
    }

    /// The tray holding workspace `index`.
    pub fn tray_of(&self, index: usize) -> Option<usize> {
        self.trays.iter().position(|tray| tray.members.contains(&index))
    }

    /// The pill under `x`; each pill owns the gap after it.
    pub fn workspace_at(&self, x: f32) -> Option<usize> {
        self.visible().find(|i| {
            let gap = if self.grouped[*i] { GROUP_PAD } else { GAP };
            x >= self.pill_x[*i] && x < self.pill_x[*i] + self.widths[*i] + gap
        })
    }

    /// The tray whose header is under `x`, with a 2pt slop.
    pub fn chip_at(&self, x: f32) -> Option<usize> {
        self.trays.iter().position(|tray| x >= tray.chip_x - 2.0 && x <= tray.chip_x + tray.chip_width + 2.0)
    }

    /// Insertion index for a drop at `x`: before the first visible pill whose
    /// middle is right of it.
    pub fn insertion_index(&self, x: f32) -> usize {
        self.visible().find(|i| self.pill_x[*i] + self.widths[*i] / 2.0 > x).unwrap_or(self.pill_x.len())
    }

    /// Where the insertion line for index `index` goes.
    pub fn indicator_x(&self, index: usize) -> f32 {
        if let Some(tray) = self.trays.iter().find(|tray| tray.members.start == index) {
            return tray.min_x - GAP / 2.0;
        }
        if index < self.pill_x.len() {
            let gap = if self.grouped[index] { GROUP_PAD } else { GAP };
            return self.pill_x[index] - gap / 2.0;
        }
        self.width + GAP / 2.0
    }

    /// The pill a drop at `x` stacks onto: its middle half.
    fn stack_target(&self, x: f32) -> Option<usize> {
        self.visible().find(|i| {
            let quarter = self.widths[*i] / 4.0;
            x >= self.pill_x[*i] + quarter && x <= self.pill_x[*i] + self.widths[*i] - quarter
        })
    }

    /// What dropping pill `source` at `x` does (in order: a header, then
    /// another pill's middle, then a reorder). `items` as given to `new`;
    /// None for a drop that changes nothing.
    pub fn drop_at(&self, x: f32, source: usize, items: &[Item]) -> Option<Drop> {
        let hover = Hover {
            header: self.chip_at(x).map(|tray| (tray, self.trays[tray].group)),
            middle: self.stack_target(x),
            insertion: self.insertion_index(x),
        };
        rules::resolve(hover, source, items)
    }

    /// The furthest the strip scrolls in a window `room` wide; 0 when it fits.
    pub fn max_scroll(&self, room: f32) -> f32 {
        (self.width - room).max(0.0)
    }

    /// `scroll` kept between the strip's two ends.
    pub fn clamp_scroll(&self, scroll: f32, room: f32) -> f32 {
        scroll.clamp(0.0, self.max_scroll(room))
    }

    /// The scroll closest to `scroll` that shows pill `index` whole, clear of
    /// the faded edges ([`FADE`]) unless it is at an end of the strip.
    pub fn reveal(&self, index: Option<usize>, scroll: f32, room: f32) -> f32 {
        let Some(i) = index.filter(|i| *i < self.pill_x.len() && !self.hidden[*i]) else {
            return self.clamp_scroll(scroll, room);
        };
        let (left, right) = (self.pill_x[i] - FADE, self.pill_x[i] + self.widths[i] + FADE);
        let wanted = if left < scroll || right - left > room {
            left
        } else if right > scroll + room {
            right - room
        } else {
            scroll
        };
        self.clamp_scroll(wanted, room)
    }

    /// Whether the left and the right edge hide pills, so they fade.
    pub fn faded_edges(&self, scroll: f32, room: f32) -> (bool, bool) {
        let max = self.max_scroll(room);
        (max > 0.0 && scroll > 0.5, max > 0.0 && scroll < max - 0.5)
    }

    /// The pills not wholly in view at `scroll`: the overflow menu's list.
    pub fn overflow(&self, scroll: f32, room: f32) -> Vec<usize> {
        if self.max_scroll(room) <= 0.0 {
            return Vec::new();
        }
        self.visible()
            .filter(|i| self.pill_x[*i] < scroll - 0.5 || self.pill_x[*i] + self.widths[*i] > scroll + room + 0.5)
            .collect()
    }

    /// Where a dragged group header lands: `x` snapped to a group boundary,
    /// None for a drop inside the group itself.
    pub fn group_drop_at(&self, x: f32, tray: usize, items: &[Item]) -> Option<usize> {
        let moving = self.trays.get(tray)?.members.clone();
        let ranges: Vec<Range<usize>> = self.trays.iter().map(|t| t.members.clone()).collect();
        rules::group_drop_index(self.insertion_index(x), moving, &ranges, items)
    }
}

/// Room the strip gets out of `available` points, and whether it needs the
/// "»" overflow button: `+` always sits a gap after the strip, the "»" button
/// only when `width` does not fit.
pub fn fit(available: f32, width: f32) -> (f32, bool) {
    let room = available - GAP - PLUS_SIZE;
    if width <= room {
        (room.max(0.0), false)
    } else {
        ((room - PLUS_SIZE - BUTTON_GAP).max(0.0), true)
    }
}

/// How far a wheel or trackpad delta scrolls the strip: along its larger
/// axis, so a plain mouse wheel scrolls sideways too. egui deltas are
/// positive toward the start, the scroll offset grows toward the end.
pub fn wheel_scroll(dx: f32, dy: f32) -> f32 {
    if dx.abs() >= dy.abs() {
        -dx
    } else {
        -dy
    }
}

/// One frame of an ease-out from `current` toward `target`: most of the way
/// in [`SLIDE_SECS`], never past it, and exact once under half a point.
pub fn ease_toward(current: f32, target: f32, dt: f32) -> f32 {
    let step = 1.0 - (-dt.max(0.0) * 3.0 / SLIDE_SECS).exp();
    let next = current + (target - current) * step;
    if (target - next).abs() < 0.5 {
        target
    } else {
        next
    }
}

/// Points a second a drag at `x` (from the strip's left, in view) scrolls
/// the strip: toward the start near the left edge, toward the end near the
/// right one, faster the closer it gets; 0 in between.
pub fn edge_scroll_speed(x: f32, room: f32) -> f32 {
    let zone = EDGE_ZONE.min(room / 2.0);
    if zone <= 0.0 {
        0.0
    } else if x < zone {
        -EDGE_SPEED * ((zone - x) / zone).min(1.0)
    } else if x > room - zone {
        EDGE_SPEED * ((x - (room - zone)) / zone).min(1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
#[path = "workspace_strip/tests.rs"]
mod tests;

/// The room a drag opens along a strip or list and the room its source
/// gives up, at rest positions, as `(position, room)`. Every part resting
/// at or past the open line slides on by its room; past the hole, back by
/// its room.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Slide {
    pub open: Option<(f32, f32)>,
    pub hole: Option<(f32, f32)>,
    /// The model order: a new order (a drop landed) snaps the slides, so
    /// everything stands at its new place instead of sliding back.
    pub order: u64,
}

impl Slide {
    /// No room anywhere yet, for workspaces in this order.
    pub fn at_rest<T: std::hash::Hash>(ids: impl IntoIterator<Item = T>) -> Self {
        use std::hash::Hasher;
        let mut hasher = std::hash::DefaultHasher::new();
        ids.into_iter().for_each(|id| id.hash(&mut hasher));
        Slide { order: hasher.finish(), ..Slide::default() }
    }

    /// The dragged part hides while its room opens elsewhere.
    pub fn moving(&self) -> bool {
        self.hole.is_some()
    }

    /// How far a part resting at `pos` moves aside, eased. `key` names the
    /// part within its surface. The id leaves the order out, so a reorder
    /// does not leave a tween behind for every order seen; the order snaps
    /// it instead.
    pub fn shift(&self, ctx: &egui::Context, key: impl std::hash::Hash + std::fmt::Debug, pos: f32) -> f32 {
        let room = self.open.filter(|(line, _)| pos >= line - 0.5).map_or(0.0, |(_, room)| room);
        let hole = self.hole.filter(|(at, _)| pos > at + 0.5).map_or(0.0, |(_, room)| room);
        let id = egui::Id::unique(("boo.workspace_slide", key)).with(ctx.viewport_id());
        tween(ctx, id, room - hole, SLIDE_SECS, self.order)
    }
}

/// `target`, reached over `secs` with [`Motion::ease_out`] from wherever
/// the value under `id` was when `target` last changed, as [`Motion::ease`]
/// does. A new `epoch` (a new order, a new drag) starts it at `target`, so
/// nothing slides in from where the last one ended. Snaps while motion is
/// reduced; repaints until it lands.
pub fn tween(ctx: &egui::Context, id: egui::Id, target: f32, secs: f32, epoch: u64) -> f32 {
    #[derive(Clone, Copy)]
    struct Tween {
        from: f32,
        to: f32,
        start: f64,
        epoch: u64,
    }
    let now = ctx.input(|i| i.time);
    let secs = Motion::secs(ctx, secs);
    let at = |t: &Tween| {
        if secs <= 0.0 {
            t.to
        } else {
            t.from + (t.to - t.from) * Motion::ease_out(((now - t.start) / f64::from(secs)) as f32)
        }
    };
    let value = ctx.data_mut(|data| {
        let fresh = Tween { from: target, to: target, start: now, epoch };
        let tween = data.get_temp_mut_or_insert_with(id, || fresh);
        if tween.epoch != epoch || secs <= 0.0 {
            *tween = fresh;
        } else if tween.to != target {
            *tween = Tween { from: at(tween), to: target, start: now, epoch };
        }
        at(tween)
    });
    if (value - target).abs() > 0.01 {
        ctx.request_repaint();
        value
    } else {
        target
    }
}
