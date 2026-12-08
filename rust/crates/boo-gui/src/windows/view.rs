//! The body both extra windows draw: a tab strip when there are several tabs,
//! then one terminal that gets the window's keys, text, paste and wheel.

use boo_core::Id;
use boo_plugin::style::{Radius, Size, Space, Type};
use eframe::egui::{self, Event, Key, MouseWheelUnit, Sense, Vec2};

use super::{route, KeyRoute};
use crate::chrome::input::resolve_key;
use crate::chrome::Tokens;
use crate::keys::{encode_key, encode_paste, encode_text, Action};
use crate::layout::grid_size;
use crate::term_view::{paint, paint_message, TabView, TermStyle};

const STRIP_HEIGHT: f32 = 26.0;
const PADDING: f32 = 6.0;
/// The widest a tab in the strip gets.
const TAB_MAX_WIDTH: f32 = 200.0;

/// What the user did in a window body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyEvent {
    /// Picked the tab at this index in the strip.
    Select(usize),
    /// Pressed a shortcut the window or the app runs.
    Run(Action),
}

/// One tab in the strip.
pub struct StripTab {
    pub id: Id,
    pub title: String,
    pub active: bool,
}

/// Wheel movement not yet sent as whole lines, per window.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scroll(f32);

/// Draws `title_bar` with `tabs` (or a strip when there are several) and
/// `view`, the active tab's terminal, filling the viewport `ui` belongs to, and routes its input.
/// `agent`: the terminal's tab and the core, for the Ask agent pill on a
/// failed command (a detached pane); `None` shows no pill.
#[allow(clippy::too_many_arguments)]
pub fn body(
    ui: &mut egui::Ui,
    tabs: &[StripTab],
    view: Option<&TabView>,
    agent: Option<(Id, &crate::core::GuiCore)>,
    title_bar: Option<TitleBar>,
    style: &TermStyle,
    tokens: &Tokens,
    mac: bool,
    scroll: &mut Scroll,
) -> Vec<BodyEvent> {
    let ctx = ui.ctx().clone();
    let full = ui.max_rect();
    let painter = ui.painter().clone();
    painter.rect_filled(full, 0.0, tokens.terminal);
    let mut events = Vec::new();

    let mut rest = full;
    let band = title_bar.or_else(|| (tabs.len() > 1).then_some(TitleBar { height: STRIP_HEIGHT, leading: 0.0 }));
    if let Some(band) = band {
        let strip = egui::Rect::from_min_size(full.min, Vec2::new(full.width(), band.height));
        rest.min.y = strip.max.y;
        painter.rect_filled(strip, 0.0, tokens.tab_strip);
        painter.hline(strip.x_range(), strip.max.y - 0.5, egui::Stroke::new(1.0, tokens.border));
        events.extend(strip_tabs(ui, &painter, strip, band.leading, tabs, tokens));
    }

    let inner = rest.shrink(PADDING);
    let focused = ctx.input(|i| i.focused);
    let menu = take_menu_actions(&ctx);
    match view {
        Some(view) => {
            let ppp = ctx.pixels_per_point();
            let cell_px = ((style.cell.width * ppp).round() as u16, (style.cell.height * ppp).round() as u16);
            view.fit(grid_size(inner.width(), inner.height(), style.cell), cell_px);
            paint(&painter, inner, view, style, focused);
            if let Some((tab, core)) = agent {
                crate::chrome::ask_agent::show(&ctx, inner, tab, view, style, core, tokens);
            }
            if focused {
                events.extend(input(&ctx, view, style, mac, scroll));
            }
            for action in menu {
                events.extend(apply_route(&ctx, view, route(Some(action))));
            }
        }
        None => paint_message(&painter, inner, "Attach the pane to see this tab.", style),
    }
    // A context menu of this window, where no native one exists.
    boo_plugin::menu::popup::draw(&ctx);
    events
}

/// A title band the window draws itself, under a transparent title bar:
/// `height` tall, its first `leading` points left to the window buttons.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TitleBar {
    pub height: f32,
    pub leading: f32,
}

/// The tabs in `strip`, after `leading`: one pill per tab, at most
/// [`TAB_MAX_WIDTH`] wide. A single tab is the window's centred title.
fn strip_tabs(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    strip: egui::Rect,
    leading: f32,
    tabs: &[StripTab],
    tokens: &Tokens,
) -> Option<BodyEvent> {
    if let [tab] = tabs {
        let room = strip.with_min_x(strip.left() + leading).shrink2(Vec2::new(Space::SM, 0.0));
        let galley = painter.layout(tab.title.clone(), Type::Caption.font(), tokens.text_muted, room.width());
        let at = egui::pos2(
            (strip.center().x - galley.size().x / 2.0).max(room.left()),
            strip.center().y - galley.size().y / 2.0,
        );
        painter.with_clip_rect(room).galley(at, galley, tokens.text_muted);
        return None;
    }
    let room = strip.with_min_x(strip.left() + leading).shrink2(Vec2::new(Space::XS, 0.0));
    let width = (room.width() / tabs.len().max(1) as f32).min(TAB_MAX_WIDTH);
    let height = (strip.height() - 2.0 * Space::XS).min(Size::CONTROL_SM);
    let mut picked = None;
    for (index, tab) in tabs.iter().enumerate() {
        let rect = egui::Rect::from_min_size(
            egui::pos2(room.left() + width * index as f32, strip.center().y - height / 2.0),
            Vec2::new(width, height),
        )
        .shrink2(Vec2::new(Space::XXS / 2.0, 0.0));
        let response = ui.interact(rect, ui.scope_id().with(("window-tab", tab.id.to_string())), Sense::click());
        let (fill, text) = if tab.active {
            (tokens.tab_active, tokens.tab_active_text)
        } else if response.hovered() {
            (tokens.tab_hover, tokens.tab_inactive_text)
        } else {
            (egui::Color32::TRANSPARENT, tokens.tab_inactive_text)
        };
        painter.rect_filled(rect, Radius::CONTROL, fill);
        let label = painter.with_clip_rect(rect.shrink2(Vec2::new(Space::SM, 0.0)));
        label.text(rect.center(), egui::Align2::CENTER_CENTER, &tab.title, Type::Caption.font(), text);
        if response.clicked() && !tab.active {
            picked = Some(BodyEvent::Select(index));
        }
    }
    picked
}

/// Sends the viewport's input to `view`; shortcuts the window does not keep
/// come back as events.
fn input(ctx: &egui::Context, view: &TabView, style: &TermStyle, mac: bool, scroll: &mut Scroll) -> Vec<BodyEvent> {
    let (input, mods) = ctx.input(|i| (i.events.clone(), i.modifiers));
    let mut events = Vec::new();
    for event in input {
        match event {
            Event::Key { key, physical_key, pressed: true, modifiers, .. } => {
                match route(resolve_key(key, physical_key, modifiers, mac)) {
                    KeyRoute::Terminal => {
                        if let Some(bytes) = encode_key(key, modifiers, view.key_mode(mac)) {
                            view.write_input(&bytes);
                        }
                    }
                    other => events.extend(apply_route(ctx, view, other)),
                }
            }
            // Clipboard shortcuts arrive as keys; these come from elsewhere
            // (a platform Copy command). A terminal cuts nothing: Cut copies.
            Event::Copy | Event::Cut => events.extend(apply_route(ctx, view, KeyRoute::Copy)),
            Event::Text(text) if !(mods.ctrl || mods.mac_cmd) => {
                view.write_input(&encode_text(&text, mods, view.key_mode(mac)));
            }
            Event::Paste(text) => view.write_input(&encode_paste(&text, view.bracketed_paste())),
            Event::MouseWheel { unit, delta, .. } => {
                scroll.0 += match unit {
                    MouseWheelUnit::Point => delta.y / style.cell.height.max(1.0),
                    MouseWheelUnit::Line => delta.y,
                    MouseWheelUnit::Page => delta.y * 24.0,
                };
                let lines = scroll.0.trunc();
                scroll.0 -= lines;
                if lines == 0.0 {
                    continue;
                }
                if view.wheel_sends_arrows() {
                    let key = if lines > 0.0 { Key::ArrowUp } else { Key::ArrowDown };
                    let bytes = encode_key(key, egui::Modifiers::NONE, view.key_mode(mac)).unwrap_or_default();
                    view.write(&bytes.repeat(lines.abs() as usize));
                } else if !view.alt_screen() {
                    view.scroll_lines(lines as i32);
                }
            }
            _ => {}
        }
    }
    events
}

/// Does what a key routed to `route` does, for every route but
/// [`KeyRoute::Terminal`], which needs the key itself.
fn apply_route(ctx: &egui::Context, view: &TabView, route: KeyRoute) -> Option<BodyEvent> {
    match route {
        KeyRoute::Copy => {
            if let Some(text) = view.selection_text() {
                ctx.copy_text(text);
            }
        }
        KeyRoute::Paste => ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste),
        KeyRoute::ScrollPages(pages) => view.scroll_pages(pages),
        KeyRoute::Run(action) => return Some(BodyEvent::Run(action)),
        KeyRoute::View(action) => {
            view.run_action(ctx, action);
        }
        KeyRoute::Swallow | KeyRoute::Terminal => {}
    }
    None
}

/// Where the menu bar leaves actions for the terminal window `viewport`.
/// `None` until that window draws its body.
fn inbox(viewport: egui::ViewportId) -> egui::Id {
    egui::Id::unique(("boo-menu-inbox", viewport))
}

/// Queues `action`, chosen in the menu bar, for the terminal window
/// `viewport`, which runs it like its shortcut in its next frame. `false` when
/// `viewport` is no terminal window: the main window then runs the action.
pub fn post_menu_action(ctx: &egui::Context, viewport: egui::ViewportId, action: Action) -> bool {
    let posted = ctx.data_mut(|data| match data.get_temp_mut_or_default::<Option<Vec<Action>>>(inbox(viewport)) {
        Some(queue) => {
            queue.push(action);
            true
        }
        None => false,
    });
    if posted {
        ctx.request_repaint_of(viewport);
    }
    posted
}

/// The menu actions queued for this window; opens its inbox on first use.
fn take_menu_actions(ctx: &egui::Context) -> Vec<Action> {
    let id = inbox(ctx.viewport_id());
    ctx.data_mut(|data| {
        std::mem::take(data.get_temp_mut_or_default::<Option<Vec<Action>>>(id).get_or_insert_with(Vec::new))
    })
}
