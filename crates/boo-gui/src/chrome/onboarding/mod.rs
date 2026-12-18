//! The welcome: on first launch the app icon fades in over the window and
//! away again, a card welcomes the user with a few choices, and a short tour
//! points at the real sidebar, tab bar and panes with coach marks.
//!
//! The windows plugin asks for it on first launch (`app.first_launch`);
//! Help ▸ Show Welcome Tour and the palette (`app.welcome_tour`) replay it
//! without the splash. Finishing or skipping marks `welcomeShown`.
//!
//! [`timeline`] and [`tour`] hold the pure parts (the splash over time, the
//! steps, the cutout and card geometry); [`paint`] draws.

pub mod paint;
pub mod timeline;
pub mod tour;

use boo_core::settings::{keys, WorkspacesSlot};
use boo_plugin::serde_json::{json, Value};
use boo_plugin::style::{Motion, Radius, Size, Space, Type};
use eframe::egui::{self, vec2, Align, Key, Layout, Modifiers, Rect, Sense, Stroke, UiBuilder, Vec2};

use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::keys::Action;
use crate::plugin_host::PluginHost;

/// The splash icon's side.
const SPLASH_ICON: f32 = 3.0 * Size::RAIL_TILE;
/// The welcome card's icon.
const CARD_ICON: f32 = 2.0 * Size::ROW;
/// The welcome card's width.
const WELCOME_WIDTH: f32 = 14.0 * Size::ROW;
/// A coach mark card's width.
const COACH_WIDTH: f32 = 11.0 * Size::ROW;
/// Around a coach mark's target, inside the cutout.
const CUT_PADDING: f32 = Space::SM;
/// How much of the window the dim hides, 0..=1.
const DIM: f32 = 0.62;

/// Where the welcome is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Stage {
    #[default]
    Idle,
    /// The icon splash; `start` is set on its first frame.
    Splash { start: Option<f64> },
    /// The welcome card.
    Welcome,
    /// A coach mark of the tour.
    Tour { step: usize },
}

impl Stage {
    pub fn active(self) -> bool {
        self != Stage::Idle
    }

    /// Forward: splash to card, card to the first step, step to step; past
    /// the last step the tour is over.
    pub fn advance(self, steps: usize) -> Stage {
        match self {
            Stage::Idle => Stage::Idle,
            Stage::Splash { .. } => Stage::Welcome,
            Stage::Welcome if steps == 0 => Stage::Idle,
            Stage::Welcome => Stage::Tour { step: 0 },
            Stage::Tour { step } => tour::next(step, steps).map_or(Stage::Idle, |step| Stage::Tour { step }),
        }
    }

    /// Back one step; the first step stays.
    pub fn retreat(self) -> Stage {
        match self {
            Stage::Tour { step } => Stage::Tour { step: tour::back(step) },
            other => other,
        }
    }
}

/// The welcome part (an overlay).
#[derive(Debug, Default)]
pub struct Onboarding {
    stage: Stage,
    /// The card's size last frame, to place it before it is drawn.
    card: Option<Vec2>,
}

impl Onboarding {
    /// Ends the welcome and remembers it was seen.
    fn finish(&mut self, cx: &Cx) {
        self.stage = Stage::Idle;
        self.card = None;
        cx.core.write_settings(|s| s.put(keys::WELCOME_SHOWN, Value::Bool(true)));
    }

    fn go(&mut self, stage: Stage, cx: &Cx) {
        if stage == Stage::Idle {
            self.finish(cx);
        } else {
            self.stage = stage;
        }
    }

    fn splash(&mut self, ui: &mut egui::Ui, full: Rect, cx: &Cx) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let start = match self.stage {
            Stage::Splash { start: Some(start) } => start,
            _ => {
                self.stage = Stage::Splash { start: Some(now) };
                now
            }
        };
        let frame = timeline::at((now - start) as f32);
        let skip = ctx.input(|i| {
            i.pointer.any_pressed() || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
        });
        if frame.done || skip || Motion::reduced(&ctx) {
            self.stage = self.stage.advance(tour::STEPS.len());
            ctx.request_repaint();
            return;
        }
        layer(&ctx, full, |ui| {
            ui.interact(full, ui.scope_id().with("splash"), Sense::click_and_drag());
            let painter = ui.painter();
            painter.rect_filled(full, 0.0, paint::with_alpha(cx.tokens.window, frame.backdrop_alpha));
            let side = SPLASH_ICON * frame.icon_scale;
            paint::icon(painter, Rect::from_center_size(full.center(), vec2(side, side)), cx.tokens, frame.icon_alpha);
        });
        ctx.request_repaint();
    }

    fn welcome(&mut self, ui: &mut egui::Ui, full: Rect, cx: &Cx) -> Vec<ChromeAction> {
        let ctx = ui.ctx().clone();
        let (enter, escape) = ctx
            .input_mut(|i| (i.consume_key(Modifiers::NONE, Key::Enter), i.consume_key(Modifiers::NONE, Key::Escape)));
        let t = cx.tokens;
        let size = self.card.unwrap_or(vec2(WELCOME_WIDTH, WELCOME_WIDTH));
        let at = tour::place_card(None, size, full, Space::XL);
        let mut out = Vec::new();
        let (mut start, mut skip) = (enter, escape);
        let measured = layer(&ctx, full, |ui| {
            ui.interact(full, ui.scope_id().with("dim"), Sense::click_and_drag());
            ui.painter().rect_filled(full, 0.0, paint::with_alpha(t.window, DIM));
            card(ui, at, WELCOME_WIDTH, t, |ui| {
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(CARD_ICON, CARD_ICON), Sense::hover());
                    paint::icon(ui.painter(), rect, t, 1.0);
                    ui.add_space(Space::LG);
                    ui.label(Type::Display.rich("Welcome to Boo").color(t.text));
                    ui.add_space(Space::XS);
                    ui.add(
                        egui::Label::new(
                            Type::Body
                                .rich("A terminal for coding agents: workspaces, tabs and splits. Pick a look, then take a one-minute tour.")
                                .color(t.text_dim),
                        )
                        .wrap(),
                    );
                });
                ui.add_space(Space::XL);
                section(ui, t, "Appearance");
                if let Some(pick) = paint::segmented(ui, &["System", "Light", "Dark"], theme_pick(cx)) {
                    set_theme(cx, pick);
                    out.push(ChromeAction::Refresh);
                }
                ui.add_space(Space::LG);
                section(ui, t, "Workspaces");
                let slots = workspace_slots();
                let labels: Vec<&str> = slots.iter().map(|(label, _)| *label).collect();
                let picked = slots.iter().position(|(_, slot)| *slot == cx.model.workspaces_slot);
                if let Some(pick) = paint::segmented(ui, &labels, picked) {
                    let slot = slots[pick].1;
                    cx.core.write_settings(|s| s.set_workspaces_slot(slot));
                    out.push(ChromeAction::Refresh);
                }
                ui.add_space(Space::XL);
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), Size::CONTROL_LG),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        start |= paint::button(ui, "Start tour", true).clicked();
                        ui.add_space(Space::MD);
                        skip |= paint::button(ui, "Skip", false).clicked();
                    },
                );
            })
        });
        self.remember(&ctx, measured);
        if start {
            self.go(self.stage.advance(tour::STEPS.len()), cx);
        } else if skip {
            self.finish(cx);
        }
        out
    }

    fn coach(&mut self, ui: &mut egui::Ui, full: Rect, step: usize, cx: &Cx) {
        let ctx = ui.ctx().clone();
        let Some(current) = tour::STEPS.get(step) else {
            self.finish(cx);
            return;
        };
        let (next, back, escape) = ctx.input_mut(|i| {
            let next = i.consume_key(Modifiers::NONE, Key::Enter) | i.consume_key(Modifiers::NONE, Key::ArrowRight);
            (next, i.consume_key(Modifiers::NONE, Key::ArrowLeft), i.consume_key(Modifiers::NONE, Key::Escape))
        });
        let t = cx.tokens;
        let layout = tour::Layout {
            regions: &cx.model.regions,
            panes: &cx.model.panes,
            focused: Some(cx.model.ws.active_pane_id()),
            slot: cx.model.workspaces_slot,
        };
        let target = tour::resolve(current.anchor, &layout)
            .and_then(|target| tour::cutout(target, full, CUT_PADDING, Radius::ISLAND))
            .map(|(cut, radius)| (animate_rect(&ctx, full, cut), radius));
        let size = self.card.unwrap_or(vec2(COACH_WIDTH, COACH_WIDTH / 2.0));
        let at = tour::place_card(target.map(|(cut, _)| cut), size, full, Space::LG);
        let count = tour::STEPS.len();
        let (mut forward, mut backward, mut end) = (next, back, escape);
        let measured = layer(&ctx, full, |ui| {
            ui.interact(full, ui.scope_id().with("dim"), Sense::click_and_drag());
            let mut mesh = egui::Mesh::default();
            let dim = paint::with_alpha(t.window, DIM);
            for [a, b, c] in tour::dim_triangles(full, target) {
                let base = mesh.vertices.len() as u32;
                for p in [a, b, c] {
                    mesh.colored_vertex(p, dim);
                }
                mesh.add_triangle(base, base + 1, base + 2);
            }
            ui.painter().add(egui::Shape::mesh(mesh));
            if let Some((cut, radius)) = target {
                ui.painter().rect_stroke(
                    cut,
                    radius,
                    Stroke::new(Size::ACTIVE_RING, t.accent),
                    egui::StrokeKind::Outside,
                );
            }
            card(ui, at, COACH_WIDTH, t, |ui| {
                ui.horizontal(|ui| {
                    ui.label(Type::Caption.rich(format!("{} of {count}", step + 1)).color(t.text_faint));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let skip = ui
                            .add(
                                egui::Label::new(Type::Caption.rich("Skip tour").color(t.text_muted))
                                    .sense(Sense::click()),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        end |= skip.clicked();
                    });
                });
                ui.add_space(Space::XS);
                ui.label(Type::Headline.rich(current.title).color(t.text));
                ui.add_space(Space::XS);
                ui.add(egui::Label::new(Type::Body.rich(current.body).color(t.text_dim)).wrap());
                ui.add_space(Space::MD);
                for (what, keys) in current.keys {
                    let Some(label) = tour::key_label(*keys, cx.model.mac) else { continue };
                    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), Size::ROW), Sense::hover());
                    let painter = ui.painter();
                    painter.text(
                        egui::pos2(row.left(), row.center().y),
                        egui::Align2::LEFT_CENTER,
                        *what,
                        Type::Control.font(),
                        t.text,
                    );
                    paint::key_cap(painter, t, &label, row.right(), row.center().y);
                }
                ui.add_space(Space::LG);
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), Size::CONTROL_LG),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let (dots, _) = ui.allocate_exact_size(vec2(0.0, Size::CONTROL_LG), Sense::hover());
                        let width = paint::step_dots(ui.painter(), t, dots.left(), dots.center().y, count, step);
                        ui.add_space(width);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let last = step + 1 == count;
                            forward |= paint::button(ui, if last { "Done" } else { "Next" }, true).clicked();
                            if step > 0 {
                                ui.add_space(Space::MD);
                                backward |= paint::button(ui, "Back", false).clicked();
                            }
                        });
                    },
                );
            })
        });
        self.remember(&ctx, measured);
        if end {
            self.finish(cx);
        } else if forward {
            self.go(self.stage.advance(count), cx);
            self.card = None;
        } else if backward {
            self.stage = self.stage.retreat();
            self.card = None;
        }
    }

    /// Keeps the card's drawn size to place it next frame; a new size
    /// draws again at once.
    fn remember(&mut self, ctx: &egui::Context, size: Vec2) {
        if self.card.is_none_or(|old| (old - size).length() > 0.5) {
            self.card = Some(size);
            ctx.request_repaint();
        }
    }
}

impl Part for Onboarding {
    fn id(&self) -> &'static str {
        "onboarding"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn on_action(&mut self, action: Action, _cx: &Cx) -> bool {
        let Action::Welcome { splash } = action else { return false };
        self.stage = if splash { Stage::Splash { start: None } } else { Stage::Welcome };
        self.card = None;
        true
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.stage.active() {
            Keyboard::Exclusive
        } else {
            Keyboard::None
        }
    }

    fn modal(&self, _cx: &Cx) -> bool {
        self.stage.active()
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        match self.stage {
            Stage::Idle => Vec::new(),
            Stage::Splash { .. } => {
                self.splash(ui, rect, cx);
                Vec::new()
            }
            Stage::Welcome => self.welcome(ui, rect, cx),
            Stage::Tour { step } => {
                self.coach(ui, rect, step, cx);
                Vec::new()
            }
        }
    }
}

/// Draws over the whole window, above the chrome and the panes.
fn layer<R>(ctx: &egui::Context, full: Rect, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Area::new(egui::Id::unique("boo.onboarding"))
        .order(egui::Order::Foreground)
        .fixed_pos(full.min)
        .constrain(false)
        .show(ctx, |ui| {
            ui.set_min_size(full.size());
            add(ui)
        })
        .inner
}

/// A floating card of `width` at `at`; returns its drawn size.
fn card(ui: &mut egui::Ui, at: Rect, width: f32, t: &super::Tokens, add: impl FnOnce(&mut egui::Ui)) -> Vec2 {
    let frame = egui::Frame::new()
        .fill(t.floating)
        .stroke(Stroke::new(Size::HAIRLINE, t.border))
        .corner_radius(Radius::corners(Radius::ISLAND))
        .inner_margin(Space::margin(Space::XL))
        .shadow(egui::epaint::Shadow {
            offset: [0, Space::SM as i8],
            blur: Space::XXL as u8,
            spread: 0,
            color: t.scrim,
        });
    let inner = width - 2.0 * Space::XL;
    let builder = UiBuilder::new().max_rect(Rect::from_min_size(at.min, vec2(width, f32::INFINITY)));
    let shown = fade_in(ui.ctx());
    ui.scope_builder(builder, |ui| {
        ui.multiply_opacity(shown);
        frame
            .show(ui, |ui| {
                ui.set_width(inner);
                add(ui);
            })
            .response
            .rect
            .size()
    })
    .inner
}

fn section(ui: &mut egui::Ui, t: &super::Tokens, title: &str) {
    ui.label(Type::Section.rich(title).color(t.text_muted));
    ui.add_space(Space::XS);
}

/// The workspace places to offer.
fn workspace_slots() -> Vec<(&'static str, WorkspacesSlot)> {
    vec![("Title bar", WorkspacesSlot::Titlebar), ("Sidebar", WorkspacesSlot::Sidebar)]
}

/// The theme choice the settings hold: 0 System, 1 Light, 2 Dark, or none
/// for another theme.
fn theme_pick(cx: &Cx) -> Option<usize> {
    cx.core.read_settings(|s| {
        if s.auto_theme() {
            return Some(0);
        }
        let name = s.theme_name();
        if name == s.light_theme_name() {
            Some(1)
        } else if name == s.dark_theme_name() {
            Some(2)
        } else {
            None
        }
    })
}

/// Follows the system appearance, or shows the light or dark theme.
fn set_theme(cx: &Cx, pick: usize) {
    if pick == 0 {
        cx.core.write_settings(|s| s.set_auto_theme(true));
        return;
    }
    let name = cx.core.read_settings(|s| s.theme_for_appearance(pick == 2));
    cx.core.control("set_theme", json!({ "name": name }));
}

/// `rect` eased toward from where the cutout was, so it glides between
/// steps. The first cutout closes in from the whole window `full`: popping
/// in at its place would hide where it came from. The id carries the
/// viewport, since egui keeps this state for all windows at once.
fn animate_rect(ctx: &egui::Context, full: Rect, rect: Rect) -> Rect {
    let id = egui::Id::unique("boo.onboarding.cut").with(ctx.viewport_id());
    let secs = Motion::secs(ctx, Motion::SIDEBAR);
    let frame = ctx.cumulative_frame_nr();
    let now = ctx.input(|i| i.time);
    // (last frame drawn, from, to, start time)
    let (from, start) = ctx.data_mut(|data| {
        let fresh = (full, now);
        let (from, start) = match data.get_temp::<(u64, Rect, Rect, f64)>(id) {
            // A skipped frame means a new tour, so it starts over.
            Some((last, ..)) if last + 1 < frame => fresh,
            Some((_, from, to, start)) if to == rect => (from, start),
            Some((_, from, to, start)) => (lerp_rect(from, to, progress(now, start, secs)), now),
            None => fresh,
        };
        data.insert_temp(id, (frame, from, rect, start));
        (from, start)
    });
    let t = progress(now, start, secs);
    if t < 1.0 {
        ctx.request_repaint();
    }
    lerp_rect(from, rect, t)
}

/// How far a tween begun at `start` is, eased; done at once without motion.
fn progress(now: f64, start: f64, secs: f32) -> f32 {
    if secs <= 0.0 {
        return 1.0;
    }
    Motion::ease_out(((now - start) / f64::from(secs)) as f32)
}

fn lerp_rect(from: Rect, to: Rect, t: f32) -> Rect {
    Rect::from_min_max(from.min.lerp(to.min, t), from.max.lerp(to.max, t))
}

/// The opacity of a card that just appeared, 0 to 1 over the sidebar
/// time, so it does not pop in over the dimmed window. It counts from the
/// first frame the card is drawn after a frame without it.
fn fade_in(ctx: &egui::Context) -> f32 {
    let id = egui::Id::unique("boo.onboarding.card").with(ctx.viewport_id());
    let frame = ctx.cumulative_frame_nr();
    let now = ctx.input(|i| i.time);
    let start = ctx.data_mut(|data| {
        let start = match data.get_temp::<(u64, f64)>(id) {
            Some((last, start)) if last + 1 >= frame => start,
            _ => now,
        };
        data.insert_temp(id, (frame, start));
        start
    });
    let shown = progress(now, start, Motion::secs(ctx, Motion::SIDEBAR));
    if shown < 1.0 {
        ctx.request_repaint();
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_welcome_runs_splash_card_then_each_step_then_ends() {
        let steps = tour::STEPS.len();
        let mut stage = Stage::Splash { start: Some(1.0) };
        stage = stage.advance(steps);
        assert_eq!(stage, Stage::Welcome);
        stage = stage.advance(steps);
        assert_eq!(stage, Stage::Tour { step: 0 });
        for step in 1..steps {
            stage = stage.advance(steps);
            assert_eq!(stage, Stage::Tour { step });
        }
        assert_eq!(stage.advance(steps), Stage::Idle);
        assert!(!Stage::Idle.active());
        assert!(Stage::Welcome.active());
    }

    #[test]
    fn back_stops_at_the_first_step_and_leaves_other_stages() {
        assert_eq!(Stage::Tour { step: 2 }.retreat(), Stage::Tour { step: 1 });
        assert_eq!(Stage::Tour { step: 0 }.retreat(), Stage::Tour { step: 0 });
        assert_eq!(Stage::Welcome.retreat(), Stage::Welcome);
        assert_eq!(Stage::Idle.advance(3), Stage::Idle);
        assert_eq!(Stage::Welcome.advance(0), Stage::Idle);
    }

    #[test]
    fn workspace_slots_offer_title_bar_and_sidebar() {
        let slots: Vec<_> = workspace_slots().into_iter().map(|(_, slot)| slot).collect();
        assert_eq!(slots, [WorkspacesSlot::Titlebar, WorkspacesSlot::Sidebar]);
    }
}
