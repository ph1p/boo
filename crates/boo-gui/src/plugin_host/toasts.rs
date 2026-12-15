//! Toasts: short notices stacked at the window's bottom right, newest last.
//!
//! Each shows its kind's icon and color and wraps long text. It counts down
//! while the pointer is off it; over it, a close badge shows on its corner. The
//! same notice again restarts the one on screen with a count instead of
//! stacking a copy. They fade and rise in and out, unless motion is reduced.

use std::sync::Arc;
use std::time::{Duration, Instant};

use boo_plugin::style::{
    paint_icon, ButtonColors, ButtonState, ButtonVariant, Icon, IconSize, Motion, Radius, Size, Space, Type,
};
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
/// The most toasts on screen; the oldest leaves for a new one.
const MAX_TOASTS: usize = 4;
/// The widest a toast grows before its text wraps.
const MAX_WIDTH: f32 = 400.0;
/// The narrowest toast; a stack shares the widest one's width.
const MIN_WIDTH: f32 = 240.0;
/// The card's padding, as a menu row's.
const PAD_X: f32 = Space::LG;
const PAD_Y: f32 = Space::MD;
/// Between the text and the button, and between cards.
const GAP: f32 = Space::SM;
/// The button's label inset.
const ACTION_PAD: f32 = Space::SM;
/// How far a toast rises as it comes, and sinks as it goes.
const RISE: f32 = Space::SM;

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
    /// Whether the pointer was over it last frame.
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
        ToastKind::Info => (Icon::Info, theme.text_secondary),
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
    /// them stacked at the bottom right, newest last.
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
        // The countdown lines and fades move every frame; a toast under the
        // pointer waits for the pointer.
        if self.toasts.iter().any(|live| !live.hovered || live.leaving.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        let theme = &self.theme;
        let toasts = &mut self.toasts;
        let mut clicked = None;
        egui::Area::new(egui::Id::unique("plugin-toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-Space::LG, -(super::STATUS_BAR_HEIGHT + Space::LG)))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                let cards: Vec<Card> = toasts.iter().map(|live| Card::layout(ui.painter(), theme, live)).collect();
                let width = cards.iter().map(|card| card.width).fold(MIN_WIDTH, f32::max);
                // A toast takes its slot as it comes and gives it back as
                // it goes, so the others slide instead of jumping.
                let presence: Vec<f32> = toasts.iter().map(|live| live.presence(now, fade)).collect();
                let slots = cards.iter().zip(&presence).map(|(card, p)| (card.height + GAP) * p);
                let height = (slots.sum::<f32>() - GAP).max(0.0);
                let (area, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
                let mut top = area.top();
                for (index, ((live, card), presence)) in toasts.iter_mut().zip(&cards).zip(presence).enumerate() {
                    let rect = egui::Rect::from_min_size(pos2(area.left(), top), vec2(width, card.height));
                    top += (card.height + GAP) * presence;
                    // Once over it, the corner close badge counts as the card.
                    let reach = if live.hovered { rect.expand(Size::CONTROL_SM / 2.0) } else { rect };
                    live.hovered = live.leaving.is_none() && ui.rect_contains_pointer(reach);
                    if let Some(click) = card.show(ui, theme, live, rect, index, presence) {
                        clicked = Some(click);
                    }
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

/// A toast laid out: its text, its button's label, and its size.
struct Card {
    text: Arc<Galley>,
    action: Option<Arc<Galley>>,
    /// The height of one line of text, to center the icon and button on.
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
        let action_width = action.as_ref().map_or(0.0, |label| GAP + label.size().x + 2.0 * ACTION_PAD);
        // The button's inset hangs into the padding, so its label lines up
        // with the text's margin.
        let fixed = 2.0 * PAD_X + IconSize::INLINE + Space::ICON_GAP + action_width
            - action.as_ref().map_or(0.0, |_| ACTION_PAD);
        let mut job = LayoutJob::default();
        job.append(&live.toast.text, 0.0, Type::Control.format(theme.text));
        if live.count > 1 {
            job.append(&format!("×{}", live.count), Space::SM, Type::Control.format(theme.text_tertiary));
        }
        job.wrap.max_width = MAX_WIDTH - fixed;
        let text = painter.layout_job(job);
        let rows = text.rows.len().max(1) as f32;
        let line = text.size().y / rows;
        let height = 2.0 * PAD_Y + text.size().y.max(Size::CONTROL_SM - 2.0 * Space::XXS);
        Self { width: fixed + text.size().x, height, line, text, action }
    }

    /// Paints the card in `rect`, `presence` of the way in; returns what
    /// was clicked.
    fn show(
        &self,
        ui: &egui::Ui,
        theme: &Theme,
        live: &LiveToast,
        rect: egui::Rect,
        index: usize,
        presence: f32,
    ) -> Option<Clicked> {
        let (icon, color) = look(live.toast.kind, theme);
        let mut painter = ui.painter().clone();
        painter.set_opacity(presence);
        // Rises into place; clicks land where it rests.
        let card = rect.translate(vec2(0.0, RISE * (1.0 - presence)));
        // The popovers' surface: menus, the palette, status popovers.
        let shadow = ui.visuals().popup_shadow;
        painter.add(shadow.as_shape(card, Radius::ISLAND));
        painter.rect(
            card,
            Radius::ISLAND,
            theme.floating,
            Stroke::new(Size::HAIRLINE, theme.border),
            StrokeKind::Inside,
        );

        // The first line's middle, or the card's while the text is one line.
        let middle = if self.text.rows.len() > 1 { card.top() + PAD_Y + self.line / 2.0 } else { card.center().y };
        let text_top = middle - self.line / 2.0;
        let icon_x = card.left() + PAD_X + IconSize::INLINE / 2.0;
        paint_icon(&painter, pos2(icon_x, middle), icon, IconSize::INLINE, color);
        let text_at = pos2(card.left() + PAD_X + IconSize::INLINE + Space::ICON_GAP, text_top);
        painter.galley(text_at, self.text.clone(), theme.text);

        let mut clicked = None;
        if let (Some(label), Some((_, action))) = (&self.action, &live.toast.action) {
            let size = vec2(label.size().x + 2.0 * ACTION_PAD, Size::CONTROL_SM);
            let right = card.right() - PAD_X + ACTION_PAD;
            let target = egui::Rect::from_min_size(pos2(right - size.x, middle - size.y / 2.0), size);
            let button = ui
                .interact(target, ui.scope_id().with(("toast-action", index)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            // The plain button's fills: hover fades in, a press darkens it.
            let ctx = ui.ctx();
            let hover =
                ctx.animate_bool_with_time(button.id.with("hover"), button.hovered(), Motion::secs(ctx, Motion::HOVER));
            let down = button.is_pointer_button_down_on();
            let press = ctx.animate_bool_with_time(button.id.with("press"), down, Motion::secs(ctx, Motion::PRESS));
            let state = ButtonState { hover, press, ..ButtonState::REST };
            let fill = ButtonColors::resolve(ButtonVariant::Plain, theme, state).fill;
            if fill.a() > 0 {
                painter.rect_filled(target, Radius::CONTROL, fill);
            }
            painter.galley(target.center() - label.size() / 2.0, label.clone(), theme.accent);
            if button.clicked() {
                clicked = Some(Clicked::Action(index, *action));
            }
        }

        // Close: a badge on the top left corner while the pointer is over
        // the card, as a notification's; it takes no room of its own.
        if live.hovered {
            let center = card.left_top() + vec2(Space::XS, Space::XS);
            // Painted at the close size, it takes clicks on a control's
            // square: an 18pt target is easy to miss.
            let target = egui::Rect::from_center_size(center, vec2(Size::CONTROL_SM, Size::CONTROL_SM));
            let close = ui.interact(target, ui.scope_id().with(("toast-close", index)), Sense::click());
            let (fill, tint) =
                if close.hovered() { (theme.raised, theme.text) } else { (theme.floating, theme.text_secondary) };
            painter.circle(center, Size::CLOSE / 2.0, fill, Stroke::new(Size::HAIRLINE, theme.border));
            // The glyph leaves a ring of the badge around it.
            paint_icon(&painter, center, Icon::X, Size::CLOSE - 2.0 * Space::XS, tint);
            if close.clicked() {
                clicked = Some(Clicked::Close(index));
            }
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
}
