//! Drag and drop, shared by everything that drags: tabs now, workspace rows
//! and the file tree next. A [`DragController`] owns one kind of drag. Its
//! items [`DragController::arm`] it on a press; [`DragController::update`]
//! runs once a frame after the targets drew and answers with a [`Step`].
//!
//! The rules every drag follows:
//! - it starts once the pointer travels [`THRESHOLD`] points (a shorter
//!   press stays a click);
//! - the ghost keeps the item's size, at [`GHOST_OPACITY`], with the soft
//!   shadow (the only shadow in the chrome);
//! - Escape cancels, and the ghost slides back to where it came from;
//! - siblings slide apart ([`slide_offsets`], animated by [`animate`]) to
//!   open the landing slot;
//! - lists scroll at their edges ([`autoscroll_velocity`]);
//! - resting on a target for [`HOVER_SWITCH_SECS`] can open it ([`dwell`]).
//!
//! The pure parts (the phase machine, offsets, scrolling, dwelling, tweens)
//! take plain numbers so tests cover them without a context.

use std::marker::PhantomData;

use boo_plugin::style::{Motion, Space};
use eframe::egui::{self, Pos2, Rect, Vec2};

use super::ChromeAction;

/// How far the pointer travels before a press becomes a drag, in points.
/// egui still counts a press as a click up to 6 points, so a drag starts
/// only where a click no longer can.
pub const THRESHOLD: f32 = 6.0;
/// The ghost's opacity.
pub const GHOST_OPACITY: f32 = 0.95;
/// How long the pointer rests on a target before it opens (a workspace
/// row shows its workspace).
pub const HOVER_SWITCH_SECS: f64 = 0.6;
/// The band at a list's edge that scrolls it.
pub const AUTOSCROLL_BAND: f32 = Space::XXL;
/// The fastest an edge scrolls, in points per second.
pub const AUTOSCROLL_MAX: f32 = 600.0;

/// Where a drag is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// Pressed, not yet past [`THRESHOLD`].
    Pressed,
    Dragging,
    /// Cancelled, or dropped into a place: the ghost slides from `from`
    /// to where the item shows.
    Returning {
        since: f64,
        from: Pos2,
    },
}

/// One frame's pointer, as the phase machine sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
    pub pos: Option<Pos2>,
    pub down: bool,
    pub escape: bool,
    pub time: f64,
}

/// What a frame does to a drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transition {
    Stay(Phase),
    /// Released while dragging.
    Drop,
    /// Escape while dragging: slide back.
    Cancel,
    /// Over without a drop: a press released (or escaped) before the
    /// threshold, or the slide back finished.
    End,
}

/// Whether the pointer moved far enough from `press` to start a drag.
pub fn past_threshold(press: Pos2, pos: Pos2) -> bool {
    press.distance(pos) >= THRESHOLD
}

/// The phase machine: `phase` after a frame of `input`, for a drag pressed
/// at `press`. `settle`: how long the slide back takes.
pub fn advance(phase: Phase, press: Pos2, input: Pointer, settle: f64) -> Transition {
    match phase {
        Phase::Pressed if !input.down || input.escape => Transition::End,
        Phase::Pressed => match input.pos {
            Some(pos) if past_threshold(press, pos) => Transition::Stay(Phase::Dragging),
            _ => Transition::Stay(Phase::Pressed),
        },
        Phase::Dragging if input.escape => Transition::Cancel,
        Phase::Dragging if !input.down => Transition::Drop,
        Phase::Dragging => Transition::Stay(Phase::Dragging),
        Phase::Returning { since, .. } if input.time - since >= settle => Transition::End,
        returning @ Phase::Returning { .. } => Transition::Stay(returning),
    }
}

/// The ghost under the pointer: the item's `size`, held where it was
/// grabbed (`grab`: the press from the item's top left).
/// A preview card of `size` (no wider than `source`) along the top of
/// `source`, centred on `press` as far as `source` allows: the press stays
/// on it.
pub fn preview_rect(source: Rect, press: Pos2, size: Vec2) -> Rect {
    let width = size.x.min(source.width());
    let left = (press.x - width / 2.0).clamp(source.left(), (source.right() - width).max(source.left()));
    Rect::from_min_size(Pos2::new(left, source.top()), Vec2::new(width, size.y.max(source.height())))
}

pub fn ghost_rect(pointer: Pos2, grab: Vec2, size: Vec2) -> Rect {
    Rect::from_min_size(pointer - grab, size)
}

/// Cubic ease-out of `t` in 0..=1.
pub fn ease_out(t: f32) -> f32 {
    Motion::ease_out(t)
}

/// How far each of `count` items in a list moves along it while one drags:
/// `source` (its position in this list) leaves a hole the items after it
/// close, and `insert` (the position the drop lands before; `count` is the
/// end) opens one `gap` wide. Dragging an item over its own place moves
/// nothing. The dragged item itself (hidden while its ghost flies) stays.
pub fn slide_offsets(count: usize, source: Option<usize>, insert: Option<usize>, gap: f32) -> Vec<f32> {
    (0..count)
        .map(|i| {
            if source == Some(i) {
                return 0.0;
            }
            let closes = if source.is_some_and(|s| i > s) { -gap } else { 0.0 };
            let opens = if insert.is_some_and(|t| i >= t) { gap } else { 0.0 };
            closes + opens
        })
        .collect()
}

/// Where the opened slot starts along the list, for an insertion line:
/// `spans` are the items' unslid (start, end), `offsets` from
/// [`slide_offsets`] with the same `source`, `insert` and `gap`.
pub fn landing_start(
    spans: &[(f32, f32)],
    offsets: &[f32],
    source: Option<usize>,
    insert: usize,
    gap: f32,
) -> Option<f32> {
    if let Some(&(start, _)) = spans.get(insert) {
        // Over its own place: nothing moved, the slot is the hole it left.
        if source == Some(insert) {
            return Some(start);
        }
        return Some(start + offsets.get(insert).copied().unwrap_or(0.0) - gap);
    }
    let last = spans.len().checked_sub(1)?;
    let (_, end) = spans[last];
    let shift = offsets.get(last).copied().unwrap_or(0.0);
    Some(end + shift - if source == Some(last) { gap } else { 0.0 })
}

/// How fast to scroll a list spanning `lo..hi` with the pointer at `pos`
/// along it: zero in the middle, up to `max` (negative toward `lo`) the
/// deeper the pointer is in the `band` at either edge or past it.
pub fn autoscroll_velocity(pos: f32, lo: f32, hi: f32, band: f32, max: f32) -> f32 {
    if hi - lo <= 2.0 * band || band <= 0.0 {
        return 0.0;
    }
    if pos < lo + band {
        -max * ((lo + band - pos) / band).min(1.0)
    } else if pos > hi - band {
        max * ((pos - (hi - band)) / band).min(1.0)
    } else {
        0.0
    }
}

/// The pointer resting on a target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dwell<K> {
    pub key: K,
    pub since: f64,
    /// It opened already: it does not again until the pointer leaves.
    pub fired: bool,
}

/// Follows the pointer resting on `hovered` from the previous `dwell`.
/// Returns the new dwell and whether it opens this frame (after `delay`).
pub fn dwell<K: PartialEq + Copy>(
    previous: Option<Dwell<K>>,
    hovered: Option<K>,
    now: f64,
    delay: f64,
) -> (Option<Dwell<K>>, bool) {
    let Some(key) = hovered else { return (None, false) };
    let (since, fired) = match previous {
        Some(prev) if prev.key == key => (prev.since, prev.fired),
        _ => (now, false),
    };
    let due = !fired && now - since >= delay;
    (Some(Dwell { key, since, fired: fired || due }), due)
}

/// A value easing toward `to` since `start`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tween {
    pub from: f32,
    pub to: f32,
    pub start: f64,
}

/// The tween's value at `now`, eased out over `duration` seconds.
pub fn tween_value(tween: Tween, now: f64, duration: f32) -> f32 {
    if duration <= 0.0 {
        return tween.to;
    }
    let t = ((now - tween.start) / duration as f64) as f32;
    tween.from + (tween.to - tween.from) * ease_out(t)
}

/// Eases the value kept under `id` toward `target` over [`Motion::SLIDE`];
/// a new value starts from 0. Snaps when motion is reduced.
pub fn animate(ctx: &egui::Context, id: egui::Id, target: f32) -> f32 {
    tween_to(ctx, id, target, 0.0)
}

/// Like [`animate`], but a new value starts at `target`: a mark that
/// appears where it belongs and only then follows its target.
pub fn glide(ctx: &egui::Context, id: egui::Id, target: f32) -> f32 {
    tween_to(ctx, id, target, target)
}

fn tween_to(ctx: &egui::Context, id: egui::Id, target: f32, initial: f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let duration = Motion::secs(ctx, Motion::SLIDE);
    let (value, moving) = ctx.data_mut(|data| {
        let tween = data.get_temp_mut_or_insert_with(id, || Tween { from: initial, to: initial, start: now });
        if tween.to != target {
            let current = tween_value(*tween, now, duration);
            *tween = Tween { from: current, to: target, start: now };
        }
        let value = tween_value(*tween, now, duration);
        (value, (value - tween.to).abs() > 0.01)
    });
    if moving {
        ctx.request_repaint();
    }
    value
}

/// One drag: what it carries and where it came from.
#[derive(Clone, Debug)]
struct Session<P> {
    payload: P,
    press: Pos2,
    /// The press from the item's top left.
    grab: Vec2,
    /// The item where it was pressed.
    source: Rect,
    phase: Phase,
    /// The pointer's last known position: a frame without one (the pointer
    /// left the window) keeps the ghost there instead of at the press.
    last: Pos2,
    /// Where the item shows now and the pass its owner said so
    /// ([`DragController::set_home`]): a slide back aims there, so it
    /// follows a strip that scrolled or a tab that moved.
    home: Option<(Rect, u64)>,
    /// Dropped into a place at this pass: the ghost glides into the item's
    /// new home, and ends when no home is reported.
    landed: Option<u64>,
}

/// A drop of this pass, kept so its owner can still send the ghost back
/// ([`DragController::slide_back`]) or into its new place
/// ([`DragController::land`]).
#[derive(Clone, Debug)]
struct Released<P> {
    session: Session<P>,
    pass: u64,
    /// The ghost's top left when let go.
    from: Pos2,
}

/// Every animation a drag keyed with [`DragController::anim_id`]: a new
/// drag clears them, so it starts from rest, not from the last one's ends.
#[derive(Clone, Debug, Default)]
struct Anims(Vec<egui::Id>);

/// What a frame did to a [`DragController`]'s drag.
#[derive(Clone, Debug, PartialEq)]
pub enum Step<P> {
    /// No drag, or a press that is not one yet.
    Idle,
    /// Dragging: the ghost is at `ghost`.
    Dragging { payload: P, pointer: Pos2, ghost: Rect },
    /// Released over `pointer`: the owner drops `payload` there.
    Dropped { payload: P, pointer: Pos2 },
    /// Cancelled: the ghost slides back.
    Returning { payload: P, ghost: Rect },
}

/// One kind of drag (tabs, workspace rows). Its state lives in the egui
/// context, so the controller itself is a key and copies freely.
pub struct DragController<P> {
    id: egui::Id,
    _payload: PhantomData<fn() -> P>,
}

impl<P> Clone for DragController<P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Copy for DragController<P> {}

impl<P: Clone + Send + Sync + 'static> DragController<P> {
    pub fn new(name: &'static str) -> Self {
        DragController { id: egui::Id::unique(("boo.drag", name)), _payload: PhantomData }
    }

    /// Each window drags on its own: the context's data is shared by all.
    fn key(&self, ctx: &egui::Context) -> egui::Id {
        self.id.with(ctx.viewport_id())
    }

    fn session(&self, ctx: &egui::Context) -> Option<Session<P>> {
        // The key first: `viewport_id` locks the context, which `data` holds.
        let key = self.key(ctx);
        ctx.data(|data| data.get_temp::<Option<Session<P>>>(key)).flatten()
    }

    fn store(&self, ctx: &egui::Context, session: Option<Session<P>>) {
        let key = self.key(ctx);
        ctx.data_mut(|data| data.insert_temp(key, session));
    }

    /// Arms a drag of `payload` when `response` (its item) was pressed this
    /// frame with the primary button. It starts past [`THRESHOLD`].
    pub fn arm(&self, response: &egui::Response, payload: P) {
        self.arm_sized(response, payload, None);
    }

    /// Like [`Self::arm`], but its ghost is a small preview of at most
    /// `preview`, over the source where it was grabbed, not the whole
    /// source (a header as wide as the column).
    pub fn arm_preview(&self, response: &egui::Response, payload: P, preview: Vec2) {
        self.arm_sized(response, payload, Some(preview));
    }

    fn arm_sized(&self, response: &egui::Response, payload: P, preview: Option<Vec2>) {
        let ctx = &response.ctx;
        let pressed = ctx.input(|i| i.pointer.primary_pressed());
        if !pressed || press_claimed(ctx) || !response.is_pointer_button_down_on() || self.session(ctx).is_some() {
            return;
        }
        let Some(press) = ctx.input(|i| i.pointer.press_origin()) else { return };
        let source = preview.map_or(response.rect, |size| preview_rect(response.rect, press, size));
        let grab = press - source.min;
        let session =
            Session { payload, press, grab, source, phase: Phase::Pressed, last: press, home: None, landed: None };
        self.store(ctx, Some(session));
    }

    /// The payload while it drags or slides back.
    pub fn dragged(&self, ctx: &egui::Context) -> Option<P> {
        self.session(ctx).filter(|s| s.phase != Phase::Pressed).map(|s| s.payload)
    }

    /// The payload while it drags (not while it slides back).
    pub fn dragging(&self, ctx: &egui::Context) -> Option<P> {
        self.session(ctx).filter(|s| s.phase == Phase::Dragging).map(|s| s.payload)
    }

    /// Whether the ghost slides back after a cancel, or into its new place
    /// after a drop.
    pub fn returning(&self, ctx: &egui::Context) -> bool {
        self.session(ctx).is_some_and(|s| matches!(s.phase, Phase::Returning { .. }))
    }

    /// Whether the ghost glides into the place a drop gave its item: the
    /// list already shows the result, so nothing there slides.
    pub fn landing(&self, ctx: &egui::Context) -> bool {
        self.session(ctx).is_some_and(|s| s.landed.is_some())
    }

    /// Reports where the dragged item shows this frame (its hole in the
    /// list, or its new place after a drop): the ghost returns there.
    pub fn set_home(&self, ctx: &egui::Context, rect: Rect) {
        let Some(mut session) = self.session(ctx).filter(|s| s.phase != Phase::Pressed) else { return };
        session.home = Some((rect, ctx.cumulative_pass_nr()));
        self.store(ctx, Some(session));
    }

    /// Swaps the payload of the running drag, for an owner that keeps it in
    /// step with a model that changed under it.
    pub fn refresh(&self, ctx: &egui::Context, payload: P) {
        let Some(mut session) = self.session(ctx) else { return };
        session.payload = payload;
        self.store(ctx, Some(session));
    }

    /// Ends the drag at once, without a slide back: its item is gone.
    pub fn end(&self, ctx: &egui::Context) {
        self.reset_anims(ctx);
        self.store(ctx, None);
    }

    /// After a [`Step::Dropped`] that landed nowhere: the ghost slides back
    /// to where the item shows. Call in the frame of the drop.
    pub fn slide_back(&self, ctx: &egui::Context) {
        self.resume(ctx, false);
    }

    /// After a [`Step::Dropped`] that moved the item: the ghost glides into
    /// the place its owner reports next ([`Self::set_home`]), or ends when
    /// none does. Call in the frame of the drop.
    pub fn land(&self, ctx: &egui::Context) {
        self.resume(ctx, true);
    }

    fn resume(&self, ctx: &egui::Context, landed: bool) {
        let key = self.key(ctx).with("released");
        let pass = ctx.cumulative_pass_nr();
        let released = ctx.data_mut(|data| {
            let released = data.get_temp::<Released<P>>(key);
            data.remove::<Released<P>>(key);
            released
        });
        let Some(Released { mut session, from, .. }) = released.filter(|r| r.pass == pass) else { return };
        let since = ctx.input(|i| i.time);
        session.phase = Phase::Returning { since, from };
        session.landed = landed.then_some(pass);
        if landed {
            // Its old place is not where it goes.
            session.home = None;
        }
        self.store(ctx, Some(session));
        ctx.request_repaint();
    }

    /// A stable key for this drag's animation of `item`, in this window. A
    /// new drag starts them all from rest.
    pub fn anim_id(&self, ctx: &egui::Context, item: impl std::hash::Hash + std::fmt::Debug) -> Option<egui::Id> {
        self.session(ctx).filter(|s| s.phase != Phase::Pressed)?;
        let key = self.key(ctx);
        let id = key.with(("anim", item));
        ctx.data_mut(|data| {
            let anims = data.get_temp_mut_or_default::<Anims>(key.with("anims"));
            if !anims.0.contains(&id) {
                anims.0.push(id);
            }
        });
        Some(id)
    }

    /// Forgets every animation keyed with [`Self::anim_id`].
    fn reset_anims(&self, ctx: &egui::Context) {
        let key = self.key(ctx).with("anims");
        ctx.data_mut(|data| {
            for id in data.remove_temp::<Anims>(key).unwrap_or_default().0 {
                data.remove::<Tween>(id);
            }
        });
    }

    /// Advances the drag a frame. Call once a frame, after every target drew.
    pub fn update(&self, ctx: &egui::Context) -> Step<P> {
        let Some(mut session) = self.session(ctx) else { return Step::Idle };
        // Escape belongs to the drag from the press on, so a terminal under
        // a pressed tab doesn't get it too.
        let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if escape {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        }
        let input = ctx.input(|i| Pointer {
            pos: i.pointer.latest_pos(),
            down: i.pointer.primary_down(),
            escape,
            time: i.time,
        });
        let pass = ctx.cumulative_pass_nr();
        let pointer = input.pos.unwrap_or(session.last);
        let moved = pointer != session.last;
        session.last = pointer;
        let settle = Motion::secs(ctx, Motion::SLIDE) as f64;
        let ghost_at = |pointer: Pos2| ghost_rect(pointer, session.grab, session.source.size());
        let step = match advance(session.phase, session.press, input, settle) {
            Transition::End => {
                self.end(ctx);
                return Step::Idle;
            }
            Transition::Drop => {
                self.store(ctx, None);
                let from = ghost_at(pointer).min;
                let payload = session.payload.clone();
                let key = self.key(ctx).with("released");
                ctx.data_mut(|data| data.insert_temp(key, Released { session, pass, from }));
                return Step::Dropped { payload, pointer };
            }
            Transition::Cancel => {
                let from = ghost_at(pointer).min;
                session.phase = Phase::Returning { since: input.time, from };
                Step::Returning { payload: session.payload.clone(), ghost: ghost_at(pointer) }
            }
            Transition::Stay(Phase::Pressed) => {
                session.phase = Phase::Pressed;
                self.store(ctx, Some(session));
                return Step::Idle;
            }
            Transition::Stay(Phase::Dragging) => {
                if session.phase == Phase::Pressed {
                    self.reset_anims(ctx);
                }
                session.phase = Phase::Dragging;
                Step::Dragging { payload: session.payload.clone(), pointer, ghost: ghost_at(pointer) }
            }
            Transition::Stay(phase @ Phase::Returning { since, from }) => {
                session.phase = phase;
                let start = Rect::from_min_size(from, session.source.size());
                let home = session.home.filter(|(_, at)| *at == pass).map(|(rect, _)| rect);
                let to = match (home, session.landed) {
                    (Some(rect), _) => rect,
                    (None, None) => session.source,
                    // The owner may show the new place a frame late; past
                    // that there is none to glide into.
                    (None, Some(at)) if pass <= at + 1 => start,
                    (None, Some(_)) => {
                        self.end(ctx);
                        return Step::Idle;
                    }
                };
                let t = if settle <= 0.0 { 1.0 } else { ((input.time - since) / settle) as f32 };
                Step::Returning { payload: session.payload.clone(), ghost: start.lerp_towards(&to, ease_out(t)) }
            }
        };
        self.store(ctx, Some(session));
        mark_active(ctx);
        match step {
            // A still pointer over a still list needs no frames, only a
            // slow tick for dwelling; animations ask for their own.
            Step::Dragging { .. } if !moved => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
            _ => ctx.request_repaint(),
        }
        step
    }
}

/// Where [`mark_active`] notes the pass: per window, as a drag in one
/// window must not hold the keyboard of another.
fn active_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("boo.drag.active").with(ctx.viewport_id())
}

/// Notes that a drag runs this frame.
fn mark_active(ctx: &egui::Context) {
    let (id, pass) = (active_id(ctx), ctx.cumulative_pass_nr());
    ctx.data_mut(|data| data.insert_temp(id, pass));
}

/// Where [`claim_press`] notes the pass whose press is taken.
fn claimed_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("boo.drag.claimed").with(ctx.viewport_id())
}

/// Keeps this pass's press from arming any drag: a split border under it
/// took the press, and the header beneath must not start a tab drag too.
pub fn claim_press(ctx: &egui::Context) {
    let (id, pass) = (claimed_id(ctx), ctx.cumulative_pass_nr());
    ctx.data_mut(|data| data.insert_temp(id, pass));
}

fn press_claimed(ctx: &egui::Context) -> bool {
    let (id, pass) = (claimed_id(ctx), ctx.cumulative_pass_nr());
    ctx.data(|data| data.get_temp::<u64>(id)) == Some(pass)
}

/// The open hand over `response` while nothing drags: a drag can start
/// there. Call it after the widgets on top (a close button) interact.
pub fn grab_on_hover(response: &egui::Response) {
    if response.hovered() && !any_active(&response.ctx) {
        response.ctx.set_cursor_icon(egui::CursorIcon::Grab);
    }
}

/// Whether any drag ran in this window this frame or the last one: the
/// keyboard belongs to it (Escape cancels it instead of reaching a
/// terminal).
pub fn any_active(ctx: &egui::Context) -> bool {
    let (id, pass) = (active_id(ctx), ctx.cumulative_pass_nr());
    ctx.data(|data| data.get_temp::<u64>(id)).is_some_and(|at| at + 1 >= pass)
}

/// Paints a ghost at `rect` above everything: the soft shadow, then
/// `content` at [`GHOST_OPACITY`]. A ghost that leaves its window is not
/// clipped by it: it moves into a borderless, click-through window of its
/// own that follows it across the screen. The first frames of a drag lift
/// it: it grows a little past its rest size and its shadow deepens, so the
/// grab reads before the pointer has gone far.
pub fn paint_ghost(
    ctx: &egui::Context,
    layer: &'static str,
    rect: Rect,
    radius: f32,
    content: impl FnOnce(&egui::Painter),
) {
    let lifted = lift(ctx, layer);
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique(("boo.drag.ghost", layer)));
    let window = ctx.input(|i| i.viewport().inner_rect);
    match window.filter(|_| !ctx.content_rect().contains_rect(rect)) {
        // A layer of its own: a layer transform is sticky and shared by
        // every window, so the floating one would shift the next ghost here.
        Some(window) => {
            let layer = egui::LayerId::new(layer.order, layer.id.with("float"));
            float_ghost(ctx, layer, rect, radius, lifted, window.min.to_vec2(), content)
        }
        None => {
            ctx.set_transform_layer(layer, lift_transform(rect, lifted));
            ghost_shape(ctx, &ctx.layer_painter(layer), rect, radius, lifted, content)
        }
    }
}

/// How long a ghost takes to lift off once a drag starts.
const LIFT_SECS: f32 = 0.18;
/// How much larger a lifted ghost is than its rest size, at rest in the
/// air; the lift overshoots it briefly.
const LIFT_SCALE: f32 = 0.03;
/// How far past [`LIFT_SCALE`] the lift overshoots, as a share of it.
const LIFT_OVERSHOOT: f32 = 0.6;

/// How far the ghost on `layer` has lifted: 0 the frame its drag starts,
/// eased to 1 over [`LIFT_SECS`] with a small overshoot past it. A ghost
/// not painted last pass starts a new lift.
fn lift(ctx: &egui::Context, layer: &'static str) -> f32 {
    let id = egui::Id::unique(("boo.drag.ghost.lift", layer)).with(ctx.viewport_id());
    let (now, pass) = (ctx.input(|i| i.time), ctx.cumulative_pass_nr());
    let start = match ctx.data(|d| d.get_temp::<(f64, u64)>(id)) {
        Some((start, last)) if last + 1 >= pass => start,
        _ => now,
    };
    ctx.data_mut(|d| d.insert_temp(id, (start, pass)));
    if Motion::reduced(ctx) {
        return 1.0;
    }
    let t = ((now - start) as f32 / LIFT_SECS).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    lift_curve(t)
}

/// The lift at `t` of its way (0..=1): out past 1 by [`LIFT_OVERSHOOT`] at
/// about two thirds, settling on 1.
fn lift_curve(t: f32) -> f32 {
    // An ease-out-back: overshoots once, then settles.
    let c = LIFT_OVERSHOOT * 4.0;
    let u = t - 1.0;
    1.0 + (c + 1.0) * u * u * u + c * u * u
}

/// The transform that grows `rect` about its centre by the lift.
fn lift_transform(rect: Rect, lifted: f32) -> egui::emath::TSTransform {
    let scale = 1.0 + LIFT_SCALE * lifted;
    let c = rect.center().to_vec2();
    egui::emath::TSTransform::new(c - c * scale, scale)
}

/// The shadow and the content, on `painter`. The shadow deepens as the
/// ghost lifts.
fn ghost_shape(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    lifted: f32,
    content: impl FnOnce(&egui::Painter),
) {
    let mut painter = painter.clone();
    let color = ctx.global_style().visuals.popup_shadow.color;
    let up = lifted.clamp(0.0, 1.2);
    let shadow = egui::epaint::Shadow {
        offset: [0, (2.0 + 4.0 * up).round() as i8],
        blur: (8.0 + 10.0 * up).round() as u8,
        spread: 0,
        color,
    };
    painter.add(shadow.as_shape(rect, radius));
    painter.set_opacity(GHOST_OPACITY);
    content(&painter);
}

/// Room around a floating ghost for its shadow.
const GHOST_MARGIN: f32 = 16.0;

fn ghost_viewport() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("boo.drag.ghost.window")
}

/// The ghost in its own window: `rect` is in the source window's points,
/// `origin` where that window's content starts on screen. The content draws
/// at its usual coordinates; a layer transform moves it into the window.
fn float_ghost(
    ctx: &egui::Context,
    layer: egui::LayerId,
    rect: Rect,
    radius: f32,
    lifted: f32,
    origin: Vec2,
    content: impl FnOnce(&egui::Painter),
) {
    // Room for the lift too: it grows the ghost about its centre.
    let area = rect.expand(GHOST_MARGIN + rect.size().max_elem() * LIFT_SCALE);
    let builder = egui::ViewportBuilder::default()
        .with_title("Boo drag")
        .with_decorations(false)
        .with_transparent(true)
        .with_has_shadow(false)
        .with_resizable(false)
        .with_taskbar(false)
        .with_active(false)
        .with_always_on_top()
        .with_mouse_passthrough(true)
        .with_position(area.min + origin)
        .with_inner_size(area.size());
    let mut content = Some(content);
    ctx.show_viewport_immediate(ghost_viewport(), builder, |ctx, _| {
        let to_window = egui::emath::TSTransform::from_translation(-area.min.to_vec2());
        ctx.set_transform_layer(layer, to_window * lift_transform(rect, lifted));
        let painter = egui::Painter::new(ctx.clone(), layer, area);
        if let Some(content) = content.take() {
            ghost_shape(ctx, &painter, rect, radius, lifted, content);
        }
    });
}

/// How far past its strip or list a dragged workspace goes before a release
/// opens it as a window of its own.
pub(crate) const DETACH_REACH: f32 = 48.0;
/// The window a dragged workspace turns into far from home.
const WINDOW_GHOST: Vec2 = Vec2::new(176.0, 112.0);
/// That window's title bar.
const WINDOW_GHOST_TITLE: f32 = 22.0;
const WINDOW_GHOST_RADIUS: f32 = 10.0;
/// How long other windows keep a dragged workspace they no longer hear of.
const FLIGHT_TTL: std::time::Duration = std::time::Duration::from_millis(500);

/// Where a workspace dragged from `home` (its strip or list) lands if let go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Landing {
    /// Near home: the strip or list takes it.
    Home,
    /// Over another main window: it moves there.
    Window(egui::ViewportId),
    /// Far from home, over no other window: a new window at this frame
    /// (screen points), the source window's size with its title bar
    /// centred under the pointer, where the ghost showed it.
    New(Rect),
}

/// Where a workspace dragged from `home` lands when let go at `pointer`,
/// both in this window's points.
fn landing(ctx: &egui::Context, pointer: Pos2, home: Rect) -> Landing {
    if home.expand(DETACH_REACH).contains(pointer) {
        return Landing::Home;
    }
    let own = ctx.viewport_id();
    let inside = ctx.content_rect().contains(pointer);
    let (mains, offered) = ctx.data(|data| {
        let mains = data.get_temp::<MainWindows>(main_windows_id()).unwrap_or_default();
        let offered = data.get_temp::<Flight>(flight_id()).filter(|f| f.source == own).and_then(|f| f.slot);
        (mains, offered.map(|(viewport, _)| viewport))
    });
    ctx.input(|i| {
        let Some(window) = i.viewport().inner_rect else { return Landing::Home };
        let at = window.min + pointer.to_vec2();
        let size = i.viewport().outer_rect.map_or(window.size(), |outer| outer.size());
        // Only main windows take a workspace (not the quick terminal, a
        // detached pane or the ghost); the one that offered a slot wins
        // where windows overlap.
        let mut under: Vec<egui::ViewportId> = i
            .raw
            .viewports
            .iter()
            .filter(|(id, _)| !inside && **id != own && mains.knows(**id))
            .filter(|(_, info)| info.outer_rect.is_some_and(|rect| rect.contains(at)))
            .map(|(id, _)| *id)
            .collect();
        under.sort_by_key(|id| Some(*id) != offered);
        let under = under.first().copied();
        match under {
            Some(viewport) => Landing::Window(viewport),
            None => Landing::New(Rect::from_min_size(at - egui::vec2(size.x / 2.0, WINDOW_GHOST_TITLE / 2.0), size)),
        }
    })
}

/// What the workspace at `index`, dragged from `home` and let go at
/// `pointer`, does away from home: moves to the window under it, at the
/// slot that window offered, or opens as a window of its own. None near
/// home. Ends the drag's flight.
pub fn drop_away(ctx: &egui::Context, pointer: Pos2, index: usize, home: Rect) -> Option<ChromeAction> {
    let slot = end_flight(ctx);
    match landing(ctx, pointer, home) {
        Landing::Home => None,
        Landing::Window(viewport) => Some(ChromeAction::MoveWorkspaceToWindow {
            index,
            viewport,
            at: slot.filter(|(offered, _)| *offered == viewport).map(|(_, at)| at),
        }),
        Landing::New(frame) => Some(ChromeAction::DetachWorkspace { index, frame }),
    }
}

/// A workspace dragging in one window, as every window sees it: a window it
/// hovers shows where it would land there and offers that slot.
#[derive(Clone, Debug)]
struct Flight {
    source: egui::ViewportId,
    /// The pointer, in screen points.
    screen: Pos2,
    /// When the source last saw it. Wall clock: each window's input time
    /// counts from when that window opened.
    time: std::time::Instant,
    /// The window it hovers and the slot that window offers.
    slot: Option<(egui::ViewportId, usize)>,
    /// The workspace's name, for the room a window opens for it.
    name: String,
}

/// The viewports that said they are main windows: the only ones a dragged
/// workspace can move to. A closed one stays listed, but it is no longer
/// among the viewports a drop looks at.
#[derive(Clone, Debug, Default)]
struct MainWindows(Vec<egui::ViewportId>);

impl MainWindows {
    fn knows(&self, viewport: egui::ViewportId) -> bool {
        self.0.contains(&viewport)
    }
}

fn main_windows_id() -> egui::Id {
    egui::Id::unique("boo.drag.main_windows")
}

/// Notes that this viewport is a main window, which can take a workspace
/// dragged from another one. Call once a frame from every main window.
pub fn mark_main_window(ctx: &egui::Context) {
    let viewport = ctx.viewport_id();
    ctx.data_mut(|data| {
        let mains = data.get_temp_mut_or_default::<MainWindows>(main_windows_id());
        if !mains.0.contains(&viewport) {
            mains.0.push(viewport);
        }
    });
}

/// A workspace dragged in another window, over this one.
#[derive(Clone, Debug)]
pub struct Incoming {
    /// The pointer, in this window's points.
    pub at: Pos2,
    pub name: String,
}

fn flight_id() -> egui::Id {
    egui::Id::unique("boo.drag.flight")
}

/// Tells the other windows this window drags the workspace `name` at
/// `pointer`. Call every frame of the drag.
fn fly(ctx: &egui::Context, pointer: Pos2, name: &str) {
    let Some(window) = ctx.input(|i| i.viewport().inner_rect) else { return };
    let time = std::time::Instant::now();
    let source = ctx.viewport_id();
    let screen = window.min + pointer.to_vec2();
    let start = || Flight { source, screen, time, slot: None, name: name.to_owned() };
    ctx.data_mut(|data| {
        // The same flight keeps its offered slot and name; anything else
        // starts over.
        let flight = data.get_temp_mut_or_insert_with(flight_id(), start);
        if flight.source != source || flight.name != name || time.duration_since(flight.time) >= FLIGHT_TTL {
            *flight = start();
        }
        flight.screen = screen;
        flight.time = time;
    });
}

/// Ends this window's flight; the slot another window offered, if any.
pub fn end_flight(ctx: &egui::Context) -> Option<(egui::ViewportId, usize)> {
    ctx.animate_bool_with_time(window_t_id(ctx), false, 0.0);
    let own = ctx.viewport_id();
    ctx.data_mut(|data| {
        let flight = data.get_temp::<Flight>(flight_id()).filter(|f| f.source == own)?;
        data.remove::<Flight>(flight_id());
        flight.slot
    })
}

/// The workspace dragged in another window, while it hovers over this one.
pub fn incoming(ctx: &egui::Context) -> Option<Incoming> {
    // Only a main window's workspace list asks.
    mark_main_window(ctx);
    let flight = ctx.data(|data| data.get_temp::<Flight>(flight_id()))?;
    if flight.source == ctx.viewport_id() {
        return None;
    }
    let window = ctx.input(|i| i.viewport().inner_rect);
    if flight.time.elapsed() > FLIGHT_TTL {
        return None;
    }
    let at = flight.screen - window?.min.to_vec2();
    ctx.content_rect().contains(at).then_some(Incoming { at, name: flight.name })
}

/// Offers the incoming workspace slot `at` in this window, or withdraws
/// this window's offer.
pub fn offer(ctx: &egui::Context, at: Option<usize>) {
    let own = ctx.viewport_id();
    ctx.data_mut(|data| {
        let Some(mut flight) = data.get_temp::<Flight>(flight_id()) else { return };
        let ours = flight.slot.is_some_and(|(viewport, _)| viewport == own);
        if at.is_none() && !ours {
            return;
        }
        flight.slot = at.map(|at| (own, at));
        data.insert_temp(flight_id(), flight);
    });
}

/// How far a list or strip spanning `rect` scrolls this frame while
/// something drags near its ends (`vertical`: along y), in proportion to how
/// close the pointer is. The caller says whether a drag runs.
pub fn edge_autoscroll(ctx: &egui::Context, rect: Rect, vertical: bool) -> f32 {
    let (pointer, dt) = ctx.input(|i| (i.pointer.latest_pos(), i.stable_dt.min(0.1)));
    let Some(pointer) = pointer else { return 0.0 };
    let (pos, range, across, breadth) = if vertical {
        (pointer.y, rect.y_range(), pointer.x, rect.x_range())
    } else {
        (pointer.x, rect.x_range(), pointer.y, rect.y_range())
    };
    // Across the strip the pointer must be on it, give or take a little; past
    // its ends it scrolls at full speed. Only a band's reach past them: a
    // pointer over a sidebar beside the strip leaves it alone.
    if !breadth.expand(Space::SM).contains(across) || !range.expand(AUTOSCROLL_BAND).contains(pos) {
        return 0.0;
    }
    let velocity = autoscroll_velocity(pos, range.min, range.max, AUTOSCROLL_BAND, AUTOSCROLL_MAX);
    if velocity != 0.0 {
        ctx.request_repaint();
    }
    velocity * dt
}

/// Where a tab dropped at `pointer` tears off to: a new window's frame
/// (screen points, sized like this window, its title bar under the
/// pointer) once the pointer left this window by [`DETACH_REACH`] and is
/// over no other main window.
pub fn tear_off_frame(ctx: &egui::Context, pointer: Pos2) -> Option<Rect> {
    match landing(ctx, pointer, ctx.content_rect()) {
        Landing::New(frame) => Some(frame),
        Landing::Home | Landing::Window(_) => None,
    }
}

fn window_t_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("boo.drag.window_ghost").with(ctx.viewport_id())
}

/// Follows the workspace `name` dragged from `home` to `pointer`: tells the other
/// windows, and answers how far its ghost has grown into a window, 1 while
/// a release would open one, easing back to 0 near home.
pub fn follow_away(ctx: &egui::Context, pointer: Pos2, home: Rect, name: &str) -> f32 {
    fly(ctx, pointer, name);
    let away = matches!(landing(ctx, pointer, home), Landing::New(_));
    ctx.animate_bool_with_time(window_t_id(ctx), away, Motion::secs(ctx, Motion::SLIDE))
}

/// The ghost of a workspace that would open as a window: a small window
/// titled `title`, its title bar under `pointer`, grown by `t` from the
/// pill at `from` (`radius` its corners).
pub fn paint_window_ghost(
    ctx: &egui::Context,
    layer: &'static str,
    (pointer, t): (Pos2, f32),
    from: Rect,
    radius: f32,
    title: &str,
    tokens: &super::tokens::Tokens,
) {
    let font = boo_plugin::style::Type::Control.font();
    let title = super::text::drawable(ctx, &font, title).into_owned();
    let window =
        Rect::from_min_size(pointer - egui::vec2(WINDOW_GHOST.x / 2.0, WINDOW_GHOST_TITLE / 2.0), WINDOW_GHOST);
    let rect = from.lerp_towards(&window, t);
    let radius = egui::lerp(radius..=WINDOW_GHOST_RADIUS, t);
    paint_ghost(ctx, layer, rect, radius, |painter| {
        let painter = painter.with_clip_rect(rect);
        painter.rect_filled(rect, radius, tokens.terminal);
        let bar = Rect::from_min_size(rect.min, egui::vec2(rect.width(), WINDOW_GHOST_TITLE.min(rect.height())));
        painter.rect_filled(bar, egui::CornerRadius { nw: radius as u8, ne: radius as u8, sw: 0, se: 0 }, tokens.bar);
        let ink = |color: egui::Color32| color.gamma_multiply(t);
        for i in 0..3 {
            let center = egui::pos2(bar.left() + Space::MD + 2.0 + i as f32 * 11.0, bar.center().y);
            painter.circle_filled(center, 3.5, ink(tokens.text_faint));
        }
        // Centred between the traffic lights and a matching right inset.
        let lights = Space::MD + 2.0 + 2.0 * 11.0 + 3.5 + Space::SM;
        let galley = painter.layout_no_wrap(title, font, tokens.text);
        let galley = super::text::fit(&painter, galley, bar.width() - 2.0 * lights);
        painter.galley(bar.center() - galley.size() / 2.0, galley, tokens.text);
        // A prompt and a line of output, faint.
        let left = rect.left() + Space::MD;
        for (row, width) in [(0.0, 0.45), (1.0, 0.7)] {
            let y = bar.bottom() + Space::MD + row * Space::MD * 1.5;
            let line =
                Rect::from_min_size(egui::pos2(left, y), egui::vec2((rect.width() - 2.0 * Space::MD) * width, 3.0));
            painter.rect_filled(line, 1.5, ink(tokens.text_faint.gamma_multiply(0.6)));
        }
        painter.rect_stroke(rect, radius, egui::Stroke::new(1.0, tokens.border), egui::StrokeKind::Inside);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    /// The lift starts at rest, overshoots once and settles on 1.
    #[test]
    fn lift_overshoots_then_settles() {
        assert!(lift_curve(0.0).abs() < 1e-5);
        assert!((lift_curve(1.0) - 1.0).abs() < 1e-5);
        let peak = (0..=100).map(|i| lift_curve(i as f32 / 100.0)).fold(0.0, f32::max);
        assert!(peak > 1.05 && peak < 1.0 + LIFT_OVERSHOOT, "peak {peak}");
    }

    #[test]
    fn a_preview_is_small_and_keeps_the_press_on_it() {
        let header = Rect::from_min_size(pos2(0.0, 100.0), vec2(800.0, 28.0));
        let card = preview_rect(header, pos2(400.0, 110.0), vec2(200.0, 104.0));
        assert_eq!(card, Rect::from_min_size(pos2(300.0, 100.0), vec2(200.0, 104.0)));
        let edge = preview_rect(header, pos2(790.0, 110.0), vec2(200.0, 104.0));
        assert_eq!(edge.right(), 800.0, "stays over its source");
        let narrow = Rect::from_min_size(pos2(0.0, 0.0), vec2(120.0, 30.0));
        assert_eq!(preview_rect(narrow, pos2(10.0, 10.0), vec2(200.0, 20.0)), narrow, "never wider or lower");
    }

    /// Runs one pass that presses at `at` over a draggable header.
    fn press(ctx: &egui::Context, at: Pos2, claim: bool, drag: DragController<u8>) {
        let hover = egui::Event::PointerMoved(at);
        let down = egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        // A hover pass first: egui hits widgets laid out the pass before.
        for events in [vec![hover], vec![down]] {
            let raw = egui::RawInput { events, ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| {
                if claim {
                    claim_press(ui.ctx());
                }
                let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 30.0));
                let response = ui.interact(rect, egui::Id::unique("head"), egui::Sense::click_and_drag());
                drag.arm(&response, 7);
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn a_claimed_press_arms_no_drag() {
        let drag = DragController::<u8>::new("test");
        let ctx = egui::Context::default();
        press(&ctx, pos2(190.0, 10.0), true, drag);
        assert!(drag.session(&ctx).is_none(), "the split border took the press");
        let ctx = egui::Context::default();
        press(&ctx, pos2(190.0, 10.0), false, drag);
        assert!(drag.session(&ctx).is_some());
    }

    fn input(pos: Pos2, down: bool) -> Pointer {
        Pointer { pos: Some(pos), down, escape: false, time: 1.0 }
    }

    #[test]
    fn a_press_drags_only_past_six_points() {
        let press = pos2(10.0, 10.0);
        assert_eq!(
            advance(Phase::Pressed, press, input(pos2(13.0, 10.0), true), 0.15),
            Transition::Stay(Phase::Pressed)
        );
        assert_eq!(
            advance(Phase::Pressed, press, input(pos2(14.0, 14.0), true), 0.15),
            Transition::Stay(Phase::Pressed)
        );
        assert_eq!(
            advance(Phase::Pressed, press, input(pos2(15.0, 15.0), true), 0.15),
            Transition::Stay(Phase::Dragging)
        );
        // Released first: a click, not a drag.
        assert_eq!(advance(Phase::Pressed, press, input(pos2(11.0, 10.0), false), 0.15), Transition::End);
    }

    #[test]
    fn a_drag_drops_on_release_and_cancels_on_escape() {
        let press = pos2(0.0, 0.0);
        let at = pos2(50.0, 0.0);
        assert_eq!(advance(Phase::Dragging, press, input(at, true), 0.15), Transition::Stay(Phase::Dragging));
        assert_eq!(advance(Phase::Dragging, press, input(at, false), 0.15), Transition::Drop);
        let escape = Pointer { escape: true, ..input(at, true) };
        assert_eq!(advance(Phase::Dragging, press, escape, 0.15), Transition::Cancel);
    }

    #[test]
    fn the_slide_back_ends_after_settling() {
        let returning = Phase::Returning { since: 1.0, from: pos2(0.0, 0.0) };
        let at = |time| Pointer { time, ..input(pos2(0.0, 0.0), false) };
        assert_eq!(advance(returning, pos2(0.0, 0.0), at(1.1), 0.15), Transition::Stay(returning));
        assert_eq!(advance(returning, pos2(0.0, 0.0), at(1.2), 0.15), Transition::End);
    }

    #[test]
    fn the_ghost_keeps_its_grab_and_size() {
        let rect = ghost_rect(pos2(100.0, 50.0), vec2(20.0, 10.0), vec2(180.0, 32.0));
        assert_eq!(rect, Rect::from_min_size(pos2(80.0, 40.0), vec2(180.0, 32.0)));
    }

    #[test]
    fn siblings_close_the_hole_and_open_the_slot() {
        // Dragging the second of four tabs before the fourth.
        assert_eq!(slide_offsets(4, Some(1), Some(3), 10.0), [0.0, 0.0, -10.0, 0.0]);
        // Before the first.
        assert_eq!(slide_offsets(4, Some(2), Some(0), 10.0), [10.0, 10.0, 0.0, 0.0]);
        // Over its own place, or just after it: nothing moves.
        assert_eq!(slide_offsets(3, Some(1), Some(1), 10.0), [0.0, 0.0, 0.0]);
        assert_eq!(slide_offsets(3, Some(1), Some(2), 10.0), [0.0, 0.0, 0.0]);
        // Out of the list: the hole closes.
        assert_eq!(slide_offsets(3, Some(0), None, 10.0), [0.0, -10.0, -10.0]);
        // From another list: only the slot opens.
        assert_eq!(slide_offsets(3, None, Some(1), 10.0), [0.0, 10.0, 10.0]);
    }

    #[test]
    fn the_landing_slot_starts_where_the_gap_opens() {
        let spans = [(0.0, 10.0), (10.0, 20.0), (20.0, 30.0), (30.0, 40.0)];
        let line = |source, insert| {
            let offsets = slide_offsets(4, source, Some(insert), 10.0);
            landing_start(&spans, &offsets, source, insert, 10.0)
        };
        assert_eq!(line(Some(1), 3), Some(20.0));
        assert_eq!(line(Some(2), 0), Some(0.0));
        assert_eq!(line(Some(1), 1), Some(10.0));
        assert_eq!(line(Some(1), 2), Some(10.0));
        assert_eq!(line(Some(1), 4), Some(30.0));
        assert_eq!(line(Some(3), 4), Some(30.0));
        assert_eq!(line(None, 4), Some(40.0));
        assert_eq!(landing_start(&[], &[], None, 0, 10.0), None);
    }

    #[test]
    fn edges_scroll_faster_the_deeper_the_pointer() {
        let v = |pos| autoscroll_velocity(pos, 0.0, 200.0, 20.0, 100.0);
        assert_eq!(v(100.0), 0.0);
        assert_eq!(v(10.0), -50.0);
        assert_eq!(v(-30.0), -100.0);
        assert_eq!(v(190.0), 50.0);
        assert_eq!(v(400.0), 100.0);
        // Too short to have a middle: no scrolling.
        assert_eq!(autoscroll_velocity(5.0, 0.0, 30.0, 20.0, 100.0), 0.0);
    }

    #[test]
    fn resting_opens_once_after_the_delay() {
        let (d, fire) = dwell(None, Some(3), 1.0, 0.6);
        assert!(!fire);
        let (d, fire) = dwell(d, Some(3), 1.5, 0.6);
        assert!(!fire);
        let (d, fire) = dwell(d, Some(3), 1.6, 0.6);
        assert!(fire);
        let (d, fire) = dwell(d, Some(3), 3.0, 0.6);
        assert!(!fire && d.is_some_and(|d| d.fired));
        // Another target starts over; leaving forgets it.
        let (d, _) = dwell(d, Some(4), 3.0, 0.6);
        assert_eq!(d, Some(Dwell { key: 4, since: 3.0, fired: false }));
        assert_eq!(dwell(d, None, 3.1, 0.6), (None, false));
    }

    #[test]
    fn tweens_ease_out_to_their_target() {
        let tween = Tween { from: 0.0, to: 10.0, start: 0.0 };
        assert_eq!(tween_value(tween, 0.0, 0.15), 0.0);
        assert!(tween_value(tween, 0.075, 0.15) > 5.0, "ease-out is past halfway at half time");
        assert_eq!(tween_value(tween, 0.15, 0.15), 10.0);
        assert_eq!(tween_value(tween, 1.0, 0.15), 10.0);
        assert_eq!(tween_value(tween, 0.0, 0.0), 10.0);
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
    }
}
