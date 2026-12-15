//! The look every native plugin window shares (Settings, Agents, Review,
//! Timeline, New Task, About), and a collapsible section for sidebar panels.
//!
//! # Native window rules
//!
//! - [`backdrop`] paints the window: the backdrop at the material's alpha, the
//!   title centered in the title band ([`Type::ControlStrong`]), and returns
//!   the body: under the band, [`Space::GAP`] in from the other edges.
//! - Content sits on [`island`]s: rounded ([`Radius::ISLAND`]) with a hairline
//!   border. A side list may let the material through (`island_alpha`); the
//!   island you read stays opaque.
//! - Fill an island's inside with [`in_rect`], padded by
//!   [`Space::CONTENT_INSET`].
//! - Buttons come from [`crate::style::Button`]; the window's main actions sit
//!   in a [`footer`] at the bottom right, Cancel before the primary action.

use std::f32::consts::FRAC_PI_2;

use egui::{pos2, vec2, Align, Color32, Layout, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder};

use crate::style::{paint_icon_rotated, Icon, IconSize, Motion, Radius, Size, Space, Type};
use crate::theme::Theme;
use crate::window::NativeFrame;

/// Paints a native window's backdrop and its centered `title`, and returns
/// the body rect under the title band.
pub fn backdrop(ui: &Ui, frame: NativeFrame, theme: &Theme, title: &str) -> Rect {
    let full = ui.max_rect();
    // Under the window material the desktop's blur shows through.
    ui.painter().rect_filled(full, 0.0, theme.backdrop.gamma_multiply(frame.backdrop_alpha));
    if frame.title_bar > 0.0 {
        let band = Rect::from_min_size(full.min, vec2(full.width(), frame.title_bar));
        // Clear of the traffic lights on both sides, so a long title stays centered.
        let room = (band.width() - 2.0 * frame.leading_inset).max(0.0);
        let galley = crate::ui::truncated(ui.painter(), title, Type::ControlStrong.font(), theme.text, room);
        ui.painter().galley(band.center() - galley.size() / 2.0, galley, theme.text);
    }
    let top = if frame.title_bar > 0.0 { full.top() + frame.title_bar } else { full.top() + Space::GAP };
    Rect::from_min_max(pos2(full.left() + Space::GAP, top), full.max - vec2(Space::GAP, Space::GAP))
}

/// Paints an island: a rounded `fill` with a hairline border.
pub fn island(ui: &Ui, rect: Rect, fill: Color32, theme: &Theme) {
    let radius = Radius::corners(Radius::ISLAND);
    ui.painter().rect_filled(rect, radius, fill);
    let stroke = Stroke::new(1.0 / ui.ctx().pixels_per_point(), theme.border);
    ui.painter().rect_stroke(rect, radius, stroke, StrokeKind::Inside);
}

/// A top-down child ui that fills `rect`, clipped to it.
pub fn in_rect<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)), |ui| {
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        add(ui)
    })
    .inner
}

/// The height of a [`footer`].
pub const FOOTER_HEIGHT: f32 = Size::CONTROL_LG + 2.0 * Space::LG;

/// Splits `body` into the content above and a footer strip at the bottom,
/// and lays the footer out right to left: add the primary action first.
pub fn footer<R>(ui: &mut Ui, body: Rect, add: impl FnOnce(&mut Ui) -> R) -> (Rect, R) {
    let strip = Rect::from_min_max(pos2(body.left(), body.bottom() - FOOTER_HEIGHT), body.max);
    let content = Rect::from_min_max(body.min, pos2(body.right(), strip.top()));
    let inner = strip.shrink2(vec2(Space::XS, Space::LG));
    let result = ui
        .scope_builder(UiBuilder::new().max_rect(inner).layout(Layout::right_to_left(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = Space::SM;
            add(ui)
        })
        .inner;
    (content, result)
}

/// A section title a click folds and unfolds, with a turning chevron and an
/// optional count badge. Starts open; egui memory keeps the state per `id`.
/// Returns whether the section is open: draw its rows only then.
pub fn collapsible(
    ui: &mut Ui,
    theme: &Theme,
    id: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    count: Option<usize>,
) -> bool {
    collapsible_from(ui, theme, id, title, count, true)
}

/// A [`collapsible`] that starts folded.
pub fn collapsible_folded(
    ui: &mut Ui,
    theme: &Theme,
    id: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    count: Option<usize>,
) -> bool {
    collapsible_from(ui, theme, id, title, count, false)
}

fn collapsible_from(
    ui: &mut Ui,
    theme: &Theme,
    id: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    count: Option<usize>,
    starts_open: bool,
) -> bool {
    let key = ui.make_persistent_id(("boo.collapsible", id));
    let mut open = ui.ctx().data_mut(|d| *d.get_persisted_mut_or(key, starts_open));
    ui.add_space(Space::XXS);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), Size::TREE_ROW), Sense::click());
    let painter = ui.painter().clone();
    if response.hovered() {
        painter.rect_filled(rect, Radius::CONTROL, theme.row_hover);
    }
    if response.has_focus() {
        painter.rect_stroke(rect, Radius::CONTROL, Stroke::new(2.0, theme.focus_ring), StrokeKind::Inside);
    }
    let turn = ui.ctx().animate_bool_with_time(key.with("turn"), open, Motion::secs(ui.ctx(), Motion::CHEVRON));
    let mid = rect.center().y;
    let mut x = rect.left() + Space::XS;
    let chevron = pos2(x + IconSize::INLINE / 2.0, mid);
    paint_icon_rotated(&painter, chevron, Icon::ChevronRight, IconSize::INLINE, turn * FRAC_PI_2, theme.text_secondary);
    x += IconSize::INLINE + Space::XS;
    let mut right = rect.right() - Space::XS;
    if let Some(count) = count.filter(|n| *n > 0) {
        let galley = painter.layout_no_wrap(count.to_string(), Type::CaptionStrong.font(), theme.text_secondary);
        let height = galley.size().y + Space::XXS;
        let width = (galley.size().x + Space::MD).max(height);
        let badge = Rect::from_min_size(pos2(right - width, mid - height / 2.0), vec2(width, height));
        painter.rect_filled(badge, height / 2.0, theme.control_fill);
        painter.galley(badge.center() - galley.size() / 2.0, galley, theme.text_secondary);
        right = badge.left() - Space::SM;
    }
    let galley = crate::ui::truncated(&painter, title, Type::Section.font(), theme.text_secondary, right - x);
    painter.galley(pos2(x, mid - galley.size().y / 2.0), galley, theme.text_secondary);
    let response = response.on_hover_text(if open { "Collapse" } else { "Expand" });
    if response.clicked() {
        open = !open;
        ui.ctx().data_mut(|d| d.insert_persisted(key, open));
    }
    open
}
