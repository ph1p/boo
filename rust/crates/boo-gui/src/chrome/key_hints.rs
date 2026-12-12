//! Key hints: hold Cmd (Ctrl elsewhere) alone for a moment and small badges
//! show the shortcut of the controls under them.
//!
//! Controls register a `(rect, label)` slot while they draw ([`register`]);
//! the [`KeyHints`] overlay runs after them, drains the frame's slots and
//! paints one badge per slot once the modifier has been held long enough.
//! Labels come from the real keymap (`app_commands`), never from here.

use boo_core::PaneDirection;
use boo_plugin::menu::shortcut_label;
use boo_plugin::style::{Motion, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Color32, Event, Modifiers, Rect};

use super::{ChromeAction, Cx, Part, Slot};
use crate::keys::Action;
use crate::plugin_host::PluginHost;

/// How long the modifier is held, alone, before the badges show.
const HOLD: f64 = 0.3;
/// The height every badge in the chrome shares: these hints, a tab's
/// profile and crew badges, a group's count and a shortcut chip. One
/// height and `Radius::SM` make them read as one kind of thing.
pub(crate) const BADGE_HEIGHT: f32 = 16.0;

/// Where a badge sits relative to its slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Centered on the slot.
    Center,
    /// Centered along the slot's bottom edge, just inside it.
    Bottom,
    /// At the slot's right end, centered vertically.
    End,
}

/// One control's badge for this frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub rect: Rect,
    pub label: String,
    pub place: Place,
}

/// The hints registered in one frame.
#[derive(Clone, Default)]
struct Frame {
    number: u64,
    hints: Vec<Hint>,
}

impl Frame {
    /// Adds `hint`, dropping what an earlier frame left behind.
    fn push(&mut self, number: u64, hint: Hint) {
        if self.number != number {
            self.number = number;
            self.hints.clear();
        }
        self.hints.push(hint);
    }

    /// The hints of frame `number`; empty when they are older.
    fn take(&mut self, number: u64) -> Vec<Hint> {
        let hints = std::mem::take(&mut self.hints);
        if self.number == number {
            hints
        } else {
            Vec::new()
        }
    }
}

fn frame_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("boo.key_hints.frame").with(ctx.viewport_id())
}

/// Registers a badge for this frame. Cheap: nothing is drawn here.
pub fn register(ctx: &egui::Context, rect: Rect, label: String, place: Place) {
    if label.is_empty() {
        return;
    }
    let number = ctx.cumulative_frame_nr();
    // Outside the closure: `data_mut` holds the context lock, and reading
    // the viewport id under it deadlocks.
    let id = frame_id(ctx);
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Frame>(id).push(number, Hint { rect, label, place }));
}

/// Registers a badge with `action`'s shortcut; nothing when it has none.
pub fn register_action(ctx: &egui::Context, rect: Rect, action: Action, mac: bool, place: Place) {
    if let Some(label) = action_label(action, mac) {
        register(ctx, rect, label, place);
    }
}

/// `action`'s shortcut as shown to the user (`⌘T`, `Ctrl+T`), if it has one.
/// With smart number keys a tab or workspace digit shows the chord that
/// reaches it at the live level.
pub fn action_label(action: Action, mac: bool) -> Option<String> {
    let action =
        if crate::keymap::keymap_for(mac).smart_digits() { crate::digits::label_action(action) } else { action };
    let spec = crate::keymap::spec_for(action, mac)?;
    (!spec.is_empty()).then(|| shortcut_label(&spec, mac))
}

/// The digit that selects tab `index` of `count` (`SelectTab`): 1-8 by
/// position, 9 for the last tab.
pub fn tab_digit(index: usize, count: usize) -> Option<u8> {
    if index >= count {
        return None;
    }
    if index + 1 == count && count >= 9 {
        Some(9)
    } else if index < 8 {
        Some(index as u8 + 1)
    } else {
        None
    }
}

/// Registers the selecting shortcut on the tab at `place` of the `count`
/// tabs the bar shows (helpers take no place).
pub fn register_tab(ctx: &egui::Context, rect: Rect, place: usize, count: usize, mac: bool) {
    if let Some(digit) = tab_digit(place, count) {
        register_action(ctx, rect, Action::SelectTab(digit), mac, Place::Bottom);
    }
}

/// Whether the shortcut modifier is down with nothing else.
pub fn command_alone(mods: Modifiers, mac: bool) -> bool {
    let held = if mac { mods.mac_cmd && !mods.ctrl } else { mods.ctrl && !mods.mac_cmd };
    held && !mods.shift && !mods.alt
}

/// Whether `key` is itself a modifier. egui 0.38 reports the modifier keys as
/// `Event::Key` presses too, so pressing Cmd would otherwise count as "a key
/// went down meanwhile" and block the hint for the whole hold.
pub fn is_modifier_key(key: egui::Key) -> bool {
    use egui::Key::*;
    matches!(key, ShiftLeft | ShiftRight | ControlLeft | ControlRight | AltLeft | AltRight | SuperLeft | SuperRight)
}

/// Times the hold: the badges show once the modifier has been down alone
/// for [`HOLD`], and not at all if a key went down meanwhile (a shortcut
/// being typed) until the modifier is released.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hold {
    since: Option<f64>,
    blocked: bool,
}

impl Hold {
    /// Feeds one frame; `true` when the badges should show.
    pub fn update(&mut self, now: f64, alone: bool, key_pressed: bool) -> bool {
        if !alone {
            *self = Hold::default();
            return false;
        }
        if key_pressed {
            self.blocked = true;
        }
        if self.blocked {
            return false;
        }
        let since = *self.since.get_or_insert(now);
        now - since >= HOLD
    }

    /// Seconds left until the badges show, while the hold is timing.
    pub fn remaining(&self, now: f64) -> Option<f64> {
        let since = self.since?;
        (!self.blocked && now - since < HOLD).then_some(HOLD - (now - since))
    }
}

/// The focus keys on the edges of the focused pane that have a neighbour.
pub fn focus_edges(focused: Rect, others: &[Rect]) -> Vec<(PaneDirection, Rect)> {
    let overlap = |a: (f32, f32), b: (f32, f32)| a.1.min(b.1) - a.0.max(b.0) > 1.0;
    let rows = (focused.top(), focused.bottom());
    let cols = (focused.left(), focused.right());
    let has = |dir: PaneDirection| {
        others.iter().any(|o| match dir {
            PaneDirection::Left => o.right() <= focused.left() + 1.0 && overlap(rows, (o.top(), o.bottom())),
            PaneDirection::Right => o.left() >= focused.right() - 1.0 && overlap(rows, (o.top(), o.bottom())),
            PaneDirection::Up => o.bottom() <= focused.top() + 1.0 && overlap(cols, (o.left(), o.right())),
            PaneDirection::Down => o.top() >= focused.bottom() - 1.0 && overlap(cols, (o.left(), o.right())),
        })
    };
    let c = focused.center();
    let inset = BADGE_HEIGHT;
    [
        (PaneDirection::Left, pos2(focused.left() + inset, c.y)),
        (PaneDirection::Right, pos2(focused.right() - inset, c.y)),
        (PaneDirection::Up, pos2(c.x, focused.top() + inset)),
        (PaneDirection::Down, pos2(c.x, focused.bottom() - inset)),
    ]
    .into_iter()
    .filter(|(dir, _)| has(*dir))
    .map(|(dir, at)| (dir, Rect::from_center_size(at, egui::Vec2::ZERO)))
    .collect()
}

/// The overlay that paints the badges.
#[derive(Default)]
pub struct KeyHints;

impl Part for KeyHints {
    fn id(&self) -> &'static str {
        "key_hints"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let ctx = ui.ctx().clone();
        let number = ctx.cumulative_frame_nr();
        // Outside the closure: `data_mut` holds the context lock (see `register`).
        let id = frame_id(&ctx);
        let mut hints = ctx.data_mut(|d| d.get_temp_mut_or_default::<Frame>(id).take(number));
        let (now, mods, key) = ctx.input(|i| {
            let key =
                i.events.iter().any(|e| matches!(e, Event::Key { pressed: true, key, .. } if !is_modifier_key(*key)));
            (i.time, i.modifiers, key)
        });
        let state_id = egui::Id::unique("boo.key_hints.hold").with(ctx.viewport_id());
        let mut hold: Hold = ctx.data(|d| d.get_temp(state_id)).unwrap_or_default();
        let show = hold.update(now, command_alone(mods, cx.model.mac), key);
        if let Some(left) = hold.remaining(now) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
        ctx.data_mut(|d| d.insert_temp(state_id, hold));

        let fade = ctx.animate_bool_with_time(state_id.with("fade"), show, Motion::secs(&ctx, Motion::HOVER));
        if fade <= 0.0 {
            return Vec::new();
        }
        // The focused pane's own focus keys, on its edges.
        if let Some(area) = cx.model.focused_area() {
            let others: Vec<Rect> = cx.model.panes.iter().filter(|a| a.pane != area.pane).map(|a| a.body).collect();
            for (dir, at) in focus_edges(area.body, &others) {
                if let Some(label) = action_label(Action::Focus(dir), cx.model.mac) {
                    hints.push(Hint { rect: at, label, place: Place::Center });
                }
            }
        }
        paint(&ctx, rect, &hints, fade, cx);
        Vec::new()
    }
}

/// One pill per hint, on the foreground layer.
fn paint(ctx: &egui::Context, screen: Rect, hints: &[Hint], fade: f32, cx: &Cx) {
    let tokens = cx.tokens;
    let painter =
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.key_hints.paint")));
    let font = Type::CaptionStrong.font();
    let shadow_color = ctx.global_style().visuals.popup_shadow.color.gamma_multiply(fade);
    for hint in hints {
        let galley = painter.layout_no_wrap(hint.label.clone(), font.clone(), tokens.text.gamma_multiply(fade));
        let size = vec2(galley.size().x + 2.0 * Space::SM, BADGE_HEIGHT);
        let center = match hint.place {
            Place::Center => hint.rect.center(),
            Place::Bottom => pos2(hint.rect.center().x, hint.rect.bottom() - BADGE_HEIGHT / 2.0 - Space::XXS),
            Place::End => pos2(hint.rect.right() - size.x / 2.0 - Space::SM, hint.rect.center().y),
        };
        let mut badge = Rect::from_center_size(center, size);
        // Keep it on screen.
        let inside = screen.shrink(Space::XXS);
        if inside.width() >= size.x && inside.height() >= size.y {
            let dx = (inside.left() - badge.left()).max(0.0) + (inside.right() - badge.right()).min(0.0);
            let dy = (inside.top() - badge.top()).max(0.0) + (inside.bottom() - badge.bottom()).min(0.0);
            badge = badge.translate(vec2(dx, dy));
        }
        let shadow = egui::epaint::Shadow { offset: [0, 1], blur: 4, spread: 0, color: shadow_color };
        painter.add(shadow.as_shape(badge, Radius::SM));
        let fill: Color32 = tokens.floating.gamma_multiply(fade);
        painter.rect_filled(badge, Radius::SM, fill);
        painter.rect_stroke(
            badge,
            Radius::SM,
            egui::Stroke::new(Size::HAIRLINE, tokens.border.gamma_multiply(fade)),
            egui::StrokeKind::Inside,
        );
        let at =
            pos2(badge.left() + Space::SM, super::text::cap_top(&galley, Type::CaptionStrong.size(), badge.center().y));
        painter.galley(at, galley, tokens.text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    }

    #[test]
    fn tabs_one_to_eight_by_position_and_nine_is_last() {
        assert_eq!(tab_digit(0, 3), Some(1));
        assert_eq!(tab_digit(2, 3), Some(3));
        assert_eq!(tab_digit(3, 3), None);
        assert_eq!(tab_digit(7, 12), Some(8));
        assert_eq!(tab_digit(8, 12), None);
        assert_eq!(tab_digit(11, 12), Some(9));
        assert_eq!(tab_digit(8, 9), Some(9));
    }

    #[test]
    fn hold_waits_then_shows_and_a_key_blocks_until_release() {
        let mut hold = Hold::default();
        assert!(!hold.update(1.0, true, false));
        assert!(!hold.update(1.2, true, false));
        assert!(hold.update(1.31, true, false));
        assert!(!hold.update(1.4, false, false));
        // A key while held blocks, even after the delay.
        assert!(!hold.update(2.0, true, false));
        assert!(!hold.update(2.1, true, true));
        assert!(!hold.update(3.0, true, false));
        // Releasing starts over.
        assert!(!hold.update(3.1, false, false));
        assert!(!hold.update(4.0, true, false));
        assert!(hold.update(4.4, true, false));
    }

    #[test]
    fn modifier_keys_do_not_block_the_hold() {
        assert!(is_modifier_key(egui::Key::SuperLeft));
        assert!(is_modifier_key(egui::Key::ControlRight));
        assert!(!is_modifier_key(egui::Key::T));
    }

    #[test]
    fn remaining_counts_down_only_while_timing() {
        let mut hold = Hold::default();
        assert_eq!(hold.remaining(0.0), None);
        hold.update(1.0, true, false);
        let left = hold.remaining(1.1).unwrap();
        assert!((left - 0.2).abs() < 1e-9);
        hold.update(1.5, true, false);
        assert_eq!(hold.remaining(1.5), None);
    }

    #[test]
    fn command_alone_needs_just_the_platform_modifier() {
        let cmd = Modifiers { command: true, mac_cmd: true, ..Modifiers::NONE };
        let ctrl = Modifiers { command: true, ctrl: true, ..Modifiers::NONE };
        assert!(command_alone(cmd, true));
        assert!(!command_alone(cmd, false));
        assert!(command_alone(ctrl, false));
        assert!(!command_alone(ctrl, true));
        assert!(!command_alone(Modifiers { shift: true, ..cmd }, true));
        assert!(!command_alone(Modifiers { alt: true, ..ctrl }, false));
        assert!(!command_alone(Modifiers::NONE, true));
    }

    #[test]
    fn frames_drop_stale_hints() {
        let hint = |label: &str| Hint { rect: Rect::ZERO, label: label.into(), place: Place::Center };
        let mut frame = Frame::default();
        frame.push(1, hint("a"));
        frame.push(1, hint("b"));
        frame.push(2, hint("c"));
        assert_eq!(frame.take(2), vec![hint("c")]);
        frame.push(3, hint("d"));
        assert!(frame.take(4).is_empty());
    }

    #[test]
    fn labels_come_from_the_keymap() {
        assert_eq!(action_label(Action::NewTab, false).as_deref(), Some("Ctrl+Shift+T"));
        assert!(action_label(Action::Focus(PaneDirection::Left), true).is_some());
        assert_eq!(action_label(Action::CycleWorkspaces { back: false }, false).as_deref(), Some("Ctrl+Tab"));
    }

    #[test]
    fn focus_hints_sit_only_on_edges_with_a_neighbour() {
        let focused = rect(0.0, 0.0, 100.0, 100.0);
        let right = rect(104.0, 0.0, 100.0, 100.0);
        let below_right = rect(104.0, 104.0, 100.0, 100.0);
        let edges = focus_edges(focused, &[right, below_right]);
        let dirs: Vec<PaneDirection> = edges.iter().map(|(d, _)| *d).collect();
        assert_eq!(dirs, vec![PaneDirection::Right]);
        let edges = focus_edges(right, &[focused, below_right]);
        let dirs: Vec<PaneDirection> = edges.iter().map(|(d, _)| *d).collect();
        assert_eq!(dirs, vec![PaneDirection::Left, PaneDirection::Down]);
        assert!(focus_edges(focused, &[]).is_empty());
    }
}
