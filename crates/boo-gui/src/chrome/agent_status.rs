//! A workspace's agent status in one mark: the glyph the title bar strip,
//! its overflow popover, the sidebar and the rail all draw.
//!
//! Five states, by urgency: Needs input, Error, Running, Done, Idle. A
//! group or a set of hidden workspaces shows its most urgent member. Only
//! Needs input and Error ask for the user (`attention`); Running and Idle
//! never badge anything.
//!
//! The glyphs sit in a 16 pt box: an idle ring, a spinning ring, a dot with
//! a halo that pulses twice when the state starts, a check and a cross.
//! Reduce Motion stops the spin and the halo.

use std::time::Duration;

use boo_core::agents::State;
use boo_plugin::style::Motion;
use eframe::egui::{self, pos2, vec2, Color32, Pos2, Shape, Stroke};

use super::Tokens;
use crate::workspaces::{AgentRow, WorkspaceInfo};

/// The glyph box.
pub const BOX: f32 = 16.0;
/// One turn of the running ring, in seconds.
const SPIN: f32 = 0.9;
/// How often the running ring moves. Each step draws the whole window, for
/// as long as an agent works, so it is no smoother than it has to be.
const SPIN_STEP: Duration = Duration::from_millis(50);
/// The same in a window without the keyboard.
const SPIN_STEP_AWAY: Duration = Duration::from_millis(100);
/// One halo pulse; it runs twice.
const HALO: f32 = 0.9;
const HALO_PULSES: f32 = 2.0;
/// How far the halo grows.
const HALO_SCALE: f32 = 2.4;

/// A workspace's agent status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Status {
    #[default]
    Idle,
    Running,
    NeedsInput,
    Done,
    Error,
}

impl Status {
    /// How much it wants a look: input 4, error 3, running 2, done 1, idle 0.
    pub const fn rank(self) -> u8 {
        match self {
            Status::NeedsInput => 4,
            Status::Error => 3,
            Status::Running => 2,
            Status::Done => 1,
            Status::Idle => 0,
        }
    }

    /// Whether it asks for the user: needs input or an error.
    pub const fn attention(self) -> bool {
        self.rank() >= 3
    }

    /// Whether the overflow button badges it: everything but running and idle.
    pub const fn badges(self) -> bool {
        matches!(self, Status::NeedsInput | Status::Error | Status::Done)
    }

    /// The word for it, as tooltips and lists show it.
    pub const fn word(self) -> &'static str {
        match self {
            Status::Idle => "Idle",
            Status::Running => "Running",
            Status::NeedsInput => "Needs input",
            Status::Done => "Done",
            Status::Error => "Error",
        }
    }

    /// Its colour.
    pub fn color(self, tokens: &Tokens) -> Color32 {
        match self {
            Status::Idle => tokens.text_muted,
            Status::Running => tokens.info,
            Status::NeedsInput => tokens.warning,
            Status::Done => tokens.success,
            Status::Error => tokens.error,
        }
    }

    pub const fn from_state(state: State) -> Self {
        match state {
            State::Working => Status::Running,
            State::NeedsInput => Status::NeedsInput,
            State::Done => Status::Done,
            State::Error => Status::Error,
        }
    }

    /// The most urgent of `all`, Idle when empty.
    pub fn most_urgent(all: impl IntoIterator<Item = Status>) -> Status {
        all.into_iter().max_by_key(|status| status.rank()).unwrap_or_default()
    }

    /// The status of a workspace: its most urgent agent.
    pub fn of(ws: &WorkspaceInfo, agents: &[AgentRow]) -> Status {
        Status::most_urgent(
            agents.iter().filter(|row| ws.tabs.contains(&row.tab)).map(|row| Status::from_state(row.state)),
        )
    }

    /// Every workspace's status, in order.
    pub fn each(workspaces: &[WorkspaceInfo], agents: &[AgentRow]) -> Vec<Status> {
        workspaces.iter().map(|ws| Status::of(ws, agents)).collect()
    }
}

/// When the glyph at `id` took its status: the halo and a spin phase start
/// there.
fn since(ctx: &egui::Context, id: egui::Id, status: Status, now: f64) -> f64 {
    let key = id.with("boo.agent_status.since");
    ctx.data_mut(|data| {
        let entry = data.get_temp_mut_or_insert_with(key, || (status, now));
        if entry.0 != status {
            *entry = (status, now);
        }
        entry.1
    })
}

/// Paints the glyph for `status` centred at `center`, `id` naming it
/// between frames. `idle` colours the idle ring (a workspace colour); the
/// muted text colour at half strength when `None`. Keeps repainting while
/// it moves.
pub fn paint(
    ctx: &egui::Context,
    painter: &egui::Painter,
    id: egui::Id,
    center: Pos2,
    status: Status,
    idle: Option<Color32>,
    tokens: &Tokens,
) {
    let now = ctx.input(|i| i.time);
    let reduced = Motion::reduced(ctx);
    let color = status.color(tokens);
    match status {
        Status::Idle => {
            let ink = idle.unwrap_or_else(|| tokens.text_muted.gamma_multiply(0.5));
            painter.circle_stroke(center, 3.5 - 0.75, Stroke::new(1.5, ink));
        }
        Status::Running => {
            paint_spinner(painter, center, 5.5 - 0.875, Stroke::new(1.75, color), color.gamma_multiply(0.25));
        }
        Status::NeedsInput => {
            painter.circle_filled(center, 4.0, color);
            let elapsed = (now - since(ctx, id, status, now)) as f32;
            if !reduced && elapsed < HALO * HALO_PULSES {
                let t = (elapsed / HALO).fract();
                let eased = 1.0 - (1.0 - t).powi(3);
                let radius = 4.0 * (1.0 + (HALO_SCALE - 1.0) * eased) - 0.75;
                painter.circle_stroke(center, radius, Stroke::new(1.5, color.gamma_multiply(0.8 * (1.0 - t))));
                ctx.request_repaint();
            }
        }
        Status::Done => {
            let stroke = Stroke::new(1.75, color);
            let points = vec![center + vec2(-3.5, 0.0), center + vec2(-1.0, 2.5), center + vec2(3.75, -2.5)];
            painter.add(Shape::line(points, stroke));
        }
        Status::Error => {
            let stroke = Stroke::new(1.75, color);
            let d = 5.0 / std::f32::consts::SQRT_2;
            painter.line_segment([center + vec2(-d, -d), center + vec2(d, d)], stroke);
            painter.line_segment([center + vec2(-d, d), center + vec2(d, -d)], stroke);
        }
    }
}

/// How far round the running ring is at `now`, 0 to 1. `now` wraps to one
/// turn before it narrows to `f32`: after days of uptime an `f32` of
/// seconds no longer holds a frame's step, and the ring stutters.
fn spin_turn(now: f64) -> f32 {
    ((now % SPIN as f64) / SPIN as f64) as f32
}

/// The running ring every working agent shows, in the strip and on a tab:
/// a quarter arc in `arc` turning once per [`SPIN`] on a `track` ring of
/// `radius`. Reduce Motion holds it still and stops asking for frames; a
/// turning one asks only while it is painted, so a hidden one costs nothing.
pub(crate) fn paint_spinner(painter: &egui::Painter, center: Pos2, radius: f32, arc: Stroke, track: Color32) {
    let ctx = painter.ctx();
    let reduced = Motion::reduced(ctx);
    let turn = if reduced { 0.0 } else { spin_turn(ctx.input(|i| i.time)) };
    painter.circle_stroke(center, radius, Stroke::new(arc.width, track));
    let start = turn * std::f32::consts::TAU - 3.0 * std::f32::consts::FRAC_PI_4;
    let points: Vec<Pos2> = (0..=12)
        .map(|step| {
            let angle = start + std::f32::consts::FRAC_PI_2 * step as f32 / 12.0;
            center + vec2(angle.cos(), angle.sin()) * radius
        })
        .collect();
    painter.add(Shape::line(points, arc));
    if !reduced {
        let step = if ctx.input(|i| i.focused) { SPIN_STEP } else { SPIN_STEP_AWAY };
        ctx.request_repaint_after(step);
    }
}

/// A small badge dot for `status` at `center`: `size` across, with a ring
/// of `backdrop` around it so it reads over whatever it sits on.
pub fn paint_badge(
    painter: &egui::Painter,
    center: Pos2,
    size: f32,
    status: Status,
    backdrop: Color32,
    tokens: &Tokens,
) {
    painter.circle_filled(center, size / 2.0 + 2.0, backdrop);
    painter.circle_filled(center, size / 2.0, status.color(tokens));
}

/// A chevron drawn as two strokes, `open` 0 (pointing right) to 1 (down).
pub fn paint_chevron(painter: &egui::Painter, center: Pos2, size: f32, open: f32, color: Color32) {
    let angle = open.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    let (sin, cos) = angle.sin_cos();
    let rotate = |x: f32, y: f32| center + vec2(x * cos - y * sin, x * sin + y * cos);
    let h = size * 0.25;
    let points = vec![rotate(-h / 2.0, -h), rotate(h / 2.0, 0.0), rotate(-h / 2.0, h)];
    painter.add(Shape::line(points, Stroke::new(1.75, color)));
}

/// The top-left of a `size` badge inset `inset` into the top-right corner
/// of `rect`, as its centre.
pub fn corner(rect: egui::Rect, size: f32, inset: f32) -> Pos2 {
    pos2(rect.right() - inset - size / 2.0, rect.top() + inset + size / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_urgent_wins_and_none_is_idle() {
        assert_eq!(Status::most_urgent([]), Status::Idle);
        assert_eq!(Status::most_urgent([Status::Done, Status::Running]), Status::Running);
        assert_eq!(Status::most_urgent([Status::Error, Status::NeedsInput, Status::Done]), Status::NeedsInput);
        assert_eq!(Status::most_urgent([Status::Done, Status::Error]), Status::Error);
    }

    #[test]
    fn only_input_error_and_done_badge_and_only_input_and_error_ask() {
        let all = [Status::Idle, Status::Running, Status::NeedsInput, Status::Done, Status::Error];
        let badges: Vec<bool> = all.iter().map(|s| s.badges()).collect();
        assert_eq!(badges, [false, false, true, true, true]);
        let asks: Vec<bool> = all.iter().map(|s| s.attention()).collect();
        assert_eq!(asks, [false, false, true, false, true]);
    }

    #[test]
    fn the_spin_keeps_its_step_after_weeks_of_uptime() {
        // Three weeks in, a 60 fps frame still moves the ring by its share
        // of a turn.
        let weeks = 3.0 * 7.0 * 86_400.0;
        let at = (weeks / SPIN as f64).floor() * SPIN as f64;
        let step = spin_turn(at + 1.0 / 60.0) - spin_turn(at);
        assert!((step - 1.0 / 60.0 / SPIN).abs() < 1e-4, "{step}");
    }
}
