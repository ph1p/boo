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
pub const THRESHOLD: f32 = 4.0;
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
    /// Cancelled: the ghost slides from `from` back to its source.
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
pub fn ghost_rect(pointer: Pos2, grab: Vec2, size: Vec2) -> Rect {
    Rect::from_min_size(pointer - grab, size)
}

/// Cubic ease-out of `t` in 0..=1.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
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

/// No motion: the host turned egui's animations off.
pub fn reduce_motion(ctx: &egui::Context) -> bool {
    ctx.global_style().animation_time <= 0.0
}

/// Eases the value kept under `id` toward `target` over [`Motion::SLIDE`];
/// a new value starts from 0. Snaps when motion is reduced.
pub fn animate(ctx: &egui::Context, id: egui::Id, target: f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let duration = if reduce_motion(ctx) { 0.0 } else { Motion::SLIDE };
    let (value, moving) = ctx.data_mut(|data| {
        let tween = data.get_temp_mut_or_insert_with(id, || Tween { from: 0.0, to: 0.0, start: now });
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
    /// Tells this drag's animations from the previous one's.
    nonce: u64,
}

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

    fn session(&self, ctx: &egui::Context) -> Option<Session<P>> {
        ctx.data(|data| data.get_temp::<Option<Session<P>>>(self.id)).flatten()
    }

    fn store(&self, ctx: &egui::Context, session: Option<Session<P>>) {
        ctx.data_mut(|data| data.insert_temp(self.id, session));
    }

    /// Arms a drag of `payload` when `response` (its item) was pressed this
    /// frame with the primary button. It starts past [`THRESHOLD`].
    pub fn arm(&self, response: &egui::Response, payload: P) {
        let ctx = &response.ctx;
        let pressed = ctx.input(|i| i.pointer.primary_pressed());
        if !pressed || !response.is_pointer_button_down_on() || self.session(ctx).is_some() {
            return;
        }
        let Some(press) = ctx.input(|i| i.pointer.press_origin()) else { return };
        let nonce = ctx.cumulative_pass_nr();
        let source = response.rect;
        self.store(
            ctx,
            Some(Session { payload, press, grab: press - source.min, source, phase: Phase::Pressed, nonce }),
        );
    }

    /// The payload while it drags or slides back.
    pub fn dragged(&self, ctx: &egui::Context) -> Option<P> {
        self.session(ctx).filter(|s| s.phase != Phase::Pressed).map(|s| s.payload)
    }

    /// The payload while it drags (not while it slides back).
    pub fn dragging(&self, ctx: &egui::Context) -> Option<P> {
        self.session(ctx).filter(|s| s.phase == Phase::Dragging).map(|s| s.payload)
    }

    /// Whether the drag slides back after a cancel.
    pub fn returning(&self, ctx: &egui::Context) -> bool {
        self.session(ctx).is_some_and(|s| matches!(s.phase, Phase::Returning { .. }))
    }

    /// A key for this drag's animations: it changes with every drag.
    pub fn anim_id(&self, ctx: &egui::Context, item: impl std::hash::Hash + std::fmt::Debug) -> Option<egui::Id> {
        self.session(ctx).filter(|s| s.phase != Phase::Pressed).map(|s| self.id.with((s.nonce, item)))
    }

    /// Advances the drag a frame. Call once a frame, after every target drew.
    pub fn update(&self, ctx: &egui::Context) -> Step<P> {
        let Some(mut session) = self.session(ctx) else { return Step::Idle };
        let escape = session.phase != Phase::Pressed && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if escape {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        }
        let input = ctx.input(|i| Pointer {
            pos: i.pointer.latest_pos(),
            down: i.pointer.primary_down(),
            escape: escape || (session.phase == Phase::Pressed && i.key_pressed(egui::Key::Escape)),
            time: i.time,
        });
        let settle = if reduce_motion(ctx) { 0.0 } else { Motion::SLIDE as f64 };
        let ghost_at = |pointer: Pos2| ghost_rect(pointer, session.grab, session.source.size());
        let step = match advance(session.phase, session.press, input, settle) {
            Transition::End => {
                self.store(ctx, None);
                return Step::Idle;
            }
            Transition::Drop => {
                self.store(ctx, None);
                let pointer = input.pos.unwrap_or(session.press);
                return Step::Dropped { payload: session.payload, pointer };
            }
            Transition::Cancel => {
                let from = ghost_at(input.pos.unwrap_or(session.press)).min;
                session.phase = Phase::Returning { since: input.time, from };
                Step::Returning { payload: session.payload.clone(), ghost: ghost_at(from + session.grab) }
            }
            Transition::Stay(Phase::Pressed) => {
                session.phase = Phase::Pressed;
                self.store(ctx, Some(session));
                return Step::Idle;
            }
            Transition::Stay(Phase::Dragging) => {
                session.phase = Phase::Dragging;
                let pointer = input.pos.unwrap_or(session.press);
                Step::Dragging { payload: session.payload.clone(), pointer, ghost: ghost_at(pointer) }
            }
            Transition::Stay(phase @ Phase::Returning { since, from }) => {
                session.phase = phase;
                let t = if settle <= 0.0 { 1.0 } else { ((input.time - since) / settle) as f32 };
                let min = from.lerp(session.source.min, ease_out(t));
                Step::Returning {
                    payload: session.payload.clone(),
                    ghost: Rect::from_min_size(min, session.source.size()),
                }
            }
        };
        self.store(ctx, Some(session));
        mark_active(ctx);
        ctx.request_repaint();
        step
    }
}

fn active_id() -> egui::Id {
    egui::Id::unique("boo.drag.active")
}

/// Notes that a drag runs this frame.
fn mark_active(ctx: &egui::Context) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|data| data.insert_temp(active_id(), pass));
}

/// Whether any drag ran this frame or the last one: the keyboard belongs to
/// it (Escape cancels it instead of reaching a terminal).
pub fn any_active(ctx: &egui::Context) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|data| data.get_temp::<u64>(active_id())).is_some_and(|at| at + 1 >= pass)
}

/// Paints a ghost at `rect` above everything: the soft shadow, then
/// `content` at [`GHOST_OPACITY`]. A ghost that leaves its window is not
/// clipped by it: it moves into a borderless, click-through window of its
/// own that follows it across the screen.
pub fn paint_ghost(
    ctx: &egui::Context,
    layer: &'static str,
    rect: Rect,
    radius: f32,
    content: impl FnOnce(&egui::Painter),
) {
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique(("boo.drag.ghost", layer)));
    let window = ctx.input(|i| i.viewport().inner_rect);
    match window.filter(|_| !ctx.content_rect().contains_rect(rect)) {
        Some(window) => float_ghost(ctx, layer, rect, radius, window.min.to_vec2(), content),
        None => ghost_shape(ctx, &ctx.layer_painter(layer), rect, radius, content),
    }
}

/// The shadow and the content, on `painter`.
fn ghost_shape(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    content: impl FnOnce(&egui::Painter),
) {
    let mut painter = painter.clone();
    let color = ctx.global_style().visuals.popup_shadow.color;
    let shadow = egui::epaint::Shadow { offset: [0, 2], blur: 10, spread: 0, color };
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
    origin: Vec2,
    content: impl FnOnce(&egui::Painter),
) {
    let area = rect.expand(GHOST_MARGIN);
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
        ctx.set_transform_layer(layer, egui::emath::TSTransform::from_translation(-area.min.to_vec2()));
        let painter = egui::Painter::new(ctx.clone(), layer, area);
        if let Some(content) = content.take() {
            ghost_shape(ctx, &painter, rect, radius, content);
        }
    });
}

/// What the workspace at `index`, released at `pointer` (in this window's
/// points) outside this window, does: over another window it moves there,
/// over none it opens as a window of its own, the window's size with its
/// top-left at the pointer. None inside this window.
pub fn drop_outside(ctx: &egui::Context, pointer: Pos2, index: usize) -> Option<ChromeAction> {
    if ctx.content_rect().contains(pointer) {
        return None;
    }
    let own = ctx.viewport_id();
    let (window, under) = ctx.input(|i| {
        let window = i.viewport().inner_rect?;
        let at = window.min + pointer.to_vec2();
        let under = i
            .raw
            .viewports
            .iter()
            .filter(|(id, _)| **id != ghost_viewport() && **id != own)
            .find(|(_, info)| info.outer_rect.is_some_and(|rect| rect.contains(at)))
            .map(|(id, _)| *id);
        Some((Rect::from_min_size(at, window.size()), under))
    })?;
    Some(match under {
        Some(viewport) => ChromeAction::MoveWorkspaceToWindow { index, viewport },
        None => ChromeAction::DetachWorkspace { index, frame: window },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    fn input(pos: Pos2, down: bool) -> Pointer {
        Pointer { pos: Some(pos), down, escape: false, time: 1.0 }
    }

    #[test]
    fn a_press_drags_only_past_four_points() {
        let press = pos2(10.0, 10.0);
        assert_eq!(
            advance(Phase::Pressed, press, input(pos2(13.0, 10.0), true), 0.15),
            Transition::Stay(Phase::Pressed)
        );
        assert_eq!(
            advance(Phase::Pressed, press, input(pos2(13.0, 13.0), true), 0.15),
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
