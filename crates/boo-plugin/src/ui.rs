//! Widgets the sidebar panels share, so every plugin looks the same. Sizes,
//! spacing and type come from [`crate::style`].
//!
//! # Panel rules
//!
//! - A panel opens with a [`Header`]: its name, what it shows now, and its
//!   panel-wide actions (its doc holds the rules in full), drawn in
//!   [`crate::Plugin::sidebar_header`] so it stays while the body scrolls.
//! - A second row of controls under it is a [`toolbar`] of [`action`]s.
//! - Groups of rows start with a [`section`] title; rows are [`row`]s.
//! - Wrap a list of rows in [`rows`], which zeroes the vertical item spacing so
//!   hover fills tile. Nested rows are [`tree_row`]s with a `depth`; the rect
//!   stays full width and only the lead moves.
//!   [`tree_row_with`] adds a mono prefix, dim secondary text, a badge and
//!   hover actions.
//! - A panel, island or viewer with nothing to show (no items yet, no
//!   source, a load in flight, a failure that replaces the body) shows an
//!   [`EmptyState`]: icon, title, one line of help and an optional primary
//!   button, centred in the height left. Inside one section of a longer
//!   panel, use [`EmptyState::inline`].
//! - A one-line note inside a list (no search matches, a folder without
//!   entries) is [`empty`]; a one-line failure is [`error`]. A small load in
//!   a row is [`loading`]; a failure to keep on screen over content is an
//!   [`error_card`] (dismissible); a titled message beside content with an
//!   optional button is a [`notice`]; any other framed block is a [`card`].
//! - A row with a trailing widget (a run button) is a [`row_with_trailing`];
//!   a name over a muted caption is a [`two_line_row`].
//! - Under a list in a scroll area that does not shrink, [`fill_remaining`]
//!   takes the rest of the visible height, so a click on it can deselect.
//! - Per-row buttons stay [`tool_button`]s; header-sized ones are only for
//!   the header and the toolbar.
//! - Content viewers (image, PDF, Markdown...) open with a viewer [`bar`]
//!   and show [`viewer_loading`] and [`viewer_failed`] (both [`EmptyState`]s)
//!   in place of the body.

use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{vec2, Color32, Rect, Response, Sense, Ui};

use crate::style::{
    paint_icon, ButtonColors, ButtonState, ButtonVariant, Icon, IconSize, Motion, Radius, Size, Space, Type, UiExt,
    UserFont,
};
use crate::theme::Theme;

mod cards;
mod dialog;
mod empty_state;
pub mod form;
mod grip;
mod header;
mod native_window;
mod split_stack;
mod viewer;
pub use cards::{card, error_card, loading, notice, ERROR_FILL_ALPHA, ERROR_STROKE_ALPHA};
pub use dialog::{
    card_frame, decide, enter_pressed, label as field_label, scrim, sheet, swatch, text_area, text_field, well, Dialog,
    Input as DialogInput, Outcome, ALERT_WIDTH, BADGE, BUTTON_MIN_WIDTH, DIALOG_WIDTH, SWATCH,
};
pub use empty_state::{EmptyResponse, EmptyState, EMPTY_STATE_MAX_WIDTH};
pub use grip::{move_grip, resize_grip, MOVE_ACTIVE, MOVE_REST};
pub use header::{
    action, offer_row, toolbar, Header, HeaderActions, HeaderResponse, ACTION_GAP, HEADER_HEIGHT, HEADER_MAX_ACTIONS,
};
pub use native_window::{
    backdrop as native_backdrop, collapsible, collapsible_folded, footer, in_rect, island, FOOTER_HEIGHT,
};
pub use split_stack::{dragged, fractions_of, heights, normalized, Split, SplitStack, HANDLE_GAP};
pub use viewer::{
    bar, bar_caption, bar_divider, bar_end, file_actions, paint_page, viewer_failed, viewer_loading, zoom_control,
    Edge, ZoomStep, BAR_HEIGHT,
};

/// The height of a sidebar row ([`Size::ROW`]).
pub const ROW_HEIGHT: f32 = Size::ROW;

/// The width reserved at a [`row_with_trailing`]'s right edge.
const TRAILING_SLOT: f32 = Size::ICON_BUTTON;

/// What leads a [`row`]: an icon, a short text badge (a git status letter),
/// or nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lead<'a> {
    None,
    Icon(Icon),
    Text(&'a str),
}

impl From<Icon> for Lead<'_> {
    fn from(icon: Icon) -> Self {
        Lead::Icon(icon)
    }
}

impl From<Option<Icon>> for Lead<'_> {
    fn from(icon: Option<Icon>) -> Self {
        icon.map_or(Lead::None, Lead::Icon)
    }
}

impl<'a> From<&'a str> for Lead<'a> {
    fn from(text: &'a str) -> Self {
        if text.is_empty() {
            Lead::None
        } else {
            Lead::Text(text)
        }
    }
}

impl<'a> From<&'a String> for Lead<'a> {
    fn from(text: &'a String) -> Self {
        text.as_str().into()
    }
}

/// A section header over a group of rows: [`Type::Section`], muted.
pub fn section(ui: &mut Ui, theme: &Theme, title: &str) {
    ui.add_space(Space::SM);
    ui.label(Type::Section.rich(title).color(theme.text_secondary));
    ui.add_space(Space::XXS);
}

/// A gray line of text for an empty list or a missing tool.
pub fn empty(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(Type::Body.rich(text).color(theme.text_secondary));
}

/// An error line.
pub fn error(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(Type::Body.rich(text).color(theme.red));
}

/// One clickable full-width row: a lead (icon or badge), a label and a
/// right-aligned detail. Hover and `selected` paint the background.
pub fn row<'a>(
    ui: &mut Ui,
    theme: &Theme,
    lead: impl Into<Lead<'a>>,
    label: &str,
    detail: &str,
    selected: bool,
) -> Response {
    row_colored(ui, theme, lead, theme.muted, label, detail, selected)
}

/// [`row`] with a lead color (status dots, file kinds).
pub fn row_colored<'a>(
    ui: &mut Ui,
    theme: &Theme,
    lead: impl Into<Lead<'a>>,
    lead_color: Color32,
    label: &str,
    detail: &str,
    selected: bool,
) -> Response {
    tree_row(ui, theme, 0, lead, lead_color, label, detail, selected)
}

/// Runs `add` with the vertical item spacing at zero, so consecutive rows
/// tile and their hover fills leave no gaps. Wrap every list of [`row`]s in it.
pub fn rows<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.0;
    let result = add(ui);
    ui.spacing_mut().item_spacing.y = spacing;
    result
}

/// [`row_colored`] nested `depth` levels deep. The rect stays full width, so
/// the hover fill spans the sidebar; only the lead and label move right, by
/// one lead (icon plus gap) per level, so a child's icon sits under its
/// parent's label. The label and detail share one centre line (the
/// tessellator snaps every galley to a physical pixel).
#[allow(clippy::too_many_arguments)]
pub fn tree_row<'a>(
    ui: &mut Ui,
    theme: &Theme,
    depth: usize,
    lead: impl Into<Lead<'a>>,
    lead_color: Color32,
    label: &str,
    detail: &str,
    selected: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), Size::ROW), Sense::click());
    paint_row(ui, theme, rect, depth, lead.into(), lead_color, label, detail, selected || response.hovered(), 0.0);
    response
}

/// Optional parts of a [`tree_row_with`]. Every field defaults to nothing,
/// which draws a plain [`tree_row`].
#[derive(Clone, Copy, Debug, Default)]
pub struct RowExtras<'a> {
    /// Monospaced and dim, before the label (a short commit hash).
    pub prefix: &'a str,
    /// Dim text after the label (a parent path); dropped when it does not
    /// fit, the label never shrinks for it.
    pub secondary: &'a str,
    /// A letter in a tinted square at the right edge (a git status).
    pub badge: Option<(&'a str, Color32)>,
    /// The label in the strong face (the current branch).
    pub strong: bool,
    /// The label struck through (a deleted file).
    pub strike: bool,
    /// Icon buttons at the right, shown while the row is hovered, selected
    /// or focused; they replace the `detail` meanwhile. Each has a tooltip.
    pub actions: &'a [(Icon, &'a str)],
}

/// What [`tree_row_with`] reports: the row and the clicked action.
pub struct RowResponse {
    pub response: Response,
    /// The index into [`RowExtras::actions`] clicked this frame. The row's
    /// own `clicked()` does not fire for it.
    pub action: Option<usize>,
}

impl RowResponse {
    /// The row itself was clicked, not one of its actions.
    pub fn clicked(&self) -> bool {
        self.response.clicked() && self.action.is_none()
    }
}

/// The side of an action button in a row.
const ACTION_SIDE: f32 = Size::CONTROL_SM - Space::XS;

/// [`tree_row`] with the optional parts of [`RowExtras`]: a mono prefix, a
/// dim secondary text, a status badge, strong or struck label, hover action
/// buttons, and a focus ring while the row has keyboard focus.
#[allow(clippy::too_many_arguments)]
pub fn tree_row_with<'a>(
    ui: &mut Ui,
    theme: &Theme,
    depth: usize,
    lead: impl Into<Lead<'a>>,
    lead_color: Color32,
    label: &str,
    detail: &str,
    selected: bool,
    extras: &RowExtras<'_>,
) -> RowResponse {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), Size::ROW), Sense::click());
    let hovered = response.hovered() || response.contains_pointer();
    let show_actions = !extras.actions.is_empty() && (hovered || selected || response.has_focus());
    let badge_w = extras.badge.map_or(0.0, |(text, _)| badge_side(ui, text) + Space::SM);
    let count = extras.actions.len();
    let actions_w = if show_actions { count as f32 * (ACTION_SIDE + Space::XXS) - Space::XXS + Space::XS } else { 0.0 };
    let layout = RowLayout { extras, actions_w, detail: if show_actions { "" } else { detail }, label_first: false };
    paint_row_ext(ui, theme, rect, depth, lead.into(), lead_color, label, &layout, selected || hovered);
    let mut action = None;
    if show_actions {
        let right = rect.right() - Space::SM - badge_w + Space::XS;
        for (i, (icon, tip)) in extras.actions.iter().enumerate().rev() {
            let r = right - (count - 1 - i) as f32 * (ACTION_SIDE + Space::XXS);
            let side = Rect::from_min_max(
                egui::pos2(r - ACTION_SIDE, rect.center().y - ACTION_SIDE / 2.0),
                egui::pos2(r, rect.center().y + ACTION_SIDE / 2.0),
            );
            if row_action(ui, theme, side, response.id.with(("row-action", i)), *icon, tip) {
                action = Some(i);
            }
        }
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            Radius::CONTROL,
            egui::Stroke::new(2.0, theme.focus_ring),
            egui::StrokeKind::Inside,
        );
    }
    RowResponse { response, action }
}

/// An icon button inside a row; it takes clicks before the row.
fn row_action(ui: &Ui, theme: &Theme, rect: Rect, id: egui::Id, icon: Icon, tip: &str) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    let ctx = ui.ctx();
    let state = ButtonState {
        hover: ctx.animate_bool_with_time(id.with("hover"), response.hovered(), Motion::secs(ctx, Motion::HOVER)),
        press: ctx.animate_bool_with_time(
            id.with("press"),
            response.is_pointer_button_down_on(),
            Motion::secs(ctx, Motion::PRESS),
        ),
        ..ButtonState::REST
    };
    let colors = ButtonColors::resolve(ButtonVariant::Icon, theme, state);
    let painter = ui.painter();
    painter.rect_filled(rect, Radius::SM, colors.fill);
    paint_icon(painter, rect.center(), icon, IconSize::INLINE, colors.icon);
    if response.has_focus() {
        painter.rect_stroke(rect, Radius::SM, egui::Stroke::new(2.0, theme.focus_ring), egui::StrokeKind::Outside);
    }
    response.on_hover_text(Type::Body.rich(tip)).clicked()
}

/// The side of the square a badge letter sits in.
fn badge_side(ui: &Ui, text: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), Type::CaptionStrong.font(), Color32::WHITE);
    galley.size().y.max(galley.size().x + Space::XS)
}

/// `text` on one line, cut with an ellipsis at `width`.
pub(crate) fn truncated(
    painter: &egui::Painter,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width.max(0.0));
    painter.layout_job(job)
}

/// The narrowest secondary text worth showing.
const MIN_SECONDARY: f32 = 24.0;

/// What [`paint_row`] draws beyond the lead and label.
struct RowLayout<'a, 'b> {
    extras: &'b RowExtras<'a>,
    /// Width the action buttons take left of the badge.
    actions_w: f32,
    detail: &'b str,
    /// The label keeps its width and the detail takes what is left, cut
    /// with an ellipsis (a task name before its long command). Otherwise
    /// the detail keeps its width and the label is clipped.
    label_first: bool,
}

/// How a label-first row splits `avail` between the label and the detail,
/// both given at their natural widths: the label first (cut only when it
/// alone does not fit), then `gap`, then the detail in what is left. A
/// detail narrower than [`MIN_SECONDARY`] that does not fit whole is
/// dropped. The two never overlap: `label + gap + detail <= avail` whenever
/// the detail shows.
fn label_first_widths(avail: f32, label: f32, detail: f32, gap: f32) -> (f32, f32) {
    let avail = avail.max(0.0);
    let label = label.min(avail);
    let rest = avail - label - gap;
    let detail = if detail > 0.0 && rest >= MIN_SECONDARY.min(detail) { detail.min(rest) } else { 0.0 };
    (label, detail)
}

/// Paints a row into `rect`: the highlight when `highlighted`, then lead,
/// prefix, label, secondary, detail and badge, leaving `reserve` free at the
/// right edge.
#[allow(clippy::too_many_arguments)]
fn paint_row(
    ui: &Ui,
    theme: &Theme,
    rect: Rect,
    depth: usize,
    lead: Lead<'_>,
    lead_color: Color32,
    label: &str,
    detail: &str,
    highlighted: bool,
    reserve: f32,
) {
    let extras = RowExtras::default();
    let layout = RowLayout { extras: &extras, actions_w: reserve, detail, label_first: false };
    paint_row_ext(ui, theme, rect, depth, lead, lead_color, label, &layout, highlighted);
}

#[allow(clippy::too_many_arguments)]
fn paint_row_ext(
    ui: &Ui,
    theme: &Theme,
    rect: Rect,
    depth: usize,
    lead: Lead<'_>,
    lead_color: Color32,
    label: &str,
    layout: &RowLayout<'_, '_>,
    highlighted: bool,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let extras = layout.extras;
    let painter = ui.painter_at(rect);
    if highlighted {
        painter.rect_filled(rect, Radius::CONTROL, theme.highlight);
    }
    let center_y = rect.center().y;
    let mut x = rect.left() + Space::SM + depth as f32 * (IconSize::STANDARD + Space::ICON_GAP);
    match lead {
        Lead::None => {}
        Lead::Icon(icon) => {
            let center = egui::pos2(x + IconSize::STANDARD / 2.0, center_y);
            paint_icon(&painter, center, icon, IconSize::STANDARD, lead_color);
            x += IconSize::STANDARD + Space::ICON_GAP;
        }
        Lead::Text(text) => {
            let galley = painter.layout_no_wrap(text.to_owned(), Type::CaptionStrong.font(), lead_color);
            let width = galley.size().x.max(IconSize::STANDARD);
            let at = egui::pos2(x + (width - galley.size().x) / 2.0, center_y - galley.size().y / 2.0);
            painter.galley(at, galley, lead_color);
            x += width + Space::ICON_GAP;
        }
    }
    // Right edge, leftwards: the badge, the action buttons, the detail.
    let mut right = rect.right() - Space::SM;
    if let Some((text, color)) = extras.badge {
        let galley = painter.layout_no_wrap(text.to_owned(), Type::CaptionStrong.font(), color);
        let side = galley.size().y.max(galley.size().x + Space::XS);
        let square = Rect::from_center_size(egui::pos2(right - side / 2.0, center_y), vec2(side, side));
        painter.rect_filled(square, Radius::SM, color.gamma_multiply(0.16));
        painter.galley(square.center() - galley.size() / 2.0, galley, color);
        right = square.left() - Space::SM;
    }
    right -= layout.actions_w;
    let font = if extras.strong { Type::BodyStrong.font() } else { UserFont::sidebar(ui.ctx()) };
    if layout.label_first {
        paint_label_first(&painter, theme, x, right, center_y, label, font, layout.detail);
        return;
    }
    // Both texts are centred on the row centre by their own row height, so
    // the label and the detail share one visual line.
    if !layout.detail.is_empty() {
        let galley = painter.layout_no_wrap(layout.detail.to_string(), Type::Caption.font(), theme.text_secondary);
        let w = galley.size().x;
        let at = egui::pos2(right - w, center_y - galley.size().y / 2.0);
        painter.galley(at, galley, theme.text_secondary);
        right -= w + Space::LG;
    }
    if !extras.prefix.is_empty() {
        let galley = truncated(&painter, extras.prefix, Type::MonoCaption.font(), theme.text_secondary, right - x);
        let w = galley.size().x;
        painter.galley(egui::pos2(x, center_y - galley.size().y / 2.0), galley, theme.text_secondary);
        x += w + Space::SM;
    }
    let label_galley = painter.layout_no_wrap(label.to_owned(), font, theme.foreground);
    let label_size = label_galley.size();
    let clip = Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(right.max(x), rect.bottom()));
    painter.with_clip_rect(clip).galley(egui::pos2(x, center_y - label_size.y / 2.0), label_galley, theme.foreground);
    let label_w = label_size.x.min((right - x).max(0.0));
    if extras.strike {
        let y = center_y + Space::XXS / 2.0;
        painter.with_clip_rect(clip).hline(x..=x + label_size.x, y, egui::Stroke::new(1.0, theme.foreground));
    }
    if !extras.secondary.is_empty() {
        let at = x + label_w + Space::SM;
        let rest = right - at;
        let natural = painter.layout_no_wrap(extras.secondary.to_owned(), Type::Caption.font(), theme.text_secondary);
        if rest >= MIN_SECONDARY.min(natural.size().x) && label_size.x + Space::SM <= right - x {
            let dim = truncated(&painter, extras.secondary, Type::Caption.font(), theme.text_secondary, rest);
            painter.galley(egui::pos2(at, center_y - dim.size().y / 2.0), dim, theme.text_secondary);
        }
    }
}

/// The label and detail of a label-first row between `x` and `right`: the
/// label at its full width (cut with an ellipsis only when it alone does
/// not fit), the detail right-aligned in what is left and cut with an
/// ellipsis, so the two never overlap. See [`label_first_widths`].
#[allow(clippy::too_many_arguments)]
fn paint_label_first(
    painter: &egui::Painter,
    theme: &Theme,
    x: f32,
    right: f32,
    center_y: f32,
    label: &str,
    font: egui::FontId,
    detail: &str,
) {
    let label_nat = painter.layout_no_wrap(label.to_owned(), font.clone(), theme.foreground).size().x;
    let detail_nat = if detail.is_empty() {
        0.0
    } else {
        painter.layout_no_wrap(detail.to_owned(), Type::Caption.font(), theme.text_secondary).size().x
    };
    let (label_w, detail_w) = label_first_widths(right - x, label_nat, detail_nat, Space::LG);
    let name = truncated(painter, label, font, theme.foreground, label_w);
    painter.galley(egui::pos2(x, center_y - name.size().y / 2.0), name, theme.foreground);
    if detail_w > 0.0 {
        let dim = truncated(painter, detail, Type::Caption.font(), theme.text_secondary, detail_w);
        let at = egui::pos2(right - dim.size().x, center_y - dim.size().y / 2.0);
        painter.galley(at, dim, theme.text_secondary);
    }
}

/// [`tree_row`] with a slot at the right for a trailing widget (a run
/// button). `trailing` runs in a right-to-left [`Size::ICON_BUTTON`]-wide
/// slot, centred on the row. The label keeps its width; the detail takes
/// what is left left of the slot and is cut with an ellipsis, so a long
/// detail never runs over the label. Show the full detail as the row's
/// hover text. The
/// widget takes its clicks before the row. The row stays highlighted while
/// the pointer is over the trailing widget.
#[allow(clippy::too_many_arguments)]
pub fn row_with_trailing<'a>(
    ui: &mut Ui,
    theme: &Theme,
    lead: impl Into<Lead<'a>>,
    label: &str,
    detail: &str,
    selected: bool,
    trailing: impl FnOnce(&mut Ui),
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), Size::ROW), Sense::click());
    let hovered = response.hovered() || response.contains_pointer();
    let extras = RowExtras::default();
    let layout = RowLayout { extras: &extras, actions_w: TRAILING_SLOT, detail, label_first: true };
    paint_row_ext(ui, theme, rect, 0, lead.into(), theme.muted, label, &layout, selected || hovered);
    let slot = egui::Rect::from_min_max(
        egui::pos2(rect.right() - Space::SM - TRAILING_SLOT, rect.top()),
        egui::pos2(rect.right() - Space::SM, rect.bottom()),
    );
    let builder = egui::UiBuilder::new().max_rect(slot).layout(egui::Layout::right_to_left(egui::Align::Center));
    ui.scope_builder(builder, trailing);
    response
}

/// A row [`Size::ROW_TWO_LINE`] high: the name over a muted second line
/// (a path, a command; [`Type::MonoCaption`]). Hover and `selected` paint
/// the background. Both lines truncate to the width.
pub fn two_line_row<'a>(
    ui: &mut Ui,
    theme: &Theme,
    lead: impl Into<Lead<'a>>,
    title: &str,
    subtitle: &str,
    selected: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), Size::ROW_TWO_LINE), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        if selected || response.hovered() {
            painter.rect_filled(rect, Radius::CONTROL, theme.highlight);
        }
        let mut x = rect.left() + Space::SM;
        match lead.into() {
            Lead::None => {}
            Lead::Icon(icon) => {
                paint_icon(
                    &painter,
                    egui::pos2(x + IconSize::STANDARD / 2.0, rect.center().y),
                    icon,
                    IconSize::STANDARD,
                    theme.muted,
                );
                x += IconSize::STANDARD + Space::ICON_GAP;
            }
            Lead::Text(text) => {
                let galley = painter.layout_no_wrap(text.to_owned(), Type::CaptionStrong.font(), theme.text_secondary);
                let width = galley.size().x.max(IconSize::STANDARD);
                let at = egui::pos2(x + (width - galley.size().x) / 2.0, rect.center().y - galley.size().y / 2.0);
                painter.galley(at, galley, theme.text_secondary);
                x += width + Space::ICON_GAP;
            }
        }
        let clip = painter.with_clip_rect(egui::Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2(rect.right() - Space::SM, rect.bottom()),
        ));
        let name = painter.layout_no_wrap(title.to_owned(), UserFont::sidebar(ui.ctx()), theme.foreground);
        let sub = painter.layout_no_wrap(subtitle.to_owned(), Type::MonoCaption.font(), theme.text_secondary);
        let gap = Space::XXS;
        let top = rect.center().y - (name.size().y + gap + sub.size().y) / 2.0;
        let sub_at = egui::pos2(x, top + name.size().y + gap);
        clip.galley(egui::pos2(x, top), name, theme.foreground);
        clip.galley(sub_at, sub, theme.text_secondary);
    }
    response
}

/// Allocates the rest of the visible height (to the bottom of the clip rect)
/// at full width. Put it under a list in a [`egui::ScrollArea`] with
/// `auto_shrink` off, so a click on the empty area can deselect. Never
/// allocate `available_size` there: it inflates the content by a viewport.
pub fn fill_remaining(ui: &mut Ui, sense: Sense) -> Response {
    let height = remaining_height(ui.clip_rect().bottom(), ui.cursor().top());
    ui.allocate_exact_size(vec2(ui.available_width(), height), sense).1
}

/// The height from `top` to `bottom`, at least one row.
fn remaining_height(bottom: f32, top: f32) -> f32 {
    (bottom - top).max(Size::ROW)
}

/// A search box that fills the width; returns its response.
pub fn search(ui: &mut Ui, query: &mut String, hint: &str) -> Response {
    let response = ui.add(
        egui::TextEdit::singleline(query)
            .hint_text(Type::Body.rich(hint))
            .font(Type::Body.font())
            .margin(Space::margin_xy(Space::SM, Space::XS))
            .desired_width(f32::INFINITY),
    );
    crate::style::focus_ring(ui, &response);
    response
}

/// A toolbar icon button ([`UiExt::icon_button`]).
pub fn tool_button(ui: &mut Ui, icon: Icon, tooltip: &str) -> Response {
    ui.icon_button(icon, tooltip)
}

/// `bytes` as `1.2 GB`.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_height_fills_to_the_bottom_but_keeps_a_row() {
        assert_eq!(remaining_height(500.0, 200.0), 300.0);
        assert_eq!(remaining_height(200.0, 500.0), Size::ROW);
    }

    #[test]
    fn extended_rows_draw_and_report_no_action_without_a_click() {
        let ctx = egui::Context::default();
        let theme = Theme::default();
        let actions = [(Icon::Plus, "Stage"), (Icon::Minus, "Unstage")];
        let extras = RowExtras {
            prefix: "abc1234",
            secondary: "src/deep/dir",
            badge: Some(("M", theme.warning)),
            strong: true,
            strike: true,
            actions: &actions,
        };
        let mut seen = None;
        for selected in [false, true] {
            ctx.run_ui(Default::default(), |ui| {
                let row = tree_row_with(ui, &theme, 1, Icon::File, theme.muted, "name", "detail", selected, &extras);
                assert!(!row.clicked());
                seen = row.action;
            })
            .textures_delta
            .clear();
        }
        assert_eq!(seen, None);
    }

    #[test]
    fn label_first_rows_keep_the_label_and_cut_the_detail() {
        // Room for both: each at its natural width.
        assert_eq!(label_first_widths(300.0, 60.0, 100.0, 12.0), (60.0, 100.0));
        // A long command takes only what the name leaves.
        assert_eq!(label_first_widths(200.0, 60.0, 500.0, 12.0), (60.0, 128.0));
        // Too little room left: the detail goes, the name stays whole.
        assert_eq!(label_first_widths(80.0, 60.0, 500.0, 12.0), (60.0, 0.0));
        // A short detail shows whole or not at all.
        assert_eq!(label_first_widths(85.0, 60.0, 14.0, 12.0), (60.0, 0.0));
        assert_eq!(label_first_widths(86.0, 60.0, 14.0, 12.0), (60.0, 14.0));
        // A name wider than the row is cut and leaves nothing.
        assert_eq!(label_first_widths(50.0, 60.0, 30.0, 12.0), (50.0, 0.0));
        assert_eq!(label_first_widths(-5.0, 60.0, 30.0, 12.0), (0.0, 0.0));
        // Never an overlap, whatever the widths.
        for avail in [0.0, 40.0, 90.0, 150.0, 260.0] {
            for label in [0.0, 30.0, 120.0, 400.0] {
                for detail in [0.0, 10.0, 50.0, 900.0] {
                    let (l, d) = label_first_widths(avail, label, detail, 12.0);
                    assert!(l <= label && d <= detail && l <= avail);
                    assert!(d == 0.0 || l + 12.0 + d <= avail, "{avail} {label} {detail}: {l} {d}");
                }
            }
        }
    }

    #[test]
    fn trailing_rows_with_long_details_draw_inside_their_rect() {
        let ctx = egui::Context::default();
        let theme = Theme::default();
        let long = r#"concurrently -n api,web -c blue,magenta "pnpm dev:api" "pnpm dev:web""#;
        for width in [90.0, 140.0, 260.0, 600.0] {
            let mut row = Rect::NOTHING;
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.allocate_ui(vec2(width, Size::ROW), |ui| {
                    row = row_with_trailing(ui, &theme, "pnpm", "dev:all", long, false, |_| {}).rect;
                });
            });
            let texts: Vec<Rect> = output
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Text(t) => Some(Rect::from_min_size(t.pos, t.galley.size())),
                    _ => None,
                })
                .collect();
            output.textures_delta.clear();
            assert!(texts.len() >= 2, "lead and name draw at {width}");
            for (i, a) in texts.iter().enumerate() {
                assert!(a.right() <= row.right() - TRAILING_SLOT + 0.5, "text runs into the slot at {width}");
                for b in &texts[i + 1..] {
                    assert!(a.right() <= b.left() + 0.5 || b.right() <= a.left() + 0.5, "texts overlap at {width}");
                }
            }
        }
    }

    #[test]
    fn bytes_read_well() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(3 * 1024 * 1024 * 1024), "3.0 GB");
    }
}
