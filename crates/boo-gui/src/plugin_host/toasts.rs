//! Toasts: short notices in a pill at the window's bottom center, above the
//! status bar.
//!
//! Each shows its kind's icon on a tinted badge, a rim of its kind's color,
//! and wraps long text. Several stack as a deck: the newest in front, two
//! older ones peek out behind it, and the deck fans out into a column while
//! the pointer is over it. They count down while the pointer is off the
//! deck. A click on a toast dismisses it; its button, if any, runs its
//! action. The same notice again restarts the one on screen with a count
//! instead of stacking a copy. They fade and rise in and out, unless motion
//! is reduced.

use std::sync::Arc;
use std::time::{Duration, Instant};

use boo_plugin::style::{paint_icon, Icon, IconSize, Motion, Size, Space, Type};
use boo_plugin::{Theme, ToastKind};
use eframe::egui::text::LayoutJob;
use eframe::egui::{self, pos2, vec2, Color32, Galley, Sense, Stroke, StrokeKind};

use super::PluginHost;
use crate::keys::Action;

/// How long a toast stays up.
const TOAST_TIME: Duration = Duration::from_millis(4000);
/// How long an error, or a toast with a button, stays up: time to read it
/// or reach the button.
const LONG_TOAST_TIME: Duration = Duration::from_millis(7000);
/// The most toasts kept; the oldest leaves for a new one.
const MAX_TOASTS: usize = 4;
/// The widest a toast grows before its text wraps.
const MAX_WIDTH: f32 = 460.0;
/// The narrowest toast.
const MIN_WIDTH: f32 = 160.0;
/// The kind badge's diameter.
const BADGE: f32 = Size::CONTROL_SM;
/// The inset around the badge and the button, the same on every side, so
/// they sit concentric in the pill's round ends.
const INSET: f32 = Space::SM;
/// The pill's corner: half a one-line toast's height. Taller toasts keep it.
const CORNER: f32 = BADGE / 2.0 + INSET;
/// The text's margin at the pill's right end, without a button.
const PAD_END: f32 = Space::XL;
/// Between the badge and the text.
const TEXT_GAP: f32 = Space::MD;
/// Between the text and the button, and between fanned-out toasts.
const GAP: f32 = Space::SM;
/// The button's label inset.
const ACTION_PAD: f32 = Space::MD;
/// How far a toast rises as it comes, and sinks as it goes.
const RISE: f32 = Space::MD;
/// Above the status bar.
const MARGIN: f32 = Space::XL;
/// How far each toast behind the front one peeks out above it.
const PEEK: f32 = Space::SM;
/// How many toasts peek out behind the front one.
const MAX_PEEK: f32 = 2.0;
/// How much narrower each toast behind is than the one before it.
const SHRINK: f32 = 0.05;
/// How opaque the kind's tint is on the badge, and its share in the rim.
const BADGE_TINT: f32 = 0.18;
const RIM_TINT: f32 = 0.4;
/// How far a dark fill moves toward the text color, and any toward its
/// kind's.
const FILL_LIFT: f32 = 0.06;
const FILL_TINT: f32 = 0.05;

/// A toast: its text, kind, and the app action its button runs.
#[derive(Debug)]
pub(super) struct Toast {
    text: String,
    kind: ToastKind,
    action: Option<(String, Action)>,
}

impl Toast {
    pub(super) fn new(text: &str, kind: ToastKind) -> Self {
        Self { text: text.to_string(), kind, action: None }
    }

    fn lifetime(&self) -> Duration {
        if self.action.is_some() || self.kind == ToastKind::Error {
            LONG_TOAST_TIME
        } else {
            TOAST_TIME
        }
    }

    /// Whether `other` says the same, so it restarts this one.
    fn repeats(&self, other: &Toast) -> bool {
        self.action.is_none() && other.action.is_none() && self.kind == other.kind && self.text == other.text
    }
}

/// A toast on screen.
#[derive(Debug)]
pub(super) struct LiveToast {
    toast: Toast,
    /// How often it came in a row.
    count: u32,
    /// When it appeared.
    born: Instant,
    /// How long it has counted down: time under the pointer does not count.
    shown: Duration,
    /// When `shown` was last brought up to date.
    ticked: Instant,
    /// When it started to leave.
    leaving: Option<Instant>,
    /// Whether the pointer was over the deck last frame.
    hovered: bool,
}

impl LiveToast {
    fn new(toast: Toast, now: Instant) -> Self {
        Self { toast, count: 1, born: now, shown: Duration::ZERO, ticked: now, leaving: None, hovered: false }
    }

    /// How far it is on screen, 0 (gone) to 1 (in place), eased.
    fn presence(&self, now: Instant, fade: f32) -> f32 {
        if fade <= 0.0 {
            return 1.0;
        }
        let come = (now.duration_since(self.born).as_secs_f32() / fade).min(1.0);
        let go = self.leaving.map_or(1.0, |at| 1.0 - (now.duration_since(at).as_secs_f32() / fade).min(1.0));
        Motion::ease_out(come.min(go))
    }
}

/// A kind's icon and color.
fn look(kind: ToastKind, theme: &Theme) -> (Icon, Color32) {
    match kind {
        ToastKind::Info => (Icon::Info, theme.accent),
        ToastKind::Success => (Icon::CircleCheck, theme.success),
        ToastKind::Warning => (Icon::TriangleAlert, theme.warning),
        ToastKind::Error => (Icon::CircleX, theme.error),
    }
}

/// What a click on a toast asked for.
enum Clicked {
    Close(usize),
    Action(usize, Action),
}

/// Where a toast sits in the deck, `open` of the way from stacked (0) to
/// fanned out (1).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Slot {
    width: f32,
    height: f32,
    /// From the deck's bottom up to the toast's bottom.
    lift: f32,
    /// How opaque its text, badge and button are: a toast behind shows
    /// only its edge.
    content: f32,
    /// How opaque the whole toast is: past the peeking ones, the deck hides.
    alpha: f32,
}

impl Slot {
    /// `depth` counts the toasts in front of this one, each by how far it
    /// is on screen; `own` is its own size, `front` the front toast's;
    /// `column` its lift once fanned out.
    fn place(depth: f32, own: egui::Vec2, front: egui::Vec2, column: f32, open: f32) -> Self {
        let behind = depth.min(1.0);
        let peek = depth.min(MAX_PEEK);
        // Stacked, a toast behind takes the front one's height, so only a
        // strip of its top peeks out, and narrows with its depth.
        let stacked_height = egui::lerp(own.y..=front.y, behind);
        let stacked_width = egui::lerp(own.x..=front.x * (1.0 - SHRINK * peek), behind);
        let hidden = (MAX_PEEK + 1.0 - depth).clamp(0.0, 1.0);
        Self {
            width: egui::lerp(stacked_width..=own.x, open),
            height: egui::lerp(stacked_height..=own.y, open),
            lift: egui::lerp(PEEK * peek..=column, open),
            content: egui::lerp((1.0 - behind)..=1.0, open),
            alpha: egui::lerp(hidden..=1.0, open),
        }
    }
}

impl PluginHost {
    /// Shows `text` in a toast, like a plugin's.
    pub fn toast(&mut self, text: &str) {
        self.toast_kind(text, ToastKind::Info);
    }

    /// Shows `text` in a toast of `kind`.
    pub fn toast_kind(&mut self, text: &str, kind: ToastKind) {
        self.requests.toasts.push(Toast::new(text, kind));
    }

    /// Shows `text` in a toast with a button `label` that runs the app
    /// action `action`, as Undo after a close.
    pub fn toast_with_action(&mut self, text: &str, label: &str, action: Action) {
        self.toast_kind_with_action(text, ToastKind::Info, label, action);
    }

    /// [`Self::toast_with_action`] of `kind`.
    pub fn toast_kind_with_action(&mut self, text: &str, kind: ToastKind, label: &str, action: Action) {
        let toast = Toast { action: Some((label.to_string(), action)), ..Toast::new(text, kind) };
        self.requests.toasts.push(toast);
    }

    /// Takes the toasts asked for, counts the shown ones down and draws
    /// them as a deck at the bottom center, newest in front.
    pub(super) fn show_toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let fade = Motion::secs(ctx, Motion::SLIDE);
        for toast in self.requests.toasts.drain(..) {
            match self.toasts.last_mut() {
                Some(last) if last.leaving.is_none() && last.toast.repeats(&toast) => {
                    last.count += 1;
                    last.shown = Duration::ZERO;
                }
                _ => self.toasts.push(LiveToast::new(toast, now)),
            }
        }
        let staying = self.toasts.iter().filter(|live| live.leaving.is_none()).count();
        let extra = staying.saturating_sub(MAX_TOASTS);
        for live in self.toasts.iter_mut().filter(|live| live.leaving.is_none()).take(extra) {
            live.leaving = Some(now);
        }
        for live in &mut self.toasts {
            if live.leaving.is_none() && !live.hovered {
                live.shown += now.duration_since(live.ticked);
            }
            live.ticked = now;
            if live.leaving.is_none() && live.shown >= live.toast.lifetime() {
                live.leaving = Some(now);
            }
        }
        let gone = Duration::from_secs_f32(fade);
        self.toasts.retain(|live| live.leaving.is_none_or(|at| now.duration_since(at) < gone));
        if self.toasts.is_empty() {
            return;
        }
        // The fades move every frame, and the countdown needs a frame to
        // end on; a deck under the pointer waits for the pointer.
        if self.toasts.iter().any(|live| !live.hovered || live.leaving.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        let theme = &self.theme;
        let toasts = &mut self.toasts;
        let mut clicked = None;
        let deck_id = egui::Id::unique("plugin-toasts");
        egui::Area::new(deck_id)
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -(super::STATUS_BAR_HEIGHT + MARGIN)))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                let cards: Vec<Card> = toasts.iter().map(|live| Card::layout(ui.painter(), theme, live)).collect();
                let presence: Vec<f32> = toasts.iter().map(|live| live.presence(now, fade)).collect();
                let hovered = toasts.iter().any(|live| live.hovered);
                let staying = toasts.iter().filter(|live| live.leaving.is_none()).count();
                let open = Motion::ease(ctx, deck_id.with("open"), f32::from(hovered && staying > 1), Motion::FOLD);
                // The front: the newest that stays, else the newest.
                let front = toasts.iter().rposition(|live| live.leaving.is_none()).unwrap_or(toasts.len() - 1);
                let front_size = cards[front].size();

                // Walk from the front back: each toast's depth and its lift
                // in the column grow by the ones in front, as far as each
                // is on screen, so the others slide instead of jumping.
                let mut slots = vec![None; toasts.len()];
                let (mut depth, mut column) = (0.0, 0.0);
                for index in (0..toasts.len()).rev() {
                    let own = cards[index].size();
                    slots[index] = Some(Slot::place(depth, own, front_size, column, open));
                    depth += presence[index];
                    column += (own.y + GAP) * presence[index];
                }
                let slots: Vec<Slot> = slots.into_iter().flatten().collect();
                let width = slots.iter().map(|slot| slot.width).fold(MIN_WIDTH, f32::max);
                let height = slots.iter().map(|slot| slot.lift + slot.height).fold(0.0, f32::max);
                let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());

                // Back to front: the front paints over the rest and takes
                // the clicks where they overlap.
                let mut over = false;
                for (index, live) in toasts.iter().enumerate() {
                    let slot = slots[index];
                    let rect = egui::Rect::from_min_size(
                        pos2(area.center().x - slot.width / 2.0, area.bottom() - slot.lift - slot.height),
                        vec2(slot.width, slot.height),
                    );
                    // A gap's width around each keeps the pointer on the
                    // deck between fanned-out toasts.
                    over |= live.leaving.is_none() && ui.rect_contains_pointer(rect.expand(GAP));
                    let live_click = index == front || open > 0.5;
                    let shown = Shown { rect, presence: presence[index], slot, clickable: live_click };
                    if let Some(click) = cards[index].show(ui, theme, live, shown, index) {
                        clicked = Some(click);
                    }
                }
                for live in toasts.iter_mut() {
                    live.hovered = over && live.leaving.is_none();
                }
            });
        match clicked {
            Some(Clicked::Close(index)) => self.toasts[index].leaving = Some(now),
            Some(Clicked::Action(index, action)) => {
                self.toasts[index].leaving = Some(now);
                self.requests.app_actions.push(action);
            }
            None => {}
        }
    }
}

/// How a toast shows this frame.
struct Shown {
    /// Where it rests.
    rect: egui::Rect,
    /// How far it is on screen, 0 to 1.
    presence: f32,
    slot: Slot,
    /// Whether it takes clicks: the toasts behind a stacked deck do not.
    clickable: bool,
}

/// A toast laid out: its text, its button's label, and its size.
struct Card {
    text: Arc<Galley>,
    action: Option<Arc<Galley>>,
    /// The height of one line of text, to center the badge and button on.
    line: f32,
    width: f32,
    height: f32,
}

impl Card {
    fn layout(painter: &egui::Painter, theme: &Theme, live: &LiveToast) -> Self {
        let action = live
            .toast
            .action
            .as_ref()
            .map(|(label, _)| painter.layout_no_wrap(label.clone(), Type::ControlStrong.font(), theme.accent));
        let end = action.as_ref().map_or(PAD_END, |label| GAP + label.size().x + 2.0 * ACTION_PAD + INSET);
        let fixed = INSET + BADGE + TEXT_GAP + end;
        let mut job = LayoutJob::default();
        job.append(&live.toast.text, 0.0, Type::Control.format(theme.text));
        if live.count > 1 {
            job.append(&format!("×{}", live.count), Space::SM, Type::Control.format(theme.text_tertiary));
        }
        job.wrap.max_width = MAX_WIDTH - fixed;
        let text = painter.layout_job(job);
        let rows = text.rows.len().max(1) as f32;
        let line = text.size().y / rows;
        // One line centers in a pill as tall as the badge and its inset;
        // wrapped text starts its first line where one line sits, so the
        // badge stays concentric with the corner.
        let height = if text.rows.len() > 1 {
            text.size().y + 2.0 * (CORNER - line / 2.0)
        } else {
            (text.size().y + 2.0 * Space::MD).max(BADGE + 2.0 * INSET)
        };
        Self { width: (fixed + text.size().x).max(MIN_WIDTH), height, line, text, action }
    }

    fn size(&self) -> egui::Vec2 {
        vec2(self.width, self.height)
    }

    /// Paints the toast as `shown` says; returns what was clicked.
    fn show(&self, ui: &egui::Ui, theme: &Theme, live: &LiveToast, shown: Shown, index: usize) -> Option<Clicked> {
        let Shown { rect, presence, slot, clickable } = shown;
        let (icon, color) = look(live.toast.kind, theme);
        let mut painter = ui.painter().clone();
        painter.set_opacity(presence * slot.alpha);
        // Rises into place; clicks land where it rests.
        let card = rect.translate(vec2(0.0, RISE * (1.0 - presence)));
        let shadow = ui.visuals().popup_shadow;
        painter.add(shadow.as_shape(card, CORNER));
        // Tinted with its kind; on a dark surface also lifted toward the
        // text, so it stands out on a pane of the same shade. A light one
        // stays white: the shadow sets it off.
        let dark = egui::Rgba::from(theme.floating).intensity() < 0.5;
        let lift = if dark { FILL_LIFT } else { 0.0 };
        let fill = theme.floating.lerp_to_gamma(theme.text, lift).lerp_to_gamma(color, FILL_TINT);
        let rim = theme.border.lerp_to_gamma(color, RIM_TINT);
        painter.rect(card, CORNER, fill, Stroke::new(Size::HAIRLINE, rim), StrokeKind::Inside);

        let mut clicked = None;
        // The whole toast dismisses it on a click; its button, registered
        // after, takes the clicks on itself.
        if clickable && live.leaving.is_none() {
            let body = ui.interact(card, ui.scope_id().with(("toast", index)), Sense::click());
            if body.clicked() {
                clicked = Some(Clicked::Close(index));
            }
        }
        if slot.content <= 0.0 {
            return clicked;
        }
        let mut content = painter.clone();
        content.set_opacity(presence * slot.alpha * slot.content);

        // The first line's middle, or the toast's while the text is one line.
        let middle = if self.text.rows.len() > 1 { card.top() + CORNER } else { card.center().y };
        let badge = pos2(card.left() + INSET + BADGE / 2.0, middle);
        content.circle_filled(badge, BADGE / 2.0, color.gamma_multiply(BADGE_TINT));
        paint_icon(&content, badge, icon, IconSize::INLINE, color);
        let text_at = pos2(card.left() + INSET + BADGE + TEXT_GAP, middle - self.line / 2.0);
        content.galley(text_at, self.text.clone(), theme.text);

        if let (Some(label), Some((_, action))) = (&self.action, &live.toast.action) {
            let size = vec2(label.size().x + 2.0 * ACTION_PAD, BADGE);
            let target = egui::Rect::from_min_size(pos2(card.right() - INSET - size.x, middle - size.y / 2.0), size);
            let ctx = ui.ctx();
            let (hover, press) = if clickable && live.leaving.is_none() {
                let button = ui
                    .interact(target, ui.scope_id().with(("toast-action", index)), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if button.clicked() {
                    clicked = Some(Clicked::Action(index, *action));
                }
                let down = button.is_pointer_button_down_on();
                (
                    ctx.animate_bool_with_time(
                        button.id.with("hover"),
                        button.hovered(),
                        Motion::secs(ctx, Motion::HOVER),
                    ),
                    ctx.animate_bool_with_time(button.id.with("press"), down, Motion::secs(ctx, Motion::PRESS)),
                )
            } else {
                (0.0, 0.0)
            };
            // A tinted pill, as the badge: hover deepens it, a press more.
            let tint = 0.14 + 0.1 * hover + 0.1 * press;
            content.rect_filled(target, BADGE / 2.0, theme.accent.gamma_multiply(tint));
            content.galley(target.center() - label.size() / 2.0, label.clone(), theme.accent);
        }
        clicked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_and_buttons_stay_up_longer() {
        assert_eq!(Toast::new("Copied", ToastKind::Success).lifetime(), TOAST_TIME);
        assert_eq!(Toast::new("Push failed", ToastKind::Error).lifetime(), LONG_TOAST_TIME);
        let undo = Toast { action: Some(("Undo".into(), Action::UndoClose)), ..Toast::new("Closed", ToastKind::Info) };
        assert_eq!(undo.lifetime(), LONG_TOAST_TIME);
    }

    #[test]
    fn only_the_same_plain_notice_repeats() {
        let copied = Toast::new("Copied", ToastKind::Success);
        assert!(copied.repeats(&Toast::new("Copied", ToastKind::Success)));
        assert!(!copied.repeats(&Toast::new("Copied", ToastKind::Info)));
        assert!(!copied.repeats(&Toast::new("Saved", ToastKind::Success)));
        let undo =
            Toast { action: Some(("Undo".into(), Action::UndoClose)), ..Toast::new("Copied", ToastKind::Success) };
        assert!(!copied.repeats(&undo));
    }

    #[test]
    fn a_toast_comes_and_goes_at_once_without_motion() {
        let now = Instant::now();
        let mut live = LiveToast::new(Toast::new("Saved", ToastKind::Success), now);
        assert_eq!(live.presence(now, 0.0), 1.0);
        assert_eq!(live.presence(now, 0.15), 0.0);
        live.leaving = Some(now);
        assert_eq!(live.presence(now + Duration::from_secs(1), 0.15), 0.0);
    }

    #[test]
    fn the_front_toast_keeps_its_own_size_and_content() {
        let own = vec2(300.0, 36.0);
        let slot = Slot::place(0.0, own, vec2(200.0, 50.0), 0.0, 0.0);
        assert_eq!((slot.width, slot.height, slot.lift, slot.content, slot.alpha), (300.0, 36.0, 0.0, 1.0, 1.0));
    }

    #[test]
    fn a_stacked_toast_behind_peeks_out_as_an_edge() {
        let front = vec2(300.0, 36.0);
        let slot = Slot::place(1.0, vec2(400.0, 60.0), front, 44.0, 0.0);
        assert_eq!(slot.height, front.y);
        assert_eq!(slot.lift, PEEK);
        assert!(slot.width < front.x);
        assert_eq!(slot.content, 0.0);
        // Past the peeking ones, the deck hides it.
        assert_eq!(Slot::place(3.0, front, front, 0.0, 0.0).alpha, 0.0);
    }

    /// One toast with a button, a long one that wraps, and a deck of three,
    /// stacked and fanned out under the pointer, in both built-in themes.
    /// Motion is off so the toasts stand in place at once.
    /// `#[ignore]`d: needs a GPU.
    #[test]
    #[ignore]
    fn toast_snapshots() {
        use crate::chrome::snapshot::{self, Shot};
        let size = vec2(720.0, 260.0);
        // The deck's front: its bottom sits above the status bar.
        let front = pos2(size.x / 2.0, size.y - crate::plugin_host::STATUS_BAR_HEIGHT - MARGIN - 18.0);
        type Make = fn() -> Vec<Toast>;
        let one: Make = || {
            let text = "Claude in t2 needs your input";
            vec![Toast { action: Some(("Show".into(), Action::UndoClose)), ..Toast::new(text, ToastKind::Info) }]
        };
        let wrap: Make = || {
            let text = "Push failed: the remote rejected the update because the tip of your branch is behind";
            vec![Toast::new(text, ToastKind::Error)]
        };
        let three: Make = || {
            vec![
                Toast::new("Settings saved", ToastKind::Success),
                Toast::new("Secure input is on", ToastKind::Warning),
                Toast::new("Copied 3 lines", ToastKind::Success),
            ]
        };
        let cases: [(&str, Make, Option<egui::Pos2>); 4] =
            [("one", one, None), ("wrap", wrap, None), ("deck", three, None), ("deck-open", three, Some(front))];
        for (theme, tag) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
            for (name, make, pointer) in cases {
                let mut plugins = PluginHost::new(boo_plugin::Registry::new());
                plugins.theme = snapshot::theme(theme).0.plugin.clone();
                plugins.requests.toasts = make();
                let shot = Shot { name: &format!("toast-{name}-{tag}"), theme, size, pointer };
                let path = shot.render(&snapshot::model(), |ui, cx| {
                    ui.ctx().global_style_mut(|style| style.animation_time = 0.0);
                    let pane = ui.max_rect().shrink(8.0);
                    ui.painter().rect_filled(pane, 10.0, cx.tokens.pane);
                    plugins.show_toasts(ui.ctx());
                });
                println!("{}", path.display());
            }
        }
    }

    #[test]
    fn a_fanned_out_toast_shows_whole_in_its_column() {
        let own = vec2(400.0, 60.0);
        let slot = Slot::place(3.0, own, vec2(300.0, 36.0), 120.0, 1.0);
        assert_eq!((slot.width, slot.height, slot.lift, slot.content, slot.alpha), (400.0, 60.0, 120.0, 1.0, 1.0));
    }
}
